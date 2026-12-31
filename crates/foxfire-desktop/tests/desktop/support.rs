use crate::harness::DesktopHarness;
use agent_client_protocol::v2::schema::{
    CreateElicitationRequest, ElicitationFormMode, ElicitationSchema, ElicitationSessionScope, StringPropertySchema,
    UpdateSessionNotification,
};
use agent_client_protocol::{Client, ConnectionTo, Error as AcpError};
use clankerdiff_core::FilesMode;
use foxfire_acp::testing::texts as conversation_texts;
use foxfire_acp::testing::{FakeAgent, Question};
use foxfire_acp::websocket::WebSocketTransport;
use foxfire_blocks::workspace;
use foxfire_desktop::agents::{AddAgentError, AgentProfile, Agents, project_agents_file};
use foxfire_desktop::target::ConnectError;
use foxfire_desktop::threads::{Thread, ThreadStatus};
use foxfire_runtime::{FrameTransport, Grants, RpcServer, RuntimeError};
use rouge::core::Rect;
use rouge::core::testing::TestError as UiError;
use serde_json::json;
use std::fs;
use std::io;
use std::path::Path;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::runtime::{Builder, Runtime};
use tokio::sync::mpsc::error::TryRecvError;
use tokio::sync::oneshot::{self, error::RecvError};
use tokio::sync::watch;
use tokio::task::JoinError;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::{HeaderMap, StatusCode};
use tokio_tungstenite::{accept_async, accept_hdr_async};

