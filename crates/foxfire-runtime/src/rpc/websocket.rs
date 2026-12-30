#[cfg(target_arch = "wasm32")]
mod browser;
#[cfg(not(target_arch = "wasm32"))]
mod native;

#[cfg(target_arch = "wasm32")]
pub use browser::connect_websocket;
#[cfg(not(target_arch = "wasm32"))]
pub use native::connect_websocket;

use thiserror::Error;

/// Why a runtime's WebSocket could not be opened. Never includes the URL or endpoint credentials.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum WebSocketError {
    #[error("invalid runtime WebSocket URL")]
    InvalidUrl,
    /// The server answered the handshake with this HTTP status. Browsers do not reveal it.
    #[error("the runtime WebSocket was rejected with HTTP status {0}; check the /blocks/v1 endpoint")]
    Rejected(u16),
    #[cfg_attr(not(target_arch = "wasm32"), error("could not connect to the runtime WebSocket"))]
    #[cfg_attr(target_arch = "wasm32", error("runtime WebSocket refused; check /blocks/v1 and --allow-origin"))]
    Unreachable,
}

impl WebSocketError {
    /// Whether a later attempt may succeed.
    pub fn is_retryable(self) -> bool {
        match self {
            Self::InvalidUrl => false,
            Self::Rejected(status) => !(400..500).contains(&status),
            Self::Unreachable => true,
        }
    }
}
