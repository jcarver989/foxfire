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
use crate::agent::{Agent, AgentState, TranscriptSync, TranscriptSyncError};
use crate::workspace::{self, Workspace, WorkspaceExt, WorkspaceState};
use agent_client_protocol::v2::schema::SessionInfo;
use foxfire_acp::client::AcpEvent;
use foxfire_acp::conversation::NoticeLevel;
use foxfire_core::command::{Command, CommandResult, GitReviewCommand, ReviewSource};
use foxfire_core::runtime::ReviewOverride;
use foxfire_core::session_core::{Input, SessionViewConfig, ViewAction};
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

struct Updates {
    conversation: Option<Box<AgentUpdates>>,
    view: Presentation,
    #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
    local: Option<native::Embedded>,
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
        let updates = Self::subscribe(&handle).await?;
        Ok((handle, updates))
    }

    async fn subscribe(handle: &BlockHandle<Agent>) -> Result<Box<Self>, TranscriptSyncError> {
        let state = handle.watch().await?;
        let transcript = TranscriptSync::attach(handle).await?;
        let mut agent = Box::new(Self { state, transcript, listing: None });
        while !agent.same_conversation() {
            agent.changed().await?;
        }
        Ok(agent)
    }

    fn same_conversation(&self) -> bool {
        let state = &self.state.current().state;
        let conversation = self.transcript.conversation();
        // State coalesces independently of transcript events. Only a generation change requires resynchronization.
        state.transcript == conversation.id()
    }

    async fn changed(&mut self) -> Result<(), TranscriptSyncError> {
        tokio::select! {
            result = self.state.changed() => { result?; },
            result = self.transcript.changed() => result?,
        }
        // Coalesce edits already in the mailbox (notably the title before a notification),
        // but never wait for the other subscription or starve the application input loop.
        for _ in 0..64 {
            let Some(()) = self.drain_ready()? else { break };
        }
        Ok(())
    }

    fn drain_ready(&mut self) -> Result<Option<()>, TranscriptSyncError> {
        if let Some(state) = self.state.changed().now_or_never() {
            state?;
            return Ok(Some(()));
        }
        self.transcript.changed().now_or_never().transpose()
    }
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
        let lease = lease.unwrap_or_default();
        let mut review = match lease.review {
            Some(ids) if lease.owner == Some(client.id()) => ReviewDriver::resume(client.clone(), ids),
            _ => ReviewDriver::new(client.clone()),
        };
        review.set_remote(agent.is_some());
        if lease.open && !review.is_open() {
            review.open(ReviewSource::Local(config.model.working_dir().to_owned()));
        }
        let updates = Updates::new(conversation, &config);
        let mut session = Self::new(client, workspace, status, &config, agent, updates, review);
        if let Some(error) = &agent_error {
            session
                .ready
                .push_back(session.updates.view.notice(NoticeLevel::Error, &format!("Agent unavailable: {error}")));
        }
        session.agent_error = agent_error;
        session.start_file_listing();
        Ok((config, session))
    }

    fn new(
        client: Client,
        workspace: BlockHandle<Workspace>,
        status: Watch<WorkspaceState>,
        config: &SessionViewConfig,
        agent: Option<BlockHandle<Agent>>,
        updates: Updates,
        review: ReviewDriver,
    ) -> Self {
        let mut session = Self {
            client,
            workspace,
            status,
            cwd: config.model.working_dir().to_owned(),
            agent,
            updates,
            review,
            agent_error: None,
            closed: false,
            ready: VecDeque::new(),
            queue: VecDeque::new(),
            reads: FuturesUnordered::new(),
        };
        if let Some(agent) = &session.updates.conversation {
            session
                .ready
                .push_back(session.updates.view.update(&agent.state.current().state, agent.transcript.conversation()));
        }
        session
    }

    /// Retain identity, never queued commands or in-flight submissions.
    pub fn detach(self) -> SessionLease {
        SessionLease { owner: Some(self.client.id()), open: self.review.is_open(), review: self.review.detach() }
    }

    /// Agent failure does not prevent reading the workspace or reviewing changes.
    pub fn agent_error(&self) -> Option<&str> {
        self.agent_error.as_deref()
    }

    /// Use the configured native review endpoint, if any.
    pub fn set_review_override(&mut self, source: Option<ReviewOverride>) {
        #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
        if let Some(local) = &mut self.updates.local {
            local.source = source;
        }
        #[cfg(not(all(feature = "host", not(target_arch = "wasm32"))))]
        drop(source);
    }

    /// Queue a view command without replaying it on reconnect.
    pub fn dispatch(&mut self, command: Command) {
        #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
        if let Some(local) = &self.updates.local
            && local.extension(&command)
        {
            self.queue.push_back(local.execute(command));
            return;
        }
        match command {
            Command::GitReview(GitReviewCommand::Open(_)) if !self.updates.embedded() => {
                self.ready.extend(self.review.open(ReviewSource::Local(self.cwd.clone())).map(Input::Result));
            }
            Command::GitReview(command) => self.review.dispatch(command),
            Command::ReadWorkspaceStatus { .. } => {
                let workspace = self.workspace.clone();
                self.reads.push(Box::pin(async move { workspace.refresh().await.err().as_ref().map(failed) }));
            }
            Command::LoadArtifact { id, .. } => {
                let transcript = self.updates.conversation.as_ref().map(|a| a.transcript.conversation().id());
                self.reads.push(Box::pin(commands::artifact(self.client.clone(), transcript, id)));
            }
            Command::View(ViewAction::Notice(level, text)) => {
                self.ready.push_back(self.updates.view.notice(level, &text));
            }
            command => {
                self.queue.push_back(Box::pin(commands::execute(self.agent.clone(), command)));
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
                        Outcome::Inputs(inputs) => self.ready.extend(inputs),
                        Outcome::Listing(revision) => if !self.updates.embedded() && let Some(agent) = &mut self.updates.conversation {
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
                        if !self.updates.embedded() && let Some(agent) = self.updates.conversation.take() {
                            return self.updates.view.unavailable(&error, agent.transcript.into_conversation());
                        }
                    }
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
        if let Some(local) = self.updates.local {
            let _ = local.runtime.shutdown().await;
        }
    }
}

impl Updates {
    fn new(conversation: Option<Box<AgentUpdates>>, config: &SessionViewConfig) -> Self {
        Self {
            conversation,
            view: Presentation::new(config),
            #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
            local: None,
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

    async fn next(&mut self, cwd: &Path) -> Result<Option<Input>, String> {
        let Some(agent) = &mut self.conversation else { return pending().await };
        loop {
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
            tokio::select! {
                native = async {
                    #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
                    if let Some(local) = &mut self.local { return local.next().await; }
                    pending().await
                } => return Ok(native),
                result = agent.changed() => result.map_err(|e| e.to_string())?,
            }
            if agent.same_conversation() {
                return Ok(Some(self.view.update(&agent.state.current().state, agent.transcript.conversation())));
            }
        }
    }
}

fn summary(state: &WorkspaceState) -> WorkspaceStatus {
    WorkspaceStatus { display_dir: state.display_dir.clone(), git_ref: state.git_ref.clone() }
}

fn failed(error: &impl ToString) -> Input {
    Input::Result(CommandResult::BackgroundFailed(error.to_string()))
}
