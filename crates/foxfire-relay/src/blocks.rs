use crate::{Serve, events};
use foxfire_blocks::agent::{Agent, AgentHost, AgentState};
use foxfire_blocks::diff::{Diff, diff_api::RepositoryAction};
use foxfire_blocks::session::stdio_transport;
use foxfire_blocks::workspace;
use foxfire_runtime::{
    Access, Block, BlockId, BlockKey, FrameTransport, Grants, Method, RpcServer, Runtime, RuntimeError, Watch,
};
use std::env::current_dir;
use std::future::pending;
use std::io;
use std::path::{PathBuf, absolute};
use std::time::Duration;
use thiserror::Error;
use tokio::io::{stdin, stdout};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio::time::timeout;
use tokio_tungstenite::accept_hdr_async_with_config;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::{StatusCode, header::ORIGIN};

const MAX_CONNECTIONS: usize = 128;
const LAST_EVENTS_DEADLINE: Duration = Duration::from_secs(1);

/// Startup and listener failures. Connection errors never include handshake data.
#[derive(Debug, Error)]
pub enum BlocksError {
    #[error("blocks listener or workspace: {0}")]
    Io(#[from] io::Error),
    #[error("runtime readiness check timed out")]
    Timeout,
    #[error("runtime handshake failed")]
    Handshake,
    #[error("missing runtime-owned block: {0}")]
    Missing(&'static str),
    #[error("the agent exited")]
    AgentExited,
    #[error("workspace runtime: {0}")]
    Runtime(#[from] RuntimeError),
}

async fn workspace_runtime(cwd: Option<PathBuf>, agent: Vec<String>) -> Result<(Runtime, BlockId), BlocksError> {
    let root = cwd.map_or_else(current_dir, absolute)?;
    let mut builder = workspace::builder(&root).await?;
    if !agent.is_empty() {
        builder = AgentHost::register(builder, root, agent);
    }
    let runtime = builder.build()?;
    let workspace = *workspace::ensure(&runtime.client()).await?.id();
    Ok((runtime, workspace))
}

/// Serve one workspace client over pipes until EOF.
pub async fn stdio(cwd: Option<PathBuf>) -> Result<(), BlocksError> {
    let (runtime, workspace) = workspace_runtime(cwd, Vec::new()).await?;
    let (_authority, grants) = watch::channel(workspace_grants(workspace));
    RpcServer::new(&runtime, Duration::ZERO)
        .serve(stdio_transport(stdin(), stdout()), "workspace".into(), grants)
        .await;
    runtime.shutdown().await?;
    Ok(())
}

impl Serve {
    /// Serve an existing listener, or bind the configured address once all blocks are ready.
    pub async fn serve(self, listener: Option<TcpListener>) -> Result<(), BlocksError> {
        let has_agent = !self.agent.is_empty();
        let (runtime, workspace_id) = workspace_runtime(self.cwd, self.agent).await?;
        let (lifecycle, activity) = if has_agent {
            let agent = AgentHost::ensure(&runtime).await?;
            (Some(agent.watch().await?), if self.events { Some(agent.watch().await?) } else { None })
        } else {
            (None, None)
        };
        let listener = match listener {
            Some(listener) => listener,
            None => TcpListener::bind(self.listen).await?,
        };
        let address = listener.local_addr()?;
        let finished = activity.map(|watch| events::report(watch, self.events_message_meta)).transpose()?;
        let server = RpcServer::new(&runtime, Duration::from_secs(30));
        let (_authority, grants) = watch::channel(workspace_grants(workspace_id));
        let mut connections = JoinSet::new();
        let exited = agent_exit(lifecycle);
        tokio::pin!(exited);
        tracing::info!("serving workspace blocks at ws://{address}/blocks/v1");
        loop {
            let (stream, _) = tokio::select! {
                accepted = listener.accept(), if connections.len() < MAX_CONNECTIONS => accepted?,
                _ = connections.join_next(), if !connections.is_empty() => continue,
                () = &mut exited => {
                    if let Some(done) = finished {
                        let _ = timeout(LAST_EVENTS_DEADLINE, done).await;
                    }
                    return Err(BlocksError::AgentExited);
                }
            };
            let origins = self.allow_origin.clone();
            let server = server.clone();
            let grants = grants.clone();
            connections.spawn(async move {
                let handshake = accept_hdr_async_with_config(
                    stream,
                    move |request: &Request, response: Response| {
                        check_upgrade(request, &origins).map_err(|status| {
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

fn workspace_grants(workspace_id: BlockId) -> Grants {
    Grants::new(move |access| match access {
        Access::Create { kind, key, .. } => kind != Agent::NAME && key.map(BlockKey::as_str) != Some("agent/default"),
        Access::Call(info, RepositoryAction::NAME) if info.kind == Diff::NAME => false,
        Access::Close(info) => info.kind != Agent::NAME && info.id != workspace_id,
        _ => true,
    })
}

async fn agent_exit(state: Option<Watch<AgentState>>) {
    let Some(mut state) = state else { return pending().await };
    while state.changed().await.is_ok() {}
}

fn check_upgrade(request: &Request, allowed_origins: &[String]) -> Result<(), StatusCode> {
    if request.uri() != "/blocks/v1" {
        return Err(StatusCode::NOT_FOUND);
    }
    let mut origins = request.headers().get_all(ORIGIN).iter();
    if let Some(origin) = origins.next() {
        let origin = origin.to_str().map_err(|_| StatusCode::BAD_REQUEST)?;
        if origins.next().is_some() || !allowed_origins.iter().any(|allowed| allowed == origin) {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    Ok(())
}
