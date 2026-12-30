use agent_client_protocol::v2::schema::{AuthMethod, AuthMethodId, SessionId};
#[cfg(not(target_arch = "wasm32"))]
use foxfire_acp::client::AcpClientError;
#[cfg(not(target_arch = "wasm32"))]
use foxfire_acp::websocket;
use foxfire_blocks::session::OpenError;
#[cfg(not(target_arch = "wasm32"))]
use foxfire_core::connection::ConnectionError;
use foxfire_core::session_core::{Intent, SessionViewConfig, ViewInput};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

/// The intent and event channels for one attachment. Dropping them disconnects only this client.
pub struct SessionLink {
    pub intents: UnboundedSender<Intent>,
    pub events: UnboundedReceiver<SessionEvent>,
}

/// How a thread asks for its session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Opening {
    /// The session to resume, rather than starting a new one.
    pub resume: Option<SessionId>,
    /// The method to sign in to the agent with first, once it has asked for one.
    pub sign_in: Option<AuthMethodId>,
}

/// Events sent by the backend to the shared thread controller.
#[allow(clippy::large_enum_variant, reason = "streamed inputs are the common case; keep them inline in the channel")]
pub enum SessionEvent {
    Launched(String),
    /// A session is open, with whatever its agent replayed while it opened.
    Connected(Box<SessionViewConfig>, Vec<ViewInput>),
    OpenReview,
    ConnectFailed(ConnectFailure),
    Input(ViewInput),
}

/// Why a session could not be opened, and so what would help.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ConnectFailure {
    /// A later attempt may succeed.
    #[error("{0}")]
    Retryable(String),
    /// The user has to sign in first.
    #[error("{0}")]
    Unauthenticated(String),
    /// The agent opens no session until the user signs in to it, with one of these methods.
    #[error("Sign in to the agent to start this thread")]
    AgentSignIn(Vec<AuthMethod>),
    /// The session is over, and cannot be opened again.
    #[error("{0}")]
    Ended(String),
    #[error("{0}")]
    Other(String),
}

#[cfg(not(target_arch = "wasm32"))]
impl From<websocket::ConnectError> for ConnectFailure {
    fn from(error: websocket::ConnectError) -> Self {
        let reason = if error.is_retryable() { Self::Retryable } else { Self::Other };
        reason(error.to_string())
    }
}

impl From<OpenError> for ConnectFailure {
    fn from(error: OpenError) -> Self {
        let reason = if error.is_retryable() { Self::Retryable } else { Self::Other };
        reason(error.to_string())
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl From<ConnectionError> for ConnectFailure {
    fn from(error: ConnectionError) -> Self {
        let reason = match &error {
            ConnectionError::SignInRequired(methods) => return Self::AgentSignIn(methods.clone()),
            ConnectionError::Acp(AcpClientError::AgentCrashed(_)) => Self::Retryable,
            ConnectionError::Acp(AcpClientError::Protocol(_)) => Self::Other,
        };
        reason(error.to_string())
    }
}
