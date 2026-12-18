use agent_client_protocol::v2::schema::{
    ContentBlock, Implementation, InitializeRequest, NewSessionRequest, PermissionOption, PermissionOptionKind,
    PromptRequest, ReplayFrom, ReplayFromStart, RequestPermissionOutcome, RequestPermissionRequest,
    RequestPermissionResponse, ResumeSessionRequest, SelectedPermissionOutcome, SessionId, SessionInfo, SessionUpdate,
    StateUpdate,
};
use agent_client_protocol::{ByteStreams, Responder};
use clankerdiff_git::testing::RepoFixtureBuilder;
use foxfire_acp::aether::{RemoteServerInfo, SessionPreviewParams};
use foxfire_acp::chat::{ChatChannelJoinParams, ClientMeta, FoxfireMeta, Participant};
use foxfire_acp::client::{AcpClient, AcpClientError, AcpEvent, connect_acp_client};
use foxfire_acp::testing::{FakeAgent, FakeAgentRequests, Question, initialize_request};
use foxfire_acp::websocket::WebSocketTransport;
use foxfire_core::connection::{ClientInfo, Connection, ConnectionError};
use foxfire_core::testing::LiveSession;
use foxfire_relay::{Relay, RelayError};
use serde_json::Value;
use std::any::Any;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio::task::{JoinHandle, spawn_local};
use tokio_tungstenite::connect_async;
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};

pub(crate) const SESSION: &str = "shared";

