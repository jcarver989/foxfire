#[path = "agent_test.rs"]
mod agent_test;
#[path = "code_review_test.rs"]
mod code_review_test;
#[path = "diff_test.rs"]
mod diff_test;
#[path = "file_tree_test.rs"]
mod file_tree_test;
#[path = "launch_test.rs"]
mod launch_test;
#[cfg(feature = "websocket")]
#[path = "remote_test.rs"]
mod remote_test;
#[path = "review_test.rs"]
mod review_test;
#[path = "session_test.rs"]
mod session_test;
#[path = "transcript_test.rs"]
mod transcript_test;
#[path = "workspace_test.rs"]
mod workspace_test;

use agent_client_protocol::v2::schema::{
    AgentCapabilities, Implementation, NewSessionResponse, PromptCapabilities, PromptImageCapabilities, PromptRequest,
    RequestPermissionOutcome, RequestPermissionResponse, SessionCapabilities, SessionInfo,
};
use clankerdiff_client::ConnectionState;
use foxfire_acp::testing::{FakeAgent, FakeAgentRequests, model_select};
use foxfire_artifacts::ArtifactHost;
use foxfire_blocks::agent::{Agent, AgentError, AgentExt, AgentHost, TranscriptDetail, TranscriptSyncError};
use foxfire_blocks::diff::{Diff, DiffConfig, DiffError, DiffView, DocumentRevision, Side};
use foxfire_blocks::file_tree::{FileTree, TreeConfig, TreeError};
use foxfire_blocks::files::{InvalidPath, RepoPath};
use foxfire_blocks::prelude::*;
use foxfire_blocks::review::{DeliveryError, ReviewError};
#[cfg(feature = "websocket")]
use foxfire_blocks::session::OpenError;
use foxfire_blocks::session::{BlockSession, SessionLease};
use foxfire_blocks::workspace::WorkspaceError;
use foxfire_blocks::{CodeReview, wait_for_document, workspace};
use foxfire_core::command::{Reply, RequestId};
use foxfire_core::composer::submission::Submission;
use foxfire_core::connection::Connection;
use foxfire_core::elicitation::{ElicitationAnswer, ElicitationId};
use foxfire_core::session_core::{Effect, SessionView, SessionViewConfig, ViewInput};
use foxfire_core::session_model::WorkspaceAccess;
use foxfire_core::testing::TestWorkspace;
use foxfire_runtime::WatchError;
use foxfire_runtime::{BlockHandle, CallError, Client, RpcError, Runtime, RuntimeError, StreamError};
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::path::Path;
use std::{fs, io};
use thiserror::Error;
use tokio::sync::oneshot::error::RecvError;
use tokio::sync::{mpsc, oneshot};

pub(crate) type TestResult<T = ()> = Result<T, TestError>;

