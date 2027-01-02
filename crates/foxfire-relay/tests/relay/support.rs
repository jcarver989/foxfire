use foxfire_blocks::agent::AgentError;
use foxfire_relay::BlocksError;
use foxfire_runtime::{CallError, RpcError, RuntimeError, TransportError, WebSocketError};
use std::io;

#[derive(Debug, thiserror::Error)]
pub(crate) enum TestError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    #[error(transparent)]
    WebSocket(#[from] tokio_tungstenite::tungstenite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Blocks(#[from] BlocksError),
    #[error(transparent)]
    Transport(#[from] TransportError),
    #[error(transparent)]
    Connect(#[from] WebSocketError),
    #[error(transparent)]
    Rpc(#[from] RpcError),
    #[error(transparent)]
    Acp(#[from] agent_client_protocol::Error),
    #[error(transparent)]
    Agent(#[from] CallError<AgentError>),
    #[error("the connection or recorder closed")]
    Closed,
}
