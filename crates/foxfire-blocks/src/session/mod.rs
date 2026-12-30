//! One session driver for embedded workspaces and authenticated runtime connections.
mod commands;
mod files;
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
mod native;
mod projection;
#[cfg(feature = "websocket")]
mod remote;
mod resources;
mod review;
mod submission;
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
pub use native::EmbeddedError;
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
pub(crate) use native::{Extension, Publisher};
#[cfg(feature = "websocket")]
pub use remote::{OpenError, RuntimeLease};
pub use review::ReviewDriver;
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
pub use review::ReviewOverride;

use crate::agent::TranscriptSyncError;
use crate::workspace::{self, Workspace, WorkspaceExt, WorkspaceState};
use foxfire_core::command::{GitReviewCommand, ReviewSource};
use foxfire_core::session_core::{Intent, SessionViewConfig, ViewInput};
use foxfire_core::session_model::WorkspaceStatus;
use foxfire_runtime::{BlockHandle, BlockId, Client, ClientId, Lifetime, RuntimeError, Watch};
#[cfg(not(target_arch = "wasm32"))]
use futures::future::BoxFuture;
#[cfg(target_arch = "wasm32")]
use futures::future::LocalBoxFuture as BoxFuture;
use futures::stream::FuturesUnordered;
use futures::{FutureExt, StreamExt};
use projection::{AgentUpdates, Connection};
use std::collections::VecDeque;
use std::future::pending;
use std::path::PathBuf;
use submission::{Sent, Source, Unsettled};

/// Opaque view state, not a resume credential. Pass it back after reconnecting
/// to the same endpoint, including when the transport had to start a fresh lease.
/// It holds the submissions whose outcome the view had not learned.
#[derive(Clone, Debug, Default)]
pub struct SessionLease {
    owner: Option<ClientId>,
    review: Option<BlockId>,
    open: bool,
    agent: Option<BlockId>,
    unsettled: Vec<Unsettled>,
}

/// One view of the shared agent and workspace. Dropping it never cancels a turn.
pub struct BlockSession {
    client: Client,
    workspace: BlockHandle<Workspace>,
    status: Watch<WorkspaceState>,
    cwd: PathBuf,
    agent: Connection,
    #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
    local: Option<native::Embedded>,
    review: ReviewDriver,
    closed: bool,
    ready: VecDeque<ViewInput>,
    queue: VecDeque<BoxFuture<'static, Outcome>>,
    reads: FuturesUnordered<BoxFuture<'static, Option<ViewInput>>>,
    /// Outlasts the connection to the agent, which fails before the session is detached.
    agent_id: Option<BlockId>,
    unsettled: Vec<Unsettled>,
}

enum Outcome {
    Done,
    Inputs(Vec<ViewInput>),
    Sent(Sent),
    Listing(u64),
}

impl BlockSession {
    /// Open a fresh view with `None`, or rebind the prior view's private blocks and settle its
    /// submissions: the same agent is asked what became of each, and any other never gets them.
    /// Drain `try_next` into the new core before accepting user commands.
    pub async fn open(client: Client, lease: Option<SessionLease>) -> Result<(SessionViewConfig, Self), RuntimeError> {
        let blocks = client.list().await?;
        let shared = |key: &str| {
            blocks
                .iter()
                .find(|b| b.lifetime == Lifetime::Runtime && b.key.as_ref().is_some_and(|k| k.as_str() == key))
                .map(|b| b.id)
        };
        let workspace = match shared("workspace") {
            Some(id) => client.attach::<Workspace>(id).await?,
            None => workspace::ensure(&client).await?,
        };
        let status = workspace.watch().await?;
        let agent = match AgentUpdates::attach(&client, shared("agent/default")).await {
            Ok(agent) => Ok(agent),
            Err(TranscriptSyncError::Subscribe(
                error @ (RuntimeError::UnsupportedVersion { .. }
                | RuntimeError::WrongType
                | RuntimeError::TransportLost),
            )) => return Err(error),
            Err(error) => Err(error.to_string()),
        };
        let config = projection::config(agent.as_ref().ok().map(|a| a.state()), &status.current().state);
        let lease = lease.unwrap_or_default();
        let mut review = match lease.review {
            Some(ids) if lease.owner == Some(client.id()) => ReviewDriver::resume(client.clone(), ids),
            _ => ReviewDriver::new(client.clone()),
        };
        review.set_remote(agent.is_ok());
        if lease.open && !review.is_open() {
            review.open(ReviewSource::Workspace);
        }
        let mut session = Self::new(client, workspace, status, &config, agent, review);
        session.recover(lease.agent, lease.unsettled);
        session.start_file_listing();
        Ok((config, session))
    }

    fn new(
        client: Client,
        workspace: BlockHandle<Workspace>,
        status: Watch<WorkspaceState>,
        config: &SessionViewConfig,
        agent: Connection,
        review: ReviewDriver,
    ) -> Self {
        let mut session = Self {
            agent_id: agent.as_ref().ok().map(|agent| *agent.feed.agent.id()),
            client,
            workspace,
            status,
            cwd: config.model.working_dir().to_owned(),
            agent,
            #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
            local: None,
            review,
            closed: false,
            ready: VecDeque::new(),
            queue: VecDeque::new(),
            reads: FuturesUnordered::new(),
            unsettled: Vec::new(),
        };
        session.ready.push_back(match &mut session.agent {
            Ok(agent) => agent.project(),
            Err(error) => projection::unavailable(error),
        });
        session
    }

