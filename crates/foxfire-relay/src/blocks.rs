use crate::events;
use foxfire_blocks::agent::{Agent, AgentHost, AgentState, TranscriptDetail};
use foxfire_blocks::diff::{Diff, diff_api::RepositoryAction};
use foxfire_blocks::workspace;
use foxfire_runtime::{
    Access, Block, BlockId, BlockKey, FrameTransport, Grants, Method, RpcServer, Runtime, RuntimeError, Watch,
};
use std::future::pending;
use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;
use thiserror::Error;
use tokio::net::TcpListener;
use tokio::sync::{oneshot, watch};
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

/// All connections admitted by the deployment share one workspace principal.
pub struct BlocksRelay {
    origins: Vec<String>,
    agent: Option<Vec<String>>,
    transcripts: TranscriptDetail,
    events: Option<Box<dyn Write + Send>>,
}

struct Host {
    runtime: Runtime,
    workspace: BlockId,
    agent: Option<(Watch<AgentState>, Option<oneshot::Receiver<()>>)>,
}

impl BlocksRelay {
    /// Deny browser connections except from these exact origins.
    pub fn new(origins: Vec<String>) -> Self {
        Self { origins, agent: None, transcripts: TranscriptDetail::default(), events: None }
    }

    /// Host the given agent command at `agent/default` alongside the workspace blocks.
    pub fn with_agent(mut self, command: Vec<String>) -> Self {
        self.agent = Some(command);
        self
    }

    /// Choose what clients see of the agent's conversation.
    pub fn transcripts(mut self, detail: TranscriptDetail) -> Self {
        self.transcripts = detail;
        self
    }

    /// Report shared agent activity to a JSON Lines sink.
    pub fn events(mut self, sink: impl Write + Send + 'static) -> Self {
        self.events = Some(Box::new(sink));
        self
    }

    /// Bind the blocks endpoint once the workspace and agent are ready, so that a client which
    /// connects can use both. Returns when the agent exits. The deployment must restrict network access.
    pub async fn run(mut self, address: SocketAddr, root: &Path) -> Result<(), BlocksError> {
        let host = self.start(root).await?;
        self.accept(TcpListener::bind(address).await?, host).await
    }

    /// Serve an already-bound listener under the same policy as [`Self::run`].
    pub async fn serve(mut self, listener: TcpListener, root: &Path) -> Result<(), BlocksError> {
        let host = self.start(root).await?;
        self.accept(listener, host).await
    }

    async fn start(&mut self, root: &Path) -> Result<Host, BlocksError> {
        let builder = workspace::builder(root).await?;
        let Some(command) = self.agent.take() else {
            let runtime = builder.build()?;
            let workspace = *workspace::ensure(&runtime.client()).await?.id();
            return Ok(Host { runtime, workspace, agent: None });
        };
        let agent = AgentHost::new(root.to_owned(), command).transcripts(self.transcripts);
        let runtime = agent.register(builder).build()?;
        let workspace = *workspace::ensure(&runtime.client()).await?.id();
        let agent = AgentHost::ensure(&runtime).await?;
        let events = match self.events.take() {
            Some(sink) => Some(events::report(agent.watch().await?, sink)?),
            None => None,
        };
        Ok(Host { runtime, workspace, agent: Some((agent.watch().await?, events)) })
    }

    async fn accept(self, listener: TcpListener, host: Host) -> Result<(), BlocksError> {
        let address = listener.local_addr()?;
        let Host { runtime, workspace: workspace_id, agent } = host;
        let server = RpcServer::new(&runtime, Duration::from_secs(30));
        let (_authority, grants) = watch::channel(Grants::new(move |access| match access {
            Access::Create { kind, key, .. } => {
                kind != Agent::NAME && key.map(BlockKey::as_str) != Some("agent/default")
            }
            Access::Call(info, RepositoryAction::NAME) if info.kind == Diff::NAME => false,
            Access::Close(info) => info.kind != Agent::NAME && info.id != workspace_id,
            _ => true,
        }));
        let mut connections = JoinSet::new();
        let exited = agent_exit(agent);
        tokio::pin!(exited);
        tracing::info!("serving workspace blocks at ws://{address}/blocks/v1");
        loop {
            let (stream, _) = tokio::select! {
                accepted = listener.accept(), if connections.len() < MAX_CONNECTIONS => accepted?,
                _ = connections.join_next(), if !connections.is_empty() => continue,
                () = &mut exited => return Err(BlocksError::AgentExited),
            };
            let origins = self.origins.clone();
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

/// Wait for the agent to go away and, briefly, for its last events to be written.
async fn agent_exit(agent: Option<(Watch<AgentState>, Option<oneshot::Receiver<()>>)>) {
    let Some((mut state, events)) = agent else { return pending().await };
    while state.changed().await.is_ok() {}
    if let Some(written) = events {
        let _ = timeout(LAST_EVENTS_DEADLINE, written).await;
    }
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