#[derive(Debug, thiserror::Error)]
pub(crate) enum TestError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Acp(#[from] AcpClientError),
    #[error(transparent)]
    Protocol(#[from] agent_client_protocol::Error),
    #[error(transparent)]
    WebSocket(#[from] tokio_tungstenite::tungstenite::Error),
    #[error(transparent)]
    Connection(#[from] ConnectionError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("the fake agent's recorder closed")]
    Closed,
}

pub(crate) struct RelayBuilder {
    agent: FakeAgent,
    repository: bool,
    chat: bool,
    events: bool,
    events_message_meta: Vec<String>,
    data_dir: Option<PathBuf>,
    saved_sessions: Vec<(&'static str, &'static str)>,
}

pub(crate) struct TestRelay {
    pub(crate) agent: FakeAgentRequests,
    pub(crate) url: String,
    /// The lines the relay reports its events on, which holds one line before the relay must wait for a reader.
    pub(crate) events: mpsc::Receiver<Vec<u8>>,
    last_seq: u64,
    cwd: PathBuf,
    _workspace: Box<dyn Any>,
    _data: Option<TempDir>,
    served: JoinHandle<Result<(), RelayError>>,
    agent_task: JoinHandle<()>,
}

impl RelayBuilder {
    pub(crate) fn new(agent: FakeAgent) -> Self {
        Self {
            agent,
            repository: false,
            chat: false,
            events: false,
            events_message_meta: Vec::new(),
            data_dir: None,
            saved_sessions: Vec::new(),
        }
    }

    pub(crate) fn saved_session(mut self, session_id: &'static str, updated_at: &'static str) -> Self {
        self.saved_sessions.push((session_id, updated_at));
        self
    }

    pub(crate) fn chat(mut self) -> Self {
        self.chat = true;
        self
    }

    pub(crate) fn events(mut self) -> Self {
        self.events = true;
        self
    }

    pub(crate) fn events_message_meta(mut self, key: &str) -> Self {
        self.events_message_meta.push(key.to_owned());
        self
    }

    pub(crate) fn data_dir(mut self, directory: &Path) -> Self {
        self.data_dir = Some(directory.to_path_buf());
        self
    }

    pub(crate) fn repository(mut self) -> Self {
        self.repository = true;
        self
    }

    pub(crate) async fn build(self) -> Result<TestRelay, TestError> {
        let (cwd, workspace): (PathBuf, Box<dyn Any>) = if self.repository {
            let repository = RepoFixtureBuilder::new().file("README.md", "first\n").committed().build();
            (repository.root().to_path_buf(), Box::new(repository))
        } else {
            let directory = TempDir::new()?;
            (directory.path().to_path_buf(), Box::new(directory))
        };
        let mut agent = self.agent;
        if !self.saved_sessions.is_empty() {
            let saved = self
                .saved_sessions
                .iter()
                .map(|(id, updated_at)| SessionInfo::new(*id, cwd.clone()).updated_at((*updated_at).to_owned()));
            agent = agent.sessions(saved.collect());
        }
        let (agent, requests) = agent.capture();
        let (relay_end, agent_end) = tokio::io::duplex(1 << 20);
        let (from_relay, to_relay) = tokio::io::split(agent_end);
        let agent_task = spawn_local(async move {
            let _ = agent.agent().connect_to(ByteStreams::new(to_relay.compat_write(), from_relay.compat())).await;
        });
        let (from_agent, to_agent) = tokio::io::split(relay_end);
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("ws://{}", listener.local_addr()?);
        let agent = ByteStreams::new(to_agent.compat_write(), from_agent.compat());
        let mut relay = Relay::new(cwd.clone());
        let data = if self.chat { Some(TempDir::new()?) } else { None };
        let data_dir = data.as_ref().map(|data| data.path().to_path_buf()).or(self.data_dir);
        if let Some(directory) = data_dir {
            relay = relay.data_dir(directory);
        }
        let (sink, events) = mpsc::channel(1);
        if self.events {
            relay = relay.events(EventSink(sink)).events_message_meta(self.events_message_meta);
        }
        let served = tokio::spawn(relay.serve(listener, agent));
        Ok(TestRelay {
            agent: requests,
            url,
            events,
            last_seq: 0,
            cwd,
            _workspace: workspace,
            _data: data,
            served,
            agent_task,
        })
    }
}

impl TestRelay {
    pub(crate) fn cwd(&self) -> PathBuf {
        self.cwd.clone()
    }

    pub(crate) async fn client(&self) -> Result<AcpClient, TestError> {
        self.connect(initialize_request()).await
    }

    pub(crate) async fn client_as(&self, participant: &str) -> Result<AcpClient, TestError> {
        let meta = ClientMeta { participant: Some(self::participant(participant)) }.to_meta();
        let client = self.connect(initialize_request().meta(meta)).await?;
        client.handle.request(NewSessionRequest::new(self.cwd())).await?;
        Ok(client)
    }

    pub(crate) async fn member(&self, participant: &str) -> Result<AcpClient, TestError> {
        let client = self.client_as(participant).await?;
        client.handle.request(ChatChannelJoinParams { session_id: SESSION.into(), after: None }).await?;
        Ok(client)
    }

    /// A frontend's own session core, connected to the relay's live session.
    pub(crate) async fn session_as(&self, participant: &str) -> Result<LiveSession, TestError> {
        let (socket, _) = connect_async(self.url.as_str()).await?;
        let program = Implementation::new("foxfire-test", "1");
        let client = ClientInfo { program, participant: Some(self::participant(participant)) };
        let connection = Connection::connect_to(client, WebSocketTransport::new(socket)).await?;
        Ok(LiveSession::start(connection.open_remote(None).await?))
    }

    pub(crate) async fn creator(&self) -> Result<AcpClient, TestError> {
        let client = self.client().await?;
        client.handle.request(NewSessionRequest::new(self.cwd())).await?;
        Ok(client)
    }

    pub(crate) async fn joiner(&self, replay: bool) -> Result<AcpClient, TestError> {
        let client = self.client().await?;
        client.handle.request(resume(&self.cwd, replay)).await?;
        Ok(client)
    }

    pub(crate) async fn settle(&self, client: &AcpClient) -> Result<(), TestError> {
        client.handle.request(SessionPreviewParams { session_id: SESSION.to_owned() }).await?;
        Ok(())
    }

    /// The next event the relay reports that `reached` accepts.
    pub(crate) async fn activity(&mut self, reached: impl Fn(&Value) -> bool) -> Result<Value, TestError> {
        loop {
            let line = self.events.recv().await.ok_or_else(|| io::Error::other("the relay's events ended"))?;
            assert_eq!(line.last(), Some(&b'\n'), "an event is one whole line");
            let event: Value = serde_json::from_slice(&line)?;
            self.last_seq += 1;
            assert_eq!(event["seq"], self.last_seq, "no event is skipped: {event}");
            if reached(&event) {
                return Ok(event);
            }
        }
    }

    async fn connect(&self, request: InitializeRequest) -> Result<AcpClient, TestError> {
        let (socket, _) = connect_async(self.url.as_str()).await?;
        Ok(connect_acp_client(WebSocketTransport::new(socket), request).await?)
    }

    pub(crate) async fn stop_agent(&mut self) {
        self.agent_task.abort();
        let _ = (&mut self.agent_task).await;
    }

    pub(crate) async fn stopped(self) -> Result<(), RelayError> {
        let joined = self.served.await;
        joined.map_err(|error| RelayError::Io { context: "join the relay".into(), source: error.into() })?
    }
}

pub(crate) fn resume(cwd: &Path, replay: bool) -> ResumeSessionRequest {
    let request = ResumeSessionRequest::new(SESSION, cwd.to_path_buf());
    if replay { request.replay_from(ReplayFrom::Start(ReplayFromStart::new())) } else { request }
}

pub(crate) fn participant(id: &str) -> Participant {
    Participant { id: id.to_owned(), name: id.to_uppercase() }
}

pub(crate) fn live_session(client: &AcpClient) -> Option<SessionId> {
    RemoteServerInfo::from_meta(client.initialize_response.meta.as_ref())?.session_id
}

pub(crate) fn prompt(text: &str) -> PromptRequest {
    PromptRequest::new(SESSION, vec![text.into()])
}

pub(crate) async fn until<T>(
    client: &mut AcpClient,
    mut pick: impl FnMut(AcpEvent) -> Option<T>,
) -> Result<T, TestError> {
    loop {
        let event = client.event_rx.recv().await.ok_or_else(|| io::Error::other("the client's events ended"))?;
        if let Some(picked) = pick(event) {
            return Ok(picked);
        }
    }
}

pub(crate) async fn transcript(client: &mut AcpClient) -> Result<Vec<String>, TestError> {
    let mut texts = Vec::new();
    until(client, |event| {
        let AcpEvent::SessionUpdate(notification) = event else {
            return None;
        };
        match notification.update {
            SessionUpdate::StateUpdate(StateUpdate::Idle(_)) => return Some(()),
            SessionUpdate::UserMessage(message) => {
                texts.extend(message.content.value().into_iter().flatten().filter_map(text));
            }
            SessionUpdate::AgentMessageChunk(chunk) => texts.extend(text(&chunk.content)),
            _ => {}
        }
        None
    })
    .await?;
    Ok(texts)
}

pub(crate) fn asking_agent() -> FakeAgent {
    FakeAgent::new(SESSION).prompt_asks("Run it?", Question::Permission(permission_options()))
}

pub(crate) fn permission_options() -> Vec<PermissionOption> {
    vec![PermissionOption::new("allow", "Allow", PermissionOptionKind::AllowOnce)]
}

pub(crate) fn allow() -> RequestPermissionResponse {
    RequestPermissionResponse::new(RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new("allow")))
}

pub(crate) async fn permission(
    client: &mut AcpClient,
) -> Result<(RequestPermissionRequest, Responder<RequestPermissionResponse>), TestError> {
    until(client, |event| match event {
        AcpEvent::PermissionRequest { params, responder } => Some((*params, responder)),
        _ => None,
    })
    .await
}

struct EventSink(mpsc::Sender<Vec<u8>>);

impl Write for EventSink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.blocking_send(bytes.to_vec()).map_err(|_| io::ErrorKind::BrokenPipe)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn text(block: &ContentBlock) -> Option<String> {
    match block {
        ContentBlock::Text(text) => Some(text.text.clone()),
        _ => None,
    }
}