#[derive(Debug, thiserror::Error)]
pub(crate) enum TestError {
    #[error(transparent)]
    Ui(#[from] UiError),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Acp(#[from] AcpError),
    #[error(transparent)]
    AddAgent(#[from] AddAgentError),
    #[error(transparent)]
    Connect(#[from] ConnectError),
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    #[error(transparent)]
    Task(#[from] JoinError),
    #[error(transparent)]
    MissingRequest(#[from] TryRecvError),
    #[error(transparent)]
    Unanswered(#[from] RecvError),
    #[error("missing: {0}")]
    Missing(&'static str),
}

impl From<&'static str> for TestError {
    fn from(expected: &'static str) -> Self {
        Self::Missing(expected)
    }
}

pub(crate) fn replying(session_id: &str, reply: &str) -> FakeAgent {
    FakeAgent::new(session_id).prompt_reply(reply)
}

pub(crate) fn send_all(
    connection: &ConnectionTo<Client>,
    notifications: impl IntoIterator<Item = UpdateSessionNotification>,
) -> Result<(), AcpError> {
    notifications.into_iter().try_for_each(|notification| connection.send_notification(notification))
}

pub(crate) fn texts(thread: Thread) -> Vec<String> {
    thread.with_core(|core| conversation_texts(core.conversation())).unwrap_or_default()
}

pub(crate) fn asking_name() -> FakeAgent {
    FakeAgent::new("alpha-session").prompt_asks("Who are you?", Question::Form(name_form()))
}

pub(crate) fn name_form() -> ElicitationSchema {
    ElicitationSchema::new().property("name", StringPropertySchema::new().title("Name"), true)
}

pub(crate) fn name_question() -> CreateElicitationRequest {
    let form = ElicitationFormMode::new(ElicitationSessionScope::new("alpha-session"), name_form());
    CreateElicitationRequest::new(form, "Who are you?")
}

pub(crate) fn asked(agent: FakeAgent) -> (DesktopHarness, Thread) {
    let (mut harness, thread) = DesktopHarness::alpha(agent);
    thread.send("go".into());
    harness.run_until(|_| thread.status() == ThreadStatus::NeedsInput);
    (harness, thread)
}

pub(crate) fn files_mode(harness: &DesktopHarness, thread: Thread) -> Option<FilesMode> {
    harness.app().diff_review(thread).map(|review| review.with(|review| review.session().files_mode()))
}

pub(crate) fn choose(harness: &mut DesktopHarness, row: &str, entry: &str) -> Result<(), UiError> {
    harness.right_click(row)?;
    harness.click(entry)
}

pub(crate) trait Edges {
    fn left(&self) -> f32;
    fn right(&self) -> f32;
    fn top(&self) -> f32;
    fn bottom(&self) -> f32;
}

impl Edges for Rect {
    fn left(&self) -> f32 {
        self.origin.x
    }

    fn right(&self) -> f32 {
        self.max().x
    }

    fn top(&self) -> f32 {
        self.origin.y
    }

    fn bottom(&self) -> f32 {
        self.max().y
    }
}

pub(crate) struct WebSocketServer {
    pub(crate) url: String,
    pub(crate) headers: oneshot::Receiver<HeaderMap>,
}

pub(crate) async fn serve_websocket(agent: FakeAgent) -> io::Result<WebSocketServer> {
    serve_websocket_refusing(agent, 0, StatusCode::OK).await
}

pub(crate) async fn serve_websocket_stalling(agent: FakeAgent) -> io::Result<WebSocketServer> {
    websocket_server(agent, true, 0, StatusCode::OK).await
}

pub(crate) async fn serve_websocket_refusing(
    agent: FakeAgent,
    refusals: usize,
    status: StatusCode,
) -> io::Result<WebSocketServer> {
    websocket_server(agent, false, refusals, status).await
}

#[allow(clippy::result_large_err, reason = "tungstenite's handshake callback returns its error response unboxed")]
async fn websocket_server(
    agent: FakeAgent,
    stall_first: bool,
    refusals: usize,
    status: StatusCode,
) -> io::Result<WebSocketServer> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("ws://{}", listener.local_addr()?);
    let (headers_tx, headers) = oneshot::channel();
    tokio::spawn(async move {
        let _stalled = if stall_first { Some(listener.accept().await?.0) } else { None };
        for _ in 0..refusals {
            let (stream, _) = listener.accept().await?;
            refuse(stream, status).await;
        }
        let (stream, _) = listener.accept().await?;
        let socket = accept_hdr_async(stream, |request: &Request, response: Response| {
            let _ = headers_tx.send(request.headers().clone());
            Ok(response)
        })
        .await
        .map_err(io::Error::other)?;
        let _ = Box::pin(agent.agent().connect_to(WebSocketTransport::new(socket))).await;
        io::Result::Ok(())
    });
    Ok(WebSocketServer { url, headers })
}

pub(crate) struct ServedDiff {
    pub(crate) url: String,
    _runtime: Runtime,
}

pub(crate) fn serve_diff(root: &Path) -> Result<ServedDiff, TestError> {
    let runtime = Builder::new_multi_thread().worker_threads(1).enable_all().build()?;
    let url = runtime.block_on(async {
        let host = workspace::builder(root).await?.build()?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("ws://{}/blocks/v1", listener.local_addr()?);
        tokio::spawn(async move {
            let server = RpcServer::new(&host, Duration::ZERO);
            while let Ok((stream, _)) = listener.accept().await {
                if let Ok(socket) = accept_async(stream).await {
                    server
                        .serve(
                            FrameTransport::from_websocket(socket),
                            "workspace".into(),
                            watch::channel(Grants::all()).1,
                        )
                        .await;
                }
            }
        });
        Ok::<_, TestError>(url)
    })?;
    Ok(ServedDiff { url, _runtime: runtime })
}

pub(crate) fn write_agents_file(root: &Path, config: &serde_json::Value) -> io::Result<()> {
    let file = project_agents_file(root);
    fs::create_dir_all(file.parent().unwrap_or(root))?;
    fs::write(file, config.to_string())
}

pub(crate) fn define_agent(root: &Path, name: &str, config: &serde_json::Value) -> io::Result<AgentProfile> {
    write_agents_file(root, &json!({ "agents": { name: config } }))?;
    Ok(Agents::new(None, None).catalog(root).get(name).cloned().expect("the agent is defined"))
}

#[allow(clippy::result_large_err, reason = "tungstenite's handshake callback returns its error response unboxed")]
async fn refuse(stream: TcpStream, status: StatusCode) {
    let _ = accept_hdr_async(stream, |_: &Request, _: Response| {
        let mut error = ErrorResponse::new(None);
        *error.status_mut() = status;
        Err(error)
    })
    .await;
}
