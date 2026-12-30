use super::{OpenedSession, Source};
use crate::backend::ConnectFailure;
use foxfire_acp::websocket::Endpoint;
use foxfire_blocks::session::{BlockSession, SessionLease};
use foxfire_runtime::{ClientId, FrameTransport, Remote, RuntimeError, RuntimeId};
use std::future::ready;
use std::time::Duration;
use tokio::sync::watch;

/// One thread's rotating credential. Never persist it alongside the public thread ID.
#[derive(Clone)]
pub struct RuntimeLease(watch::Sender<Option<Claim>>);

#[derive(Clone)]
struct Claim {
    url: String,
    runtime: RuntimeId,
    session: ClientId,
    token: String,
    view: Option<SessionLease>,
}

impl RuntimeLease {
    pub(super) fn remember(&self, session: ClientId, view: SessionLease) {
        self.0.send_modify(|current| {
            if let Some(claim) = current
                && claim.session == session
            {
                claim.view = Some(view);
            }
        });
    }
}

impl Default for RuntimeLease {
    fn default() -> Self {
        Self(watch::Sender::new(None))
    }
}

/// Reattach to the host's conversation, without retrying any previous commands.
pub async fn open_runtime(endpoint: Endpoint, lease: RuntimeLease) -> Result<OpenedSession, ConnectFailure> {
    let mut claim = lease.0.borrow().clone().filter(|c| c.url == endpoint.url);
    let view = claim.as_mut().and_then(|previous| previous.view.take());
    let remote = loop {
        let handshake = async {
            let link = transport(&endpoint).await?;
            Ok::<_, ConnectFailure>(Remote::connect(link, claim.as_ref().map(|c| c.token.clone())).await)
        };
        let timeout = || ConnectFailure::Retryable("Foxfire runtime.info handshake timed out".into());
        let deadline = Duration::from_secs(10);
        #[cfg(not(target_arch = "wasm32"))]
        let result = tokio::time::timeout(deadline, handshake).await.map_err(|_| timeout())?;
        #[cfg(target_arch = "wasm32")]
        let result = tokio::select! {
            result = handshake => result,
            () = gloo_timers::future::sleep(deadline) => return Err(timeout()),
        };
        match result? {
            Ok(remote) => break remote,
            Err(error) if claim.is_some() && matches!(error.runtime(), RuntimeError::SessionExpired) => {
                claim = None;
                lease.0.send_replace(None);
            }
            Err(error) => {
                let reason = format!("Foxfire runtime.info handshake failed: {}", error.runtime());
                return Err(if error.code == -1 {
                    ConnectFailure::Retryable(reason)
                } else {
                    ConnectFailure::Other(reason)
                });
            }
        }
    };
    let info = remote.info();
    if claim.is_some_and(|c| c.runtime != info.runtime_id || c.session != info.session_id) {
        return Err(ConnectFailure::Other("Runtime resumed a different session".into()));
    }
    lease.0.send_replace(info.resume_token.clone().map(|token| Claim {
        url: endpoint.url,
        runtime: info.runtime_id,
        session: info.session_id,
        token,
        view: view.clone(),
    }));
    let opened = BlockSession::open(remote.client(), view).await.map_err(|error| match error {
        RuntimeError::TransportLost | RuntimeError::Busy => ConnectFailure::Retryable(error.to_string()),
        _ => ConnectFailure::Other(error.to_string()),
    })?;
    Ok(OpenedSession {
        session: Source::Blocks(Box::new(opened), Some((info.session_id, lease))),
        review: Box::pin(ready(None)),
    })
}

#[cfg(not(target_arch = "wasm32"))]
async fn transport(endpoint: &Endpoint) -> Result<FrameTransport, ConnectFailure> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue};
    use tokio_tungstenite::{connect_async_with_config, tungstenite::Error};

    let mut request = endpoint
        .url
        .as_str()
        .into_client_request()
        .map_err(|_| ConnectFailure::Other("Invalid runtime WebSocket URL".into()))?;
    for (name, value) in &endpoint.headers {
        let invalid = || ConnectFailure::Other("Invalid runtime WebSocket header".into());
        let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| invalid())?;
        let mut value = HeaderValue::from_str(value).map_err(|_| invalid())?;
        value.set_sensitive(true);
        request.headers_mut().append(name, value);
    }
    let (socket, _) = connect_async_with_config(request, Some(FrameTransport::websocket_config()), true)
        .await
        .map_err(|error| match error {
            Error::Http(response) if response.status().is_client_error() => ConnectFailure::Other(format!(
                "Runtime WebSocket rejected ({}); check the /blocks/v1 endpoint",
                response.status()
            )),
            _ => ConnectFailure::Retryable("Could not connect to the Foxfire runtime WebSocket".into()),
        })?;
    Ok(FrameTransport::from_websocket(socket))
}

#[cfg(target_arch = "wasm32")]
async fn transport(endpoint: &Endpoint) -> Result<FrameTransport, ConnectFailure> {
    use foxfire_runtime::{MAX_FRAME_BYTES, TransportError};
    use futures::{SinkExt, StreamExt, future::poll_fn};
    use gloo_net::websocket::{Message, State, futures::WebSocket};

    let protocols: Vec<_> = endpoint.subprotocols.iter().map(String::as_str).collect();
    let mut socket = if protocols.is_empty() {
        WebSocket::open(&endpoint.url)
    } else {
        WebSocket::open_with_protocols(&endpoint.url, &protocols)
    }
    .map_err(|_| ConnectFailure::Other("Invalid runtime WebSocket URL".into()))?;
    if poll_fn(|cx| socket.poll_ready_unpin(cx)).await.is_err()
        || !matches!(socket.state(), State::Open)
        || (!protocols.is_empty() && !protocols.contains(&socket.protocol().as_str()))
    {
        return Err(ConnectFailure::Retryable("Runtime WebSocket refused; check /blocks/v1 and --allow-origin".into()));
    }
    let (tx, rx) = socket.split();
    let incoming = rx.map(|message| match message {
        Ok(Message::Text(text)) if text.len() <= MAX_FRAME_BYTES => Ok(text),
        _ => Err(TransportError),
    });
    let outgoing = tx.sink_map_err(|_| TransportError).with(|text| ready(Ok(Message::Text(text))));
    Ok(FrameTransport::new(incoming, outgoing))
}
