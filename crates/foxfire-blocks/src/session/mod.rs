//! One session driver for embedded workspaces and authenticated runtime connections.
mod commands;
mod files;
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
mod native;
mod projection;
mod resources;
mod review;
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
pub use native::EmbeddedError;
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
pub(crate) use native::{Extension, Publisher};
pub use review::ReviewDriver;

use crate::ReviewLease;
use crate::agent::TranscriptSyncError;
use crate::workspace::{self, Workspace, WorkspaceExt, WorkspaceState};
use foxfire_acp::client::AcpEvent;
use foxfire_core::command::{Command, CommandResult, GitReviewCommand, ReviewSource};
use foxfire_core::runtime::ReviewOverride;
use foxfire_core::session_core::{Input, SessionViewConfig, ViewAction};
use foxfire_core::session_model::WorkspaceStatus;
use foxfire_runtime::{BlockHandle, Client, ClientId, Lifetime, RuntimeError, Watch};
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

/// Opaque view state, not a resume credential. Pass it back after reconnecting
/// to the same endpoint, including when the transport had to start a fresh lease.
#[derive(Clone, Debug, Default)]
pub struct SessionLease {
    owner: Option<ClientId>,
    review: Option<ReviewLease>,
    open: bool,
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
    ready: VecDeque<Input>,
    queue: VecDeque<BoxFuture<'static, Outcome>>,
    reads: FuturesUnordered<BoxFuture<'static, Option<Input>>>,
}

enum Outcome {
    Done,
    Inputs(Vec<Input>),
    Listing(u64),
}

impl BlockSession {
    /// Open a fresh view with `None`, or rebind the prior view's private blocks.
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
            review.open(ReviewSource::Local(config.model.working_dir().to_owned()));
        }
        let mut session = Self::new(client, workspace, status, &config, agent, review);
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
        };
        session.ready.push_back(match &mut session.agent {
            Ok(agent) => agent.project(&session.cwd),
            Err(error) => projection::unavailable(error),
        });
        session
    }

    /// Retain identity, never queued commands or in-flight submissions.
    pub fn detach(self) -> SessionLease {
        SessionLease { owner: Some(self.client.id()), open: self.review.is_open(), review: self.review.detach() }
    }

    /// Agent failure does not prevent reading the workspace or reviewing changes.
    pub fn agent_error(&self) -> Option<&str> {
        self.agent.as_ref().err().map(String::as_str)
    }

    /// Use the configured native review endpoint, if any.
    pub fn set_review_override(&mut self, source: Option<ReviewOverride>) {
        #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
        if self.embedded() {
            self.review.source = source;
        }
        #[cfg(not(all(feature = "host", not(target_arch = "wasm32"))))]
        drop(source);
    }

    /// Queue a view command without replaying it on reconnect.
    pub fn dispatch(&mut self, command: Command) {
        #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
        let Some(command) = self.route(command) else { return };
        match command {
            Command::GitReview(GitReviewCommand::Open(_)) if !self.embedded() => {
                self.ready.extend(self.review.open(ReviewSource::Local(self.cwd.clone())).map(Input::Result));
            }
            Command::GitReview(command) => self.review.dispatch(command),
            Command::ReadWorkspaceStatus { .. } => {
                let workspace = self.workspace.clone();
                self.reads.push(Box::pin(async move { workspace.refresh().await.err().as_ref().map(failed) }));
            }
            Command::LoadArtifact { id, .. } => {
                let transcript = self.agent.as_ref().ok().map(|a| a.feed.id);
                self.reads.push(Box::pin(commands::artifact(self.client.clone(), transcript, id)));
            }
            Command::View(ViewAction::Resync) => {
                if let Ok(agent) = &mut self.agent {
                    agent.feed.resync();
                }
            }
            command => {
                let agent = self.agent.as_ref().ok().map(|a| a.feed.agent.clone());
                self.queue.push_back(Box::pin(commands::execute(agent, command)));
            }
        }
    }

    /// Poll for a ready input without waiting for the next change.
    pub fn try_next(&mut self) -> Option<Input> {
        self.next().now_or_never()
    }

    /// Drive the session until a view input is ready.
    pub async fn next(&mut self) -> Input {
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
                result = self.review.next() => return Input::Result(result),
                status = self.status.changed() => {
                    if let Ok(status) = status {
                        return Input::Result(CommandResult::WorkspaceResolved { cwd: self.cwd.clone(), status: summary(&status.state) });
                    }
                }
                native = async {
                    #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
                    if let Some(local) = &mut self.local { return local.next().await; }
                    pending::<Option<Input>>().await
                } => if let Some(input) = native { return input; },
                result = AgentUpdates::next(&mut self.agent, &self.cwd) => match result {
                    Ok(input) => return input,
                    Err(error) if !self.embedded() => {
                        let error = error.to_string();
                        let input = projection::unavailable(&error);
                        self.agent = Err(error);
                        self.ready.extend(self.review.agent_failed().map(Input::Result));
                        return input;
                    }
                    Err(error) => self.agent = Err(error.to_string()),
                }
            }
            self.closed = true;
            return Input::Event(AcpEvent::ConnectionClosed);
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

fn failed(error: &impl ToString) -> Input {
    Input::Result(CommandResult::BackgroundFailed(error.to_string()))
}
