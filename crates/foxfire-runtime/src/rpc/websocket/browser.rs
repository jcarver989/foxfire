use super::WebSocketError;
use crate::{FrameTransport, MAX_FRAME_BYTES, TransportError};
use futures::future::{poll_fn, ready};
use futures::{SinkExt, StreamExt};
use gloo_net::websocket::{Message, State, futures::WebSocket};

/// Connect using a URL and the subprotocols to offer. Browsers cannot send handshake headers.
pub async fn connect_websocket(url: &str, protocols: &[String]) -> Result<FrameTransport, WebSocketError> {
    let opening =
        if protocols.is_empty() { WebSocket::open(url) } else { WebSocket::open_with_protocols(url, protocols) };
    let mut socket = opening.map_err(|_| WebSocketError::InvalidUrl)?;
    if poll_fn(|cx| socket.poll_ready_unpin(cx)).await.is_err()
        || !matches!(socket.state(), State::Open)
        || (!protocols.is_empty() && !protocols.contains(&socket.protocol()))
    {
        return Err(WebSocketError::Unreachable);
    }
    let (tx, rx) = socket.split();
    let incoming = rx.map(|message| match message {
        Ok(Message::Text(text)) if text.len() <= MAX_FRAME_BYTES => Ok(text),
        _ => Err(TransportError),
    });
    let outgoing = tx.sink_map_err(|_| TransportError).with(|text| ready(Ok(Message::Text(text))));
    Ok(FrameTransport::new(incoming, outgoing))
}
