//! One session driver for embedded workspaces and authenticated runtime connections.
mod commands;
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
use crate::agent::{Agent, AgentState, TranscriptSync, TranscriptSyncError};
use crate::workspace::{self, Workspace, WorkspaceExt, WorkspaceState};
use agent_client_protocol::v2::schema::SessionInfo;
use foxfire_acp::client::AcpEvent;
use foxfire_acp::conversation::NoticeLevel;
use foxfire_core::command::{Command, CommandResult, GitReviewCommand, ReviewSource};
use foxfire_core::runtime::{ReviewOverride, SessionDriver};
use foxfire_core::session_core::{Input, SessionCoreConfig, ViewAction};
use foxfire_core::session_model::WorkspaceStatus;
use foxfire_runtime::{BlockHandle, BlockId, Client, ClientId, Lifetime, RuntimeError, Watch};
#[cfg(not(target_arch = "wasm32"))]
use futures::future::BoxFuture;
#[cfg(target_arch = "wasm32")]
use futures::future::LocalBoxFuture as BoxFuture;
use futures::stream::FuturesUnordered;
use futures::{FutureExt, StreamExt};
use projection::Presentation;
use std::collections::VecDeque;
use std::future::pending;
use std::path::{Path, PathBuf};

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
    agent: Option<BlockHandle<Agent>>,
    agent_error: Option<String>,
    updates: Updates,
    review: ReviewDriver,
    closed: bool,
    ready: VecDeque<Input>,
    queue: VecDeque<BoxFuture<'static, Outcome>>,
    reads: FuturesUnordered<BoxFuture<'static, Option<Input>>>,
}

enum Outcome {
    Inputs(Vec<Input>),
    Listing(u64),
}

enum Updates {
    Shared {
        conversation: Option<Box<AgentUpdates>>,
        view: Box<Presentation>,
    },
    #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
    Embedded(native::Embedded),
}

struct AgentUpdates {
    state: Watch<AgentState>,
    transcript: TranscriptSync,
    listing: Option<u64>,
}

impl AgentUpdates {
    async fn attach(
        client: &Client,
        id: Option<BlockId>,
    ) -> Result<(BlockHandle<Agent>, Box<Self>), TranscriptSyncError> {
        let handle = client.attach::<Agent>(id.ok_or(RuntimeError::NotFound)?).await?;
        let state = handle.watch().await?;
        let transcript = TranscriptSync::attach(&handle).await?;
        let mut agent = Box::new(Self { state, transcript, listing: None });
        while !agent.in_sync() {
            agent.changed().await?;
        }
        Ok((handle, agent))
    }

    fn in_sync(&self) -> bool {
        let state = &self.state.current().state;
        let conversation = self.transcript.conversation();
        state.transcript == conversation.id() && state.revision == conversation.revision()
    }

    async fn changed(&mut self) -> Result<(), TranscriptSyncError> {
        tokio::select! {
            result = self.state.changed() => { result?; Ok(()) },
            result = self.transcript.changed() => result,
        }
    }
}

impl BlockSession {
    /// Open a fresh view with `None`, or rebind the prior view's private blocks.
    /// Drain `try_next` into the new core before accepting user commands.
    pub async fn open(client: Client, lease: Option<SessionLease>) -> Result<(SessionCoreConfig, Self), RuntimeError> {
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
        let (agent, conversation, agent_error) = match AgentUpdates::attach(&client, shared("agent/default")).await {
            Ok((handle, agent)) => (Some(handle), Some(agent), None),
            Err(TranscriptSyncError::Subscribe(
                error @ (RuntimeError::UnsupportedVersion { .. }
                | RuntimeError::WrongType
                | RuntimeError::TransportLost),
            )) => return Err(error),
            Err(error) => (None, None, Some(error.to_string())),
        };
        let config =
            projection::config(conversation.as_ref().map(|a| &a.state.current().state), &status.current().state);
        let mut view = Presentation::new(config.clone());
        let initial = match &conversation {
            Some(a) => view.update(&a.state.current().state, a.transcript.conversation()),
            None => view.notice(
                NoticeLevel::Error,
                &format!("Agent unavailable: {}", agent_error.as_deref().unwrap_or_default()),
            ),
        };
        let lease = lease.unwrap_or_default();
        let mut review = match lease.review {
            Some(ids) if lease.owner == Some(client.id()) => ReviewDriver::resume(client.clone(), ids),
            _ => ReviewDriver::new(client.clone()),
        };
        review.set_remote(agent.is_some());
        if lease.open && !review.is_open() {
            review.open(ReviewSource::Local(config.working_dir.clone()));
        }
        let updates = Updates::Shared { conversation, view: Box::new(view) };
        let mut session = Self::new(client, workspace, status, &config, agent, updates, review);
        session.agent_error = agent_error;
        session.ready.push_back(initial);
        Ok((config, session))
    }

