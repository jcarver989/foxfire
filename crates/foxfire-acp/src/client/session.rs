use super::error::{AcpClientError, LoadError};
use super::event::AcpEvent;
use crate::aether::{ContextClearedParams, McpNotification};
use crate::artifact::{ArtifactContent, ArtifactFetchParams, ArtifactFetchResponse, ArtifactId, ArtifactPayload};
use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::util::MatchDispatchFrom;
use agent_client_protocol::v2::schema::{
    AuthStatusUpdateNotification, ClientCapabilities, ClientSessionCapabilities, CommandsCapabilities,
    CommandsSkillCapabilities, CreateElicitationRequest, ElicitationCapabilities, ElicitationFormCapabilities,
    ElicitationUrlCapabilities, Implementation, InitializeRequest, InitializeResponse, PromptSuggestionsCapabilities,
    ReplayComplete, RequestPermissionRequest, SessionId, SessionUpdate, UpdateSessionNotification,
};
use agent_client_protocol::{self as acp, Client, ConnectTo, ConnectionTo, Dispatch, HandleDispatchFrom, Handled, v2};
use futures::future::select;
use std::fmt::Debug;
use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use tracing::info;

#[derive(Clone)]
pub struct AcpClientHandle {
    cx: v2::ConnectionTo<acp::Agent>,
    connection: Arc<ClientConnection>,
}

pub struct AcpClient {
    pub initialize_response: InitializeResponse,
    pub event_rx: mpsc::UnboundedReceiver<AcpEvent>,
    pub handle: AcpClientHandle,
}

/// Connect to an ACP agent and complete initialization without creating a session.
pub async fn connect_acp_client(
    agent: impl ConnectTo<Client> + 'static,
    init_request: InitializeRequest,
) -> Result<AcpClient, AcpClientError> {
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let (init_tx, init_rx) = oneshot::channel();
    let closed = CancellationToken::new();
    let stop = CancellationToken::new();
    let events = ConnectionEvents { event_tx, closed: closed.clone() };
    tokio::spawn(run_client_connection(agent, init_request, init_tx, events, stop.clone()));
    let connection = Arc::new(ClientConnection { stop, closed });
    let (initialize_response, cx) = await_response(init_rx).await?;
    Ok(AcpClient { initialize_response, event_rx, handle: AcpClientHandle { cx, connection } })
}

pub fn initialize_request(info: Implementation) -> InitializeRequest {
    let elicitation =
        ElicitationCapabilities::new().form(ElicitationFormCapabilities::new()).url(ElicitationUrlCapabilities::new());
    let session = ClientSessionCapabilities::new()
        .prompt_suggestions(PromptSuggestionsCapabilities::new())
        .commands(CommandsCapabilities::new().skill(CommandsSkillCapabilities::new()));
    InitializeRequest::new(ProtocolVersion::V2, info)
        .capabilities(ClientCapabilities::new().elicitation(elicitation).session(session))
}

pub fn replay_complete(session_id: impl Into<SessionId>) -> UpdateSessionNotification {
    UpdateSessionNotification::new(session_id, SessionUpdate::ReplayComplete(ReplayComplete::new()))
}

impl AcpClientHandle {
    /// Stop this connection and wait for it to close without sending session/cancel or session/close.
    pub async fn disconnect(&self) {
        self.connection.stop.cancel();
        self.connection.closed.cancelled().await;
    }

    /// Send immediately; polling the returned future only waits for the response.
    pub fn request<T: acp::JsonRpcRequest>(
        &self,
        request: T,
    ) -> impl Future<Output = Result<T::Response, AcpClientError>> + Send + use<T> {
        let sent = self.cx.send_request(request);
        async move { sent.block_task().await.map_err(AcpClientError::Protocol) }
    }

    /// Fetch one version of an artifact and verify it against its content digest.
    pub async fn fetch_artifact(&self, session_id: SessionId, id: ArtifactId) -> Result<ArtifactContent, LoadError> {
        let ArtifactFetchResponse { content } = self.request(ArtifactFetchParams { session_id, id }).await?;
        if content.id() != id {
            return Err(LoadError::Mismatch(id));
        }
        Ok(content)
    }

    pub fn notify(&self, request: impl acp::JsonRpcNotification) -> Result<(), AcpClientError> {
        self.cx.send_notification(request).map_err(AcpClientError::Protocol)
    }
}

struct ClientConnection {
    stop: CancellationToken,
    closed: CancellationToken,
}

impl Drop for ClientConnection {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

struct ConnectionEvents {
    event_tx: mpsc::UnboundedSender<AcpEvent>,
    closed: CancellationToken,
}

impl Drop for ConnectionEvents {
    fn drop(&mut self) {
        let _ = self.event_tx.send(AcpEvent::ConnectionClosed);
        self.closed.cancel();
    }
}

async fn run_client_connection(
    agent: impl ConnectTo<Client> + 'static,
    init_request: InitializeRequest,
    init_tx: oneshot::Sender<Result<(InitializeResponse, v2::ConnectionTo<acp::Agent>), AcpClientError>>,
    events: ConnectionEvents,
    stop: CancellationToken,
) {
    let connection_result = Client
        .v2()
        .name(&init_request.info.name)
        .with_handler(ClientHandlers(events.event_tx.clone()))
        .connect_with(agent, async move |cx: v2::ConnectionTo<acp::Agent>| {
            let run = async {
                let result = cx.send_request(init_request).block_task().await.map_err(AcpClientError::Protocol);
                let _ = init_tx.send(result.map(|response| {
                    info!("ACP initialized: protocol={:?}, agent_info={:?}", response.protocol_version, response.info);
                    (response, cx.clone())
                }));
                cx.incoming_closed().await;
            };
            select(pin!(run), pin!(stop.cancelled())).await;
            Ok(())
        })
        .await;
    if let Err(error) = connection_result {
        tracing::warn!("ACP connection exited with error: {error:?}");
    }
}

struct ClientHandlers(mpsc::UnboundedSender<AcpEvent>);

impl HandleDispatchFrom<acp::Agent> for ClientHandlers {
    async fn handle_dispatch_from(
        &mut self,
        message: Dispatch,
        cx: ConnectionTo<acp::Agent>,
    ) -> Result<Handled<Dispatch>, acp::Error> {
        let emit = |event| {
            let _ = self.0.send(event);
            Ok::<_, acp::Error>(())
        };
        MatchDispatchFrom::new(message, &cx)
            .if_request(async |params: RequestPermissionRequest, responder| {
                emit(AcpEvent::PermissionRequest { params: Box::new(params), responder })
            })
            .await
            .if_request(async |params: CreateElicitationRequest, responder| {
                emit(AcpEvent::ElicitationRequest { params: Box::new(params), responder })
            })
            .await
            .if_notification(async |params: UpdateSessionNotification| emit(params.into()))
            .await
            .if_notification(async |params: ContextClearedParams| emit(AcpEvent::ContextCleared(params)))
            .await
            .if_notification(async |params: ArtifactPayload| emit(AcpEvent::Artifact(params)))
            .await
            .if_notification(async |params: McpNotification| emit(AcpEvent::McpNotification(params)))
            .await
            .if_notification(async |params: AuthStatusUpdateNotification| emit(AcpEvent::AuthStatusUpdated(params)))
            .await
            .done()
    }

    fn describe_chain(&self) -> impl Debug {
        "ClientHandlers"
    }
}

async fn await_response<T>(receiver: oneshot::Receiver<Result<T, AcpClientError>>) -> Result<T, AcpClientError> {
    receiver.await.map_err(|_| AcpClientError::AgentCrashed("ACP task ended before responding".to_string()))?
}
