use agent_client_protocol::Error as AcpError;
use agent_client_protocol::v2::schema::Implementation;
use foxfire_acp::client::{AcpClientError, AcpEvent};
use foxfire_acp::conversation::{ConversationContent, Notice, NoticeLevel};
use foxfire_core::command::CommandResult;
use foxfire_core::connection::ConnectionError;
use foxfire_core::runtime::SessionRuntime;
use foxfire_core::session_core::{AgentInput, AgentSession, SessionState};
use std::io;
use tokio::sync::oneshot::error::RecvError;
use tokio::task::JoinError;

#[derive(Debug, thiserror::Error)]
pub(crate) enum TestError {
    #[error(transparent)]
    Client(#[from] AcpClientError),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Connection(#[from] ConnectionError),
    #[error(transparent)]
    Acp(#[from] AcpError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Task(#[from] JoinError),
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

pub(crate) fn client_info() -> Implementation {
    Implementation::new("client-core-test", "1")
}

pub(crate) use foxfire_acp::testing::run_local;
pub(crate) use foxfire_core::testing::LiveSession;

pub(crate) fn deliver(core: &mut AgentSession, result: CommandResult) {
    core.on_input(AgentInput::Result(result));
}

pub(crate) fn receive(core: &mut AgentSession, event: impl Into<AcpEvent>) {
    core.on_input(AgentInput::Event(event.into()));
}

pub(crate) fn notices(core: &SessionState, level: NoticeLevel) -> Vec<&str> {
    core.conversation()
        .items()
        .iter()
        .filter_map(|item| match item.content() {
            ConversationContent::Notice(Notice { level: shown, text }) if *shown == level => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

pub(crate) fn offline() -> AcpClientError {
    AcpClientError::Protocol(AcpError::new(-32603, "offline"))
}

pub(crate) async fn next_result(runtime: &mut SessionRuntime) -> CommandResult {
    loop {
        if let AgentInput::Result(result) = runtime.next().await {
            return result;
        }
    }
}