#[derive(Debug, Error)]
pub(crate) enum TestError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Path(#[from] InvalidPath),
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    #[error(transparent)]
    Workspace(#[from] CallError<WorkspaceError>),
    #[error(transparent)]
    Tree(#[from] CallError<TreeError>),
    #[error(transparent)]
    Diff(#[from] CallError<DiffError>),
    #[error(transparent)]
    Stream(#[from] StreamError),
    #[error(transparent)]
    Rpc(#[from] RpcError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Agent(#[from] CallError<AgentError>),
    #[error(transparent)]
    Review(#[from] CallError<ReviewError>),
    #[error(transparent)]
    Delivery(#[from] DeliveryError),
    #[error(transparent)]
    Transcript(#[from] TranscriptSyncError),
    #[error(transparent)]
    Watch(#[from] WatchError),
    #[error(transparent)]
    Upstream(#[from] agent_client_protocol::Error),
    #[error(transparent)]
    Receiver(#[from] RecvError),
    #[cfg(feature = "websocket")]
    #[error(transparent)]
    Open(#[from] OpenError),
    #[error("stream ended")]
    Ended,
}

struct Fixture {
    host: Runtime,
    client: Client,
    repo: TestWorkspace,
}

impl Fixture {
    async fn open(repo: TestWorkspace) -> TestResult<Self> {
        let host = workspace::builder(repo.root()).await?.build()?;
        Self::connect(repo, host).await
    }

    async fn connect(repo: TestWorkspace, host: Runtime) -> TestResult<Self> {
        let client = crate::client(&host).await?;
        Ok(Self { host, client, repo })
    }

    async fn tree(&self, root: Option<&str>) -> TestResult<BlockHandle<FileTree>> {
        let root = root.map(RepoPath::parse).transpose()?;
        Ok(self.client.create::<FileTree>(TreeConfig { root }).await?)
    }

    async fn diff(&self) -> TestResult<BlockHandle<Diff>> {
        Ok(self.client.create::<Diff>(DiffConfig::default()).await?)
    }

    async fn shutdown(self) -> TestResult {
        drop(self.client);
        Ok(self.host.shutdown().await?)
    }
}

pub(crate) async fn wait_for_review(session: &mut BlockSession) {
    loop {
        if let ViewInput::GitReview(state) = session.next().await {
            assert!(!matches!(state.connection, ConnectionState::Failed(_)), "{state:?}");
            assert!(!state.capabilities.repository);
            if state.snapshot.is_some() {
                return;
            }
        }
    }
}

async fn ready(diff: &BlockHandle<Diff>, path: &str) -> TestResult<DocumentRevision> {
    Ok(wait_for_document(&mut diff.watch().await?, &RepoPath::parse(path)?).await?)
}

struct AttachedSession {
    session: BlockSession,
    core: SessionView,
}

impl AttachedSession {
    async fn open(client: &Client, lease: Option<SessionLease>) -> TestResult<Self> {
        let (config, session) = BlockSession::open(client.clone(), lease).await?;
        Self::new(config, session)
    }

    fn new(config: SessionViewConfig, mut session: BlockSession) -> TestResult<Self> {
        assert_eq!(config.model.workspace_access(), WorkspaceAccess::Remote);
        let mut core = SessionView::new(config);
        core.on_input(session.try_next().ok_or(TestError::Ended)?);
        Ok(Self { session, core })
    }

    fn submit(&mut self, origin: Option<RequestId>, draft: Submission) {
        self.core.submit(origin, draft);
        self.dispatch();
    }

    fn dispatch(&mut self) {
        for effect in self.core.take_effects() {
            if let Effect::Dispatch(intent) = effect {
                self.session.dispatch(intent);
            }
        }
    }

    async fn next(&mut self) {
        let input = self.session.next().await;
        assert!(!matches!(input, ViewInput::Failed(_)));
        self.core.on_input(input);
    }

    async fn list_sessions(&mut self) {
        self.core.list_sessions();
        self.dispatch();
        self.effect(|effect| {
            let Effect::Reply(None, Reply::SessionsListed(sessions)) = effect else { return false };
            assert_eq!(sessions.len(), 1);
            assert_eq!(sessions[0].session_id.to_string(), "saved");
            true
        })
        .await;
    }

    async fn effect(&mut self, matches: impl Fn(&Effect) -> bool) {
        self.until(|core| core.take_effects().iter().any(&matches)).await;
    }

    async fn until(&mut self, ready: impl Fn(&mut SessionView) -> bool) {
        while !ready(&mut self.core) {
            self.next().await;
        }
    }

    async fn allow(
        &mut self,
        id: ElicitationId,
        answer: oneshot::Receiver<Result<RequestPermissionResponse, agent_client_protocol::Error>>,
    ) -> TestResult {
        self.core.answer_elicitation(id, ElicitationAnswer::Choose("allow".into()));
        self.dispatch();
        assert!(matches!(self.drive(answer).await??.outcome, RequestPermissionOutcome::Selected(_)));
        Ok(())
    }

    async fn drive<T>(&mut self, pending: impl Future<Output = T>) -> T {
        tokio::pin!(pending);
        loop {
            tokio::select! {
                () = self.next() => {},
                result = &mut pending => return result,
            }
        }
    }
}

pub(super) struct AgentFixture {
    host: Runtime,
    client: Client,
    repo: TestWorkspace,
    requests: FakeAgentRequests,
}

/// An agent with two saved sessions, only one of them in its workspace.
pub(super) struct AgentFixtureBuilder {
    access: WorkspaceAccess,
    detail: TranscriptDetail,
    latest: bool,
    agent: fn(FakeAgent, &Path) -> FakeAgent,
}

impl Default for AgentFixtureBuilder {
    fn default() -> Self {
        Self {
            access: WorkspaceAccess::Local,
            detail: TranscriptDetail::Redacted,
            latest: false,
            agent: |agent, _| agent,
        }
    }
}

impl AgentFixtureBuilder {
    fn access(mut self, access: WorkspaceAccess) -> Self {
        self.access = access;
        self
    }

    /// Show clients the whole conversation.
    fn full(mut self) -> Self {
        self.detail = TranscriptDetail::Full;
        self
    }

    /// Resume the latest saved session, as a process host does.
    fn latest(mut self) -> Self {
        self.latest = true;
        self
    }

    /// Change what the agent offers, given its workspace.
    fn agent(mut self, agent: fn(FakeAgent, &Path) -> FakeAgent) -> Self {
        self.agent = agent;
        self
    }

    async fn build(self) -> TestResult<AgentFixture> {
        let Self { access, detail, latest, agent: customize } = self;
        let repo = TestWorkspace::new();
        let root = repo.root().to_owned();
        let (send, mut receive) = mpsc::channel(1);
        let factory = move || {
            let send = send.clone();
            let root = root.clone();
            async move {
                let model = model_select("base", &[("base", "Base"), ("fast", "Fast")]);
                let prompt = PromptCapabilities::new().image(PromptImageCapabilities::new());
                let capabilities = AgentCapabilities::new().session(SessionCapabilities::new().prompt(prompt));
                let agent = FakeAgent::default()
                    .capabilities(capabilities)
                    .new_session_response(NewSessionResponse::new("root").config_options(vec![model]))
                    .mcp_acp()
                    .sessions(vec![
                        SessionInfo::new("saved", root.clone()),
                        SessionInfo::new("outside", root.join("other")),
                    ])
                    .replay_message("saved", "restored");
                let (agent, requests) = customize(agent, &root).capture();
                let upstream =
                    ArtifactHost::temporary(agent.agent()).map_err(|e| RuntimeError::Factory(e.to_string()))?;
                let connection = Connection::connect_to(Implementation::new("test", "1"), upstream)
                    .await
                    .map_err(|e| RuntimeError::Factory(e.to_string()))?;
                let session = if latest {
                    AgentHost::open_latest(connection, root).await?
                } else {
                    let opened = connection.open_with_access(None, root, access).await;
                    opened.map_err(|e| RuntimeError::Factory(e.to_string()))?
                };
                send.send(requests).await.map_err(|_| RuntimeError::Closed)?;
                Ok(session)
            }
        };
        let host = AgentHost::register_with(foxfire_blocks::workspace::builder(repo.root()).await?, detail, factory)
            .build()?;
        AgentHost::ensure(&host).await?;
        let requests = receive.recv().await.ok_or(TestError::Ended)?;
        let client = crate::client(&host).await?;
        Ok(AgentFixture { host, client, repo, requests })
    }
}

impl AgentFixture {
    async fn open() -> TestResult<Self> {
        AgentFixtureBuilder::default().build().await
    }

    async fn session() -> TestResult<(Self, AttachedSession)> {
        let fixture = Self::open().await?;
        let view = fixture.view().await?;
        Ok((fixture, view))
    }

    async fn view(&self) -> TestResult<AttachedSession> {
        AttachedSession::open(&self.client, None).await
    }

    async fn shutdown_view(self, view: AttachedSession) -> TestResult {
        view.session.shutdown().await;
        self.shutdown().await
    }

    async fn shutdown(self) -> TestResult {
        Ok(self.host.shutdown().await?)
    }

    async fn prompt(&mut self) -> TestResult<PromptRequest> {
        self.requests.received::<PromptRequest>().recv().await.ok_or(TestError::Ended)
    }

    async fn send_without_reply(&mut self, view: &mut AttachedSession) -> TestResult {
        while let Some(input) = view.session.try_next() {
            view.core.on_input(input);
        }
        self.prompt().await?;
        Ok(())
    }

    async fn assert_restored(
        &mut self,
        view: &mut AttachedSession,
        origin: Option<RequestId>,
        draft: &Submission,
        warning: &str,
    ) {
        // A later command fences recovery, even if a buggy implementation never restores the draft.
        view.core.list_sessions();
        view.dispatch();
        let mut restored = false;
        let mut warned = false;
        loop {
            match view.session.next().await {
                ViewInput::Reply(None, Reply::SessionsListed(_)) => break,
                ViewInput::Reply(to, Reply::SubmissionRestored(value)) => {
                    assert!(!restored);
                    assert_eq!(to, origin);
                    assert_eq!(&value, draft);
                    restored = true;
                }
                ViewInput::Failed(message) => {
                    assert!(restored && !warned && message.contains(warning), "{message}");
                    warned = true;
                }
                ViewInput::ConnectionClosed => panic!("connection closed during recovery"),
                _ => {}
            }
        }
        self.assert_no_prompt();
        assert!(restored && warned, "expected a restored draft and a warning about {warning}");
    }

    fn assert_no_prompt(&mut self) {
        assert!(self.requests.received::<PromptRequest>().try_recv().is_err(), "unexpected prompt");
    }

    async fn start(&mut self, text: &str) -> TestResult<BlockHandle<Agent>> {
        let agent = self.attach().await?;
        agent.prompt(text.into()).await?;
        self.prompt().await?;
        Ok(agent)
    }

    async fn attach(&self) -> TestResult<BlockHandle<Agent>> {
        let id = *AgentHost::ensure(&self.host).await?.id();
        Ok(self.client.attach(id).await?)
    }
}