    /// Retain identity and unsettled submissions, never other queued commands.
    pub fn detach(self) -> SessionLease {
        SessionLease {
            owner: Some(self.client.id()),
            open: self.review.is_open(),
            review: self.review.detach(),
            agent: self.agent_id,
            unsettled: self.unsettled,
        }
    }

    /// Agent failure does not prevent reading the workspace or reviewing changes.
    pub fn agent_error(&self) -> Option<&str> {
        self.agent.as_ref().err().map(String::as_str)
    }

    /// Use the configured native review endpoint, if any. A remote session keeps its host's.
    #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
    pub fn set_review_override(&mut self, source: Option<ReviewOverride>) {
        if self.embedded() {
            self.review.set_override(source);
        }
    }

    /// Queue a view's intent. Only submissions outlive the connection, under their idempotency keys.
    pub fn dispatch(&mut self, intent: Intent) {
        #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
        let Some(intent) = self.route(intent) else { return };
        match intent {
            Intent::Submit(origin, draft) => self.submit(Unsettled::new(origin, draft, Source::Composer)),
            Intent::Suggestion(origin, id, draft) => {
                self.submit(Unsettled::new(origin, draft, Source::Suggestion(id)));
            }
            Intent::Review(origin, draft) => self.submit(Unsettled::new(origin, draft, Source::Review)),
            Intent::GitReview(GitReviewCommand::Open(_)) if !self.embedded() => {
                self.ready.extend(self.review.open(ReviewSource::Workspace));
            }
            Intent::GitReview(command) => self.review.dispatch(command),
            Intent::RefreshWorkspace { .. } => {
                let workspace = self.workspace.clone();
                self.reads.push(Box::pin(async move {
                    workspace.refresh().await.err().map(|error| ViewInput::Failed(error.to_string()))
                }));
            }
            Intent::LoadArtifact(id) => {
                let transcript = self.agent.as_ref().ok().map(|a| a.feed.id);
                self.reads.push(Box::pin(commands::artifact(self.client.clone(), transcript, id)));
            }
            Intent::Resync => {
                if let Ok(agent) = &mut self.agent {
                    agent.feed.resync();
                }
            }
            intent => {
                let agent = self.agent.as_ref().ok().map(|a| a.feed.agent.clone());
                self.queue.push_back(Box::pin(commands::execute(agent, intent)));
            }
        }
    }

    /// Poll for a ready input without waiting for the next change.
    pub fn try_next(&mut self) -> Option<ViewInput> {
        self.next().now_or_never()
    }

    /// Drive the session until a view input is ready.
    pub async fn next(&mut self) -> ViewInput {
        loop {
            if self.closed {
                return pending().await;
            }
            if let Some(input) = self.ready.pop_front() {
                return input;
            }
            tokio::select! {
                replies = async { self.queue.front_mut().expect("nonempty command queue").await }, if !self.queue.is_empty() => {
                    self.queue.pop_front();
                    match replies {
                        Outcome::Done => (),
                        Outcome::Inputs(inputs) => self.ready.extend(inputs),
                        Outcome::Sent(sent) => self.sent(sent),
                        Outcome::Listing(revision) => if !self.embedded() && let Ok(agent) = &mut self.agent {
                            agent.listing = Some(revision);
                        },
                    }
                    continue;
                }
                Some(result) = self.reads.next(), if !self.reads.is_empty() => {
                    if let Some(input) = result { return input; }
                    continue;
                }
                input = self.review.next() => return input,
                status = self.status.changed() => {
                    if let Ok(status) = status {
                        return ViewInput::WorkspaceStatus { cwd: self.cwd.clone(), status: summary(&status.state) };
                    }
                }
                native = async {
                    #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
                    if let Some(local) = &mut self.local { return local.next().await; }
                    pending::<Option<ViewInput>>().await
                } => if let Some(input) = native { return input; },
                result = AgentUpdates::next(&mut self.agent, &self.cwd) => match result {
                    Ok(input) => {
                        self.settle();
                        return input;
                    }
                    Err(error) if !self.embedded() => {
                        self.settle();
                        if !error.is_transport_lost() {
                            self.restore_unsettled();
                        }
                        let error = error.to_string();
                        let input = projection::unavailable(&error);
                        self.agent = Err(error);
                        self.ready.extend(self.review.agent_failed());
                        return input;
                    }
                    Err(error) => self.agent = Err(error.to_string()),
                }
            }
            self.closed = true;
            return ViewInput::ConnectionClosed;
        }
    }

    /// Close private views and stop an embedded runtime, but never a shared agent.
    pub async fn shutdown(self) {
        self.review.shutdown().await;
        #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
        if let Some(local) = self.local {
            let _ = local.runtime.shutdown().await;
        }
    }

    fn embedded(&self) -> bool {
        #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
        {
            self.local.is_some()
        }
        #[cfg(not(all(feature = "host", not(target_arch = "wasm32"))))]
        {
            false
        }
    }
}

fn summary(state: &WorkspaceState) -> WorkspaceStatus {
    WorkspaceStatus { display_dir: state.display_dir.clone(), git_ref: state.git_ref.clone() }
}
