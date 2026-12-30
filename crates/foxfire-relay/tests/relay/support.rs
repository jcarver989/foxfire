use foxfire_relay::BlocksError;
use foxfire_runtime::{RpcError, RuntimeError, TransportError, WebSocketError};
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
    #[error("the connection or recorder closed")]
    Closed,
}