    fn new(
        client: Client,
        workspace: BlockHandle<Workspace>,
        status: Watch<WorkspaceState>,
        config: &SessionCoreConfig,
        agent: Option<BlockHandle<Agent>>,
        updates: Updates,
        review: ReviewDriver,
    ) -> Self {
        Self {
            client,
            workspace,
            status,
            cwd: config.working_dir.clone(),
            agent,
            updates,
            review,
            agent_error: None,
            closed: false,
            ready: VecDeque::new(),
            queue: VecDeque::new(),
            reads: FuturesUnordered::new(),
        }
    }

    /// Retain identity, never queued commands or in-flight submissions.
    pub fn detach(self) -> SessionLease {
        SessionLease { owner: Some(self.client.id()), open: self.review.is_open(), review: self.review.detach() }
    }

    /// Agent failure does not prevent reading the workspace or reviewing changes.
    pub fn agent_error(&self) -> Option<&str> {
        self.agent_error.as_deref()
    }
}

impl SessionDriver for BlockSession {
    fn set_review_override(&mut self, source: Option<ReviewOverride>) {
        match &mut self.updates {
            #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
            Updates::Embedded(local) => local.source = source,
            Updates::Shared { .. } => drop(source),
        }
    }

    fn dispatch(&mut self, command: Command) {
        #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
        if let Updates::Embedded(local) = &self.updates
            && local.extension(&command)
        {
            self.queue.push_back(local.execute(command));
            return;
        }
        match command {
            Command::GitReview(GitReviewCommand::Open(_)) if matches!(self.updates, Updates::Shared { .. }) => {
                self.ready.extend(self.review.open(ReviewSource::Local(self.cwd.clone())).map(Input::Result));
            }
            Command::GitReview(command) => self.review.dispatch(command),
            Command::ReadWorkspaceStatus { .. } => {
                let workspace = self.workspace.clone();
                self.reads.push(Box::pin(async move { workspace.refresh().await.err().as_ref().map(failed) }));
            }
            Command::LoadArtifact { id, .. } => {
                self.reads.push(Box::pin(commands::artifact(self.client.clone(), self.agent.clone(), id)));
            }
            Command::View(ViewAction::Notice(level, text)) => match &mut self.updates {
                Updates::Shared { view, .. } => self.ready.push_back(view.notice(level, &text)),
                #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
                Updates::Embedded(_) => unreachable!("local notices are host extensions"),
            },
            command => {
                self.queue.push_back(Box::pin(commands::execute(self.client.clone(), self.agent.clone(), command)));
            }
        }
    }

    fn try_next(&mut self) -> Option<Input> {
        self.next().now_or_never()
    }

    async fn next(&mut self) -> Input {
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
                        Outcome::Inputs(inputs) => self.ready.extend(inputs),
                        Outcome::Listing(revision) => if let Updates::Shared { conversation: Some(agent), .. } = &mut self.updates {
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
                result = self.updates.next(&self.cwd) => match result {
                    Ok(Some(input)) => return input,
                    Ok(None) => (),
                    Err(error) => {
                        self.agent = None;
                        self.agent_error = Some(error.clone());
                        self.ready.extend(self.review.agent_failed().map(Input::Result));
                        match &mut self.updates {
                            Updates::Shared {view, conversation} => {
                                let agent = conversation.take().expect("only an attached agent can fail");
                                return view.unavailable(&error, agent.transcript.into_conversation());
                            }
                            #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
                            Updates::Embedded(_) => (),
                        }
                    }
                }
            }
            self.closed = true;
            return Input::Event(AcpEvent::ConnectionClosed);
        }
    }

    async fn shutdown(self) {
        self.review.shutdown().await;
        #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
        if let Updates::Embedded(local) = self.updates {
            let _ = local.runtime.shutdown().await;
        }
    }
}

impl Updates {
    async fn next(&mut self, cwd: &Path) -> Result<Option<Input>, String> {
        match self {
            #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
            Self::Embedded(local) => Ok(local.next().await),
            Self::Shared { conversation: None, .. } => pending().await,
            Self::Shared { conversation: Some(agent), view } => loop {
                let state = &agent.state.current().state;
                if agent.listing.is_some_and(|revision| state.list_revision >= revision) {
                    agent.listing = None;
                    let sessions = state
                        .sessions
                        .iter()
                        .map(|s| SessionInfo::new(s.id.clone(), cwd.to_owned()).title(s.title.clone()))
                        .collect();
                    return Ok(Some(Input::Result(CommandResult::SessionsListed(Ok(sessions)))));
                }
                agent.changed().await.map_err(|e| e.to_string())?;
                if agent.in_sync() {
                    return Ok(Some(view.update(&agent.state.current().state, agent.transcript.conversation())));
                }
            },
        }
    }
}

fn summary(state: &WorkspaceState) -> WorkspaceStatus {
    WorkspaceStatus { display_dir: state.display_dir.clone(), git_ref: state.git_ref.clone() }
}

fn failed(error: &impl ToString) -> Input {
    Input::Result(CommandResult::BackgroundFailed(error.to_string()))
}
