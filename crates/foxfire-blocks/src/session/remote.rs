use super::{BlockSession, SessionLease};
#[cfg(not(target_arch = "wasm32"))]
use foxfire_acp::websocket::ConnectError;
use foxfire_acp::websocket::Endpoint;
use foxfire_core::session_core::SessionViewConfig;
use foxfire_runtime::{
    ClientId, FrameTransport, Remote, RpcError, RuntimeError, RuntimeId, WebSocketError, connect_websocket,
};
#[cfg(target_arch = "wasm32")]
use gloo_timers::future::sleep;
use std::time::Duration;
use thiserror::Error;
use tokio::sync::watch;
#[cfg(not(target_arch = "wasm32"))]
use tokio::time::sleep;

const HANDSHAKE_DEADLINE: Duration = Duration::from_secs(10);

/// One view's rotating credential for a remote runtime, shared by its successive connections.
/// Never persist it alongside a public thread ID.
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

/// Why a remote session could not be opened. Never includes the endpoint's credentials.
#[derive(Debug, Error)]
pub enum OpenError {
    #[error("invalid runtime WebSocket header `{0}`")]
    InvalidHeader(String),
    #[error(transparent)]
    WebSocket(#[from] WebSocketError),
    #[error("Foxfire runtime.info handshake timed out")]
    Timeout,
    #[error("Foxfire runtime.info handshake failed: {}", .0.runtime())]
    Handshake(RpcError),
    #[error("Runtime resumed a different session")]
    DifferentSession,
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
}

impl OpenError {
    /// Whether a later attempt may succeed.
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::WebSocket(error) => error.is_retryable(),
            Self::Timeout => true,
            Self::Handshake(error) => matches!(error.runtime(), RuntimeError::TransportLost),
            Self::Runtime(error) => matches!(error, RuntimeError::TransportLost | RuntimeError::Busy),
            Self::InvalidHeader(_) | Self::DifferentSession => false,
        }
    }
}

impl RuntimeLease {
    /// Keep the view of a connection that ended, for the next one that resumes its session.
    pub fn remember(&self, view: SessionLease) {
        self.0.send_modify(|current| {
            if let Some(claim) = current
                && view.owner == Some(claim.session)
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

impl BlockSession {
    /// Reattach to the host's conversation, without retrying any previous commands.
    pub async fn connect(endpoint: Endpoint, lease: &RuntimeLease) -> Result<(SessionViewConfig, Self), OpenError> {
        let mut claim = lease.0.borrow().clone().filter(|claim| claim.url == endpoint.url);
        let view = claim.as_mut().and_then(|previous| previous.view.take());
        let remote = loop {
            let handshake = async {
                let link = transport(&endpoint).await?;
                let token = claim.as_ref().map(|claim| claim.token.clone());
                Remote::connect(link, token).await.map_err(OpenError::Handshake)
            };
            let connected = tokio::select! {
                connected = handshake => connected,
                () = sleep(HANDSHAKE_DEADLINE) => return Err(OpenError::Timeout),
            };
            match connected {
                Err(OpenError::Handshake(error))
                    if claim.is_some() && matches!(error.runtime(), RuntimeError::SessionExpired) =>
                {
                    claim = None;
                    lease.0.send_replace(None);
                }
                connected => break connected?,
            }
        };
        let info = remote.info();
        if claim.is_some_and(|claim| claim.runtime != info.runtime_id || claim.session != info.session_id) {
            return Err(OpenError::DifferentSession);
        }
        lease.0.send_replace(info.resume_token.clone().map(|token| Claim {
            url: endpoint.url,
            runtime: info.runtime_id,
            session: info.session_id,
            token,
            view: view.clone(),
        }));
        Ok(Self::open(remote.client(), view).await?)
    }
}

#[cfg(not(target_arch = "wasm32"))]
async fn transport(endpoint: &Endpoint) -> Result<FrameTransport, OpenError> {
    let request = endpoint.request().map_err(|error| match error {
        ConnectError::InvalidHeader { name } => OpenError::InvalidHeader(name),
        _ => WebSocketError::InvalidUrl.into(),
    })?;
    Ok(connect_websocket(request).await?)
}

#[cfg(target_arch = "wasm32")]
async fn transport(endpoint: &Endpoint) -> Result<FrameTransport, OpenError> {
    Ok(connect_websocket(&endpoint.url, &endpoint.subprotocols).await?)
}
