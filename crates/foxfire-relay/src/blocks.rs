use foxfire_blocks::agent::{Agent, AgentHost};
use foxfire_blocks::workspace;
use foxfire_runtime::{Access, Block, FrameTransport, Grants, RpcServer, RuntimeError};
use std::io;
use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;
use thiserror::Error;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio::time::timeout;
use tokio_tungstenite::accept_hdr_async_with_config;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::{StatusCode, header::ORIGIN};

const MAX_CONNECTIONS: usize = 128;

/// Startup and listener failures. Connection errors never include handshake data.
#[derive(Debug, Error)]
pub enum BlocksError {
    #[error("blocks listener or workspace: {0}")]
    Io(#[from] io::Error),
    #[error("workspace runtime: {0}")]
    Runtime(#[from] RuntimeError),
}

/// All connections admitted by the deployment share one workspace principal.
pub struct BlocksRelay {
    origin: Option<String>,
    agent: Option<Vec<String>>,
}

impl BlocksRelay {
    /// Deny browser connections unless an exact origin is configured.
    pub fn new(origin: Option<String>) -> Self {
        Self { origin, agent: None }
    }

    /// Host the given agent command at `agent/default` alongside the workspace blocks.
    pub fn with_agent(mut self, command: Vec<String>) -> Self {
        self.agent = Some(command);
        self
    }

    /// Bind the blocks endpoint. The deployment must restrict network access.
    pub async fn run(self, address: SocketAddr, root: &Path) -> Result<(), BlocksError> {
        self.serve(TcpListener::bind(address).await?, root).await
    }

    /// Serve an already-bound listener under the same policy as [`Self::run`].
    pub async fn serve(self, listener: TcpListener, root: &Path) -> Result<(), BlocksError> {
        let address = listener.local_addr()?;
        let builder = workspace::builder(root).await?;
        let runtime = if let Some(command) = self.agent {
            let host = AgentHost::new(root.to_owned(), command);
            let runtime = host.register(builder).build()?;
            AgentHost::ensure(&runtime).await?;
            runtime
        } else {
            builder.build()?
        };
        let server = RpcServer::new(&runtime, Duration::from_secs(30));
        let (_authority, grants) = watch::channel(Grants::new(|access| match access {
            Access::Create { kind, .. } => kind != Agent::NAME,
            Access::Close(info) => info.kind != Agent::NAME,
            _ => true,
        }));
        let mut connections = JoinSet::new();
        tracing::info!("serving workspace blocks at ws://{address}/blocks/v1");
        loop {
            let (stream, _) = tokio::select! {
                accepted = listener.accept(), if connections.len() < MAX_CONNECTIONS => accepted?,
                _ = connections.join_next(), if !connections.is_empty() => continue,
            };
            let origin = self.origin.clone();
            let server = server.clone();
            let grants = grants.clone();
            connections.spawn(async move {
                let handshake = accept_hdr_async_with_config(
                    stream,
                    move |request: &Request, response: Response| {
                        check_upgrade(request, origin.as_deref()).map_err(|status| {
                            let mut rejection = ErrorResponse::new(None);
                            *rejection.status_mut() = status;
                            rejection
                        })?;
                        Ok(response)
                    },
                    Some(FrameTransport::websocket_config()),
                );
                if let Ok(Ok(socket)) = timeout(Duration::from_secs(10), handshake).await {
                    server.serve(FrameTransport::from_websocket(socket), "workspace".into(), grants).await;
                }
            });
        }
    }
}

fn check_upgrade(request: &Request, allowed_origin: Option<&str>) -> Result<(), StatusCode> {
    if request.uri() != "/blocks/v1" {
        return Err(StatusCode::NOT_FOUND);
    }
    let mut origins = request.headers().get_all(ORIGIN).iter();
    if let Some(origin) = origins.next() {
        let origin = origin.to_str().map_err(|_| StatusCode::BAD_REQUEST)?;
        if origins.next().is_some() || Some(origin) != allowed_origin {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    Ok(())
}
