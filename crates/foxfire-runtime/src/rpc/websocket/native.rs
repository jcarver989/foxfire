use super::WebSocketError;
use crate::{FrameTransport, MAX_FRAME_BYTES, TransportError};
use futures::{SinkExt, StreamExt, future::ready};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{Error, Message};
use tokio_tungstenite::{WebSocketStream, connect_async_with_config};

/// Connect using a URL or a handshake request with deployment-specific headers
/// and subprotocols. The runtime does not interpret proxy credentials.
pub async fn connect_websocket(request: impl IntoClientRequest) -> Result<FrameTransport, WebSocketError> {
    let request = request.into_client_request().map_err(|_| WebSocketError::InvalidUrl)?;
    let connecting = connect_async_with_config(request, Some(FrameTransport::websocket_config()), true);
    let (socket, _) = connecting.await.map_err(|error| match error {
        Error::Http(response) => WebSocketError::Rejected(response.status().as_u16()),
        Error::Url(_) => WebSocketError::InvalidUrl,
        _ => WebSocketError::Unreachable,
    })?;
    Ok(FrameTransport::from_websocket(socket))
}

impl FrameTransport {
    /// Bound both individual fragments and reassembled messages before allocation.
    pub fn websocket_config() -> WebSocketConfig {
        WebSocketConfig::default().max_frame_size(Some(MAX_FRAME_BYTES)).max_message_size(Some(MAX_FRAME_BYTES))
    }

    /// Adapt an upgraded socket configured with [`Self::websocket_config`].
    pub fn from_websocket<T: AsyncRead + AsyncWrite + Unpin + Send + 'static>(socket: WebSocketStream<T>) -> Self {
        let (tx, rx) = socket.split();
        let incoming = rx.filter_map(|message| {
            ready(match message {
                Ok(Message::Text(text)) if text.len() <= MAX_FRAME_BYTES => Some(Ok(text.to_string())),
                Ok(Message::Ping(_) | Message::Pong(_) | Message::Close(_)) => None,
                _ => Some(Err(TransportError)),
            })
        });
        let outgoing = tx.sink_map_err(|_| TransportError).with(|text: String| {
            ready(if text.len() <= MAX_FRAME_BYTES { Ok(Message::text(text)) } else { Err(TransportError) })
        });
        Self::new(incoming, outgoing)
    }
}
