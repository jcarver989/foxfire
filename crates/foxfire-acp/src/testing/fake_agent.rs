use super::{idle_notification, initialize_response, running_notification};
use crate::aether::{
    AetherCapabilities, AetherMeta, McpRequest, PromptSearchParams, PromptSearchResponse, RemoteServerInfo,
    SessionPreviewParams, SessionPreviewResponse, WorkspaceListParams, WorkspaceMoveParams, WorkspaceMoveTarget,
    WorkspaceStatusPayload, WorkspaceStatusResponse,
};
use crate::artifact_review::{ArtifactReviewDecision, ArtifactReviewElicitationMeta};
use crate::chat::{ChatChannelJoinParams, ChatChannelJoinResponse, FoxfireCapabilities, FoxfireMeta};
use crate::client::replay_complete;
use agent_client_protocol::util::MatchDispatchFrom;
use agent_client_protocol::v2::schema::{
    AgentAuthCapabilities, AgentCapabilities, AuthMethod, AuthMethodAgent, AuthStatusCapabilities, AuthStatusRequest,
    AuthStatusResponse, CancelSessionNotification, CloseSessionRequest, CloseSessionResponse, CompactionStatus,
    CompactionUpdate, CreateElicitationRequest, ElicitationFormMode, ElicitationSchema, ElicitationSessionScope,
    ElicitationUrlMode, Implementation, InitializeRequest, InitializeResponse, ListSessionsRequest,
    ListSessionsResponse, LoginAuthRequest, LoginAuthResponse, McpAcpCapabilities, McpCapabilities,
    McpHttpCapabilities, McpServer, MessageMcpRequest, MessageMcpResponse, NewSessionRequest, NewSessionResponse,
    PermissionOption, PromptRequest, PromptResponse, RequestPermissionRequest, ResumeSessionRequest,
    ResumeSessionResponse, SessionConfigKind, SessionConfigOption, SessionConfigOptionValue, SessionId, SessionInfo,
    SessionListCursor, SessionUpdate, SetSessionConfigOptionRequest, SetSessionConfigOptionResponse, StopReason,
    StringPropertySchema, UpdateSessionNotification,
};
use agent_client_protocol::{
    self as acp, Agent, Client, ConnectionTo, Dispatch, HandleDispatchFrom, Handled, JsonRpcRequest, NullRun,
    RequestCancellationHandle, Responder, v2,
};
use futures::future::select;
use serde::Serialize;
use serde_json::{Value, json};
use std::any::{Any, TypeId};
use std::collections::{HashMap, VecDeque};
use std::pin::pin;
use std::sync::{Arc, Mutex};
use tokio::sync::{Notify, mpsc, oneshot};

pub struct FakeAgent {
    initialize: InitializeResponse,
    new_session: Option<NewSessionResponse>,
    sessions: Option<Vec<SessionInfo>>,
    session_page_size: Option<usize>,
    previews: Vec<SessionPreviewResponse>,
    prompt_history: Vec<String>,
    login_methods: Vec<String>,
    signed_in: bool,
    auth_status: Option<AuthStatusResponse>,
    chat: Option<ChatChannelJoinResponse>,
    config_options: Vec<SessionConfigOption>,
    workspace_statuses: HashMap<String, WorkspaceStatusResponse>,
    session_cwds: HashMap<String, std::path::PathBuf>,
    holds: Holds,
    queue: QueuedTurns,
    replay: Vec<UpdateSessionNotification>,
    live: Vec<UpdateSessionNotification>,
    recorder: Recorder,
    requests: Option<FakeAgentRequests>,
    hang_up: Arc<Notify>,
}

pub struct FakeAgentRequests {
    connection: AgentConnection,
    pub initialize: mpsc::UnboundedReceiver<InitializeRequest>,
    pub new_session: mpsc::UnboundedReceiver<NewSessionRequest>,
    pub login: mpsc::UnboundedReceiver<LoginAuthRequest>,
    pub config: mpsc::UnboundedReceiver<SetSessionConfigOptionRequest>,
    pub prompt: mpsc::UnboundedReceiver<PromptRequest>,
    pub resume: mpsc::UnboundedReceiver<ResumeSessionRequest>,
    pub cancel: mpsc::UnboundedReceiver<CancelSessionNotification>,
    pub mcp: mpsc::UnboundedReceiver<McpRequest>,
    pub search: mpsc::UnboundedReceiver<PromptSearchParams>,
    pub close_session: mpsc::UnboundedReceiver<CloseSessionRequest>,
    pub extensions: mpsc::UnboundedReceiver<String>,
    pub turns: QueuedTurns,
    held: HashMap<TypeId, Box<dyn Any + Send + Sync>>,
    hang_up: Arc<Notify>,
}

enum AgentConnection {
    Waiting(mpsc::UnboundedReceiver<ConnectionTo<Client>>),
    Connected(ConnectionTo<Client>),
}

pub struct SessionTools {
    connection: ConnectionTo<Client>,
    servers: Vec<McpServer>,
}

pub enum Question {
    Form(ElicitationSchema),
    Url(String),
    ArtifactReview(ArtifactReviewElicitationMeta),
    Permission(Vec<PermissionOption>),
}

pub type HeldRequests<T> = mpsc::UnboundedReceiver<(T, Responder<<T as JsonRpcRequest>::Response>)>;

#[derive(Clone, Default)]
pub struct QueuedTurns(Arc<Mutex<TurnQueue>>);

impl Default for FakeAgent {
    fn default() -> Self {
        let queue = QueuedTurns::default();
        let hang_up = Arc::new(Notify::new());
        let (recorder, requests) = Recorder::new(queue.clone(), hang_up.clone());
        Self {
            initialize: initialize_response(),
            new_session: None,
            sessions: None,
            session_page_size: None,
            previews: Vec::new(),
            prompt_history: Vec::new(),
            login_methods: Vec::new(),
            signed_in: true,
            auth_status: None,
            chat: None,
            config_options: Vec::new(),
            workspace_statuses: HashMap::new(),
            session_cwds: HashMap::new(),
            holds: Holds::default(),
            queue,
            replay: Vec::new(),
            live: Vec::new(),
            recorder,
            requests: Some(requests),
            hang_up,
        }
    }
}

impl FakeAgent {
    pub fn new(session_id: &str) -> Self {
        Self::default().new_session_response(NewSessionResponse::new(session_id))
    }

    /// Advertises every Aether extension, as `aether acp` does.
    pub fn aether(self) -> Self {
        self.advertise(|capabilities| {
            *capabilities = AetherCapabilities {
                prompt_search: true,
                session_preview: true,
                workspace_move: true,
                git_diff: true,
                workspace_status: true,
            };
        })
    }

    pub fn remote_server(mut self, info: &RemoteServerInfo) -> Self {
        self.initialize.meta = Some(info.to_meta());
        self
    }

    pub fn session_preview(mut self, preview: SessionPreviewResponse) -> Self {
        self.previews.push(preview);
        self.advertise(|capabilities| capabilities.session_preview = true)
    }

    pub fn workspace_move(self) -> Self {
        self.advertise(|capabilities| capabilities.workspace_move = true)
    }

    pub fn prompt_history(mut self, prompts: &[&str]) -> Self {
        self.prompt_history = prompts.iter().map(|prompt| (*prompt).to_owned()).collect();
        self.advertise(|capabilities| capabilities.prompt_search = true)
    }

    pub fn git_diff(self) -> Self {
        self.advertise(|capabilities| capabilities.git_diff = true)
    }

    pub fn agent_info(mut self, info: Implementation) -> Self {
        self.initialize.info = info;
        self
    }
    pub fn capabilities(mut self, capabilities: AgentCapabilities) -> Self {
        self.initialize.capabilities = capabilities;
        self
    }
    /// Serves every client `channel`, as a relay does.
    pub fn chat(mut self, channel: ChatChannelJoinResponse) -> Self {
        let session = self.initialize.capabilities.session.take().unwrap_or_default();
        self.initialize.capabilities.session = Some(session.meta(Some(FoxfireCapabilities { chat: true }.to_meta())));
        self.chat = Some(channel);
        self
    }

    pub fn mcp_http(self) -> Self {
        self.mcp(|mcp| mcp.http(McpHttpCapabilities::new()))
    }

    pub fn mcp_acp(self) -> Self {
        self.mcp(|mcp| mcp.acp(McpAcpCapabilities::new()))
    }

    pub fn login_method(mut self, method: &str) -> Self {
        self.login_methods.push(method.into());
        self
    }

    /// Offers `method` to log in with, and refuses sessions until a client logs in with it, as an agent does before
    /// its user has an account on this machine.
    pub fn signed_out(mut self, method: &str, name: &str) -> Self {
        self.initialize.auth_methods.push(AuthMethod::Agent(AuthMethodAgent::new(method, name)));
        self.signed_in = false;
        self.login_method(method)
    }
    pub fn auth_status(mut self, status: AuthStatusResponse) -> Self {
        self.initialize.capabilities.auth = Some(AgentAuthCapabilities::new().status(AuthStatusCapabilities::new()));
        self.auth_status = Some(status);
        self
    }
    pub fn hold<T: JsonRpcRequest>(mut self) -> Self {
        let (sender, receiver) = mpsc::unbounded_channel::<(T, Responder<T::Response>)>();
        self.holds.0.insert(TypeId::of::<T>(), Box::new(sender));
        let requests = self.requests.as_mut().expect("an agent holds requests before it is captured");
        requests.held.insert(TypeId::of::<T>(), Box::new(receiver));
        self
    }

    pub fn workspace_status(mut self, session_id: &str, status: WorkspaceStatusResponse) -> Self {
        self.workspace_statuses.insert(session_id.to_owned(), status);
        self.advertise(|capabilities| capabilities.workspace_status = true)
    }

    pub fn new_session_response(mut self, response: NewSessionResponse) -> Self {
        if !response.config_options.is_empty() {
            self.config_options.clone_from(&response.config_options);
        }
        self.new_session = Some(response);
        self
    }
    pub fn sessions(mut self, sessions: Vec<SessionInfo>) -> Self {
        self.sessions = Some(sessions);
        self
    }

    pub fn session_page_size(mut self, size: usize) -> Self {
        self.session_page_size = Some(size);
        self
    }
    pub fn replay_message(mut self, session_id: &str, text: &str) -> Self {
        self.replay.push(message(session_id, REPLAYED_MESSAGE_ID, text));
        self
    }
    pub fn live_message(mut self, session_id: &str, text: &str) -> Self {
        self.live.push(message(session_id, REPLAYED_MESSAGE_ID, text));
        self
    }
    pub fn prompt_reply(self, text: &str) -> Self {
        self.script(Turn::Reply(text.into()))
    }

    pub fn prompt_updates(self, updates: Vec<SessionUpdate>) -> Self {
        self.script(Turn::Updates(updates))
    }

    pub fn prompt_asks(self, message: &str, question: Question) -> Self {
        self.script(Turn::Elicit { message: message.into(), question: Box::new(question) })
    }
    pub fn compaction(mut self, session_id: &str, compaction_id: &str, status: CompactionStatus) -> Self {
        self.replay.push(UpdateSessionNotification::new(
            session_id,
            SessionUpdate::CompactionUpdate(CompactionUpdate::new(compaction_id).status(status)),
        ));
        self
    }

    pub fn capture(mut self) -> (Self, FakeAgentRequests) {
        let requests = self.requests.take().expect("an agent is captured once");
        (self, requests)
    }

    pub fn agent(self) -> v2::Builder<Agent, impl HandleDispatchFrom<Client>, NullRun> {
        Agent.v2().name("fake-agent").with_handler(self)
    }

    pub fn serve(self) -> super::Channel {
        let (agent, client) = super::Channel::duplex();
        let hang_up = self.hang_up.clone();
        let serve = self.agent().connect_to(agent);
        tokio::task::spawn_local(async move {
            select(pin!(serve), pin!(hang_up.notified())).await;
        });
        client
    }

    pub async fn build(self) -> Result<crate::client::AcpClient, crate::client::AcpClientError> {
        crate::client::connect_acp_client(self.serve(), super::initialize_request()).await
    }
}

impl FakeAgentRequests {
    pub fn hang_up(&self) {
        self.hang_up.notify_one();
    }

    pub fn held<T: JsonRpcRequest>(&mut self) -> &mut HeldRequests<T> {
        self.held
            .get_mut(&TypeId::of::<T>())
            .and_then(|held| held.downcast_mut())
            .unwrap_or_else(|| panic!("the agent does not hold {}", std::any::type_name::<T>()))
    }

    pub async fn opened_tools(&mut self) -> Option<SessionTools> {
        let servers = self.new_session.recv().await?.mcp_servers;
        self.tools(servers).await
    }

    pub async fn resumed_tools(&mut self) -> Option<SessionTools> {
        let servers = self.resume.recv().await?.mcp_servers;
        self.tools(servers).await
    }

    pub async fn connection(&mut self) -> Option<ConnectionTo<Client>> {
        match &mut self.connection {
            AgentConnection::Connected(connection) => Some(connection.clone()),
            AgentConnection::Waiting(receiver) => {
                let connection = receiver.recv().await?;
                self.connection = AgentConnection::Connected(connection.clone());
                Some(connection)
            }
        }
    }

    pub fn try_connection(&mut self) -> Option<ConnectionTo<Client>> {
        match &mut self.connection {
            AgentConnection::Connected(connection) => Some(connection.clone()),
            AgentConnection::Waiting(receiver) => {
                let connection = receiver.try_recv().ok()?;
                self.connection = AgentConnection::Connected(connection.clone());
                Some(connection)
            }
        }
    }

    async fn tools(&mut self, servers: Vec<McpServer>) -> Option<SessionTools> {
        Some(SessionTools { connection: self.connection().await?, servers })
    }
}

impl SessionTools {
    pub fn servers(&self) -> &[McpServer] {
        &self.servers
    }

    pub async fn call(&self, tool: &str, arguments: Value) -> Result<Value, acp::Error> {
        let Some(McpServer::Acp(server)) = self.servers.first() else {
            return Err(acp::Error::invalid_request().data("the session was opened without an MCP server over ACP"));
        };
        let meta = json!({
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientCapabilities": {},
        });
        let params = json!({ "name": tool, "arguments": arguments, "_meta": meta });
        let request =
            MessageMcpRequest::new(server.server_id.clone(), "call", "tools/call").params(params.as_object().cloned());
        match self.connection.send_request(request).block_task().await? {
            MessageMcpResponse::Result { result, .. } if result["isError"] != true => {
                Ok(result["structuredContent"].clone())
            }
            MessageMcpResponse::Result { result, .. } => Err(acp::Error::invalid_params().data(result)),
            MessageMcpResponse::Error { error, .. } => Err(acp::Error::new(error.code, error.message)),
            _ => Err(acp::Error::internal_error()),
        }
    }
}

impl QueuedTurns {
    pub fn update(&self, update: SessionUpdate) {
        let queue = self.0.lock().unwrap();
        let running = queue.running.as_ref().expect("a turn runs");
        queue.send(UpdateSessionNotification::new(running.session_id.clone(), update));
    }

    pub fn reply(&self, text: &str) {
        let queue = self.0.lock().unwrap();
        let running = queue.running.as_ref().expect("a turn runs");
        queue.send(message(&running.session_id.0, &running.message_id, text));
    }

    pub fn end(&self, stop_reason: StopReason) {
        let started = {
            let mut queue = self.0.lock().unwrap();
            let Some(running) = queue.running.take() else {
                return;
            };
            queue.send(idle_notification(running.session_id, Some(stop_reason)));
            let waiting = std::mem::take(&mut queue.waiting);
            let started = !waiting.is_empty();
            for (request, responder) in waiting {
                queue.start(request, responder);
            }
            started
        };
        if started {
            self.play();
        }
    }

    pub fn insert_waiting(&self) {
        let mut queue = self.0.lock().unwrap();
        for (request, responder) in std::mem::take(&mut queue.waiting) {
            queue.take(request, responder);
        }
    }

    pub fn reject_waiting(&self, error: &acp::Error) {
        for (_, responder) in std::mem::take(&mut self.0.lock().unwrap().waiting) {
            let _ = responder.respond_with_error(error.clone());
        }
    }

    pub fn refuse(&self, error: acp::Error) {
        self.0.lock().unwrap().refusal = Some(error);
    }

    pub fn ask<T: JsonRpcRequest>(&self, request: T) -> oneshot::Receiver<Result<T::Response, acp::Error>> {
        let (answer, answered) = oneshot::channel();
        let (cx, sent) = {
            let mut queue = self.0.lock().unwrap();
            let cx = queue.cx.clone().expect("the client connected");
            let sent = cx.send_request(request);
            queue.asked = Some(sent.cancellation_handle());
            (cx, sent)
        };
        let _ = cx.spawn(async move {
            let _ = answer.send(sent.block_task().await);
            Ok(())
        });
        answered
    }

    pub fn withdraw(&self) {
        if let Some(asked) = self.0.lock().unwrap().asked.take() {
            let _ = asked.cancel();
        }
    }

    fn connect(&self, cx: ConnectionTo<Client>) {
        self.0.lock().unwrap().cx = Some(cx);
    }

    fn receive(&self, request: PromptRequest, responder: Responder<PromptResponse>) -> Result<(), acp::Error> {
        {
            let mut queue = self.0.lock().unwrap();
            if let Some(error) = queue.refusal.clone() {
                return responder.respond_with_error(error);
            }
            if queue.running.is_some() {
                queue.waiting.push_back((request, responder));
                return Ok(());
            }
            queue.start(request, responder);
        }
        self.play();
        Ok(())
    }

    fn play(&self) {
        let Some(script) = self.0.lock().unwrap().script.clone() else {
            return;
        };
        match &*script {
            Turn::Reply(text) => {
                self.reply(text);
                self.end(StopReason::EndTurn);
            }
            Turn::Updates(updates) => {
                for update in updates {
                    self.update(update.clone());
                }
                self.end(StopReason::EndTurn);
            }
            Turn::Elicit { message, question } => match question.as_ref() {
                Question::Permission(options) => {
                    let (session_id, cx) = self.running_session();
                    let request = RequestPermissionRequest::new(session_id, message.clone(), options.clone());
                    self.echo_answer(&cx, self.ask(request));
                }
                question => {
                    let (session_id, cx) = self.running_session();
                    let id = format!("elicitation-{}", self.0.lock().unwrap().taken);
                    let request = question.request(ElicitationSessionScope::new(session_id), id, message);
                    self.echo_answer(&cx, self.ask(request));
                }
            },
        }
    }
}

impl QueuedTurns {
    fn running_session(&self) -> (SessionId, ConnectionTo<Client>) {
        let queue = self.0.lock().unwrap();
        let running = queue.running.as_ref().expect("a turn runs");
        (running.session_id.clone(), queue.cx.clone().expect("the client connected"))
    }

    /// Replies with the client's answer, so a test reads it from the transcript.
    fn echo_answer<T: Serialize + Send + 'static>(
        &self,
        cx: &ConnectionTo<Client>,
        answered: oneshot::Receiver<Result<T, acp::Error>>,
    ) {
        let turns = self.clone();
        let _ = cx.spawn(async move {
            let Ok(answer) = answered.await else {
                return Ok(());
            };
            let echo = match answer {
                Ok(response) => serde_json::to_string(&response),
                Err(error) => serde_json::to_string(&error),
            }
            .map_err(acp::Error::into_internal_error)?;
            turns.reply(&echo);
            turns.end(StopReason::EndTurn);
            Ok(())
        });
    }
}

impl HandleDispatchFrom<Client> for FakeAgent {
    async fn handle_dispatch_from(
        &mut self,
        message: Dispatch,
        cx: ConnectionTo<Client>,
    ) -> Result<Handled<Dispatch>, acp::Error> {
        if !matches!(message, Dispatch::Response(..)) && message.method().starts_with('_') {
            let _ = self.recorder.extensions.send(message.method().to_owned());
        }
        MatchDispatchFrom::new(message, &cx)
            .if_request(async |request: InitializeRequest, responder| {
                self.queue.connect(cx.clone());
                let _ = self.recorder.connection.send(cx.clone());
                let _ = self.recorder.initialize.send(request);
                responder.respond(self.initialize.clone())
            })
            .await
            .if_request(async |request: NewSessionRequest, responder| self.new_session(request, responder))
            .await
            .if_request(async |request: SessionPreviewParams, responder| {
                let advertised = self.aether_capabilities().session_preview || self.remote_info().is_some();
                self.answer_extension(advertised, request, responder, |request| {
                    self.previews.iter().find(|preview| preview.session_id == request.session_id).cloned()
                })
            })
            .await
            .if_request(async |request: PromptSearchParams, responder| {
                let _ = self.recorder.search.send(request.clone());
                let advertised = self.aether_capabilities().prompt_search;
                self.answer_extension(advertised, request, responder, |request| Some(self.search_prompts(request)))
            })
            .await
            .if_request(async |request: WorkspaceListParams, responder| {
                let advertised = self.aether_capabilities().workspace_move;
                self.answer_extension(advertised, request, responder, |_| None)
            })
            .await
            .if_request(async |request: WorkspaceMoveParams, responder| {
                let advertised = self.aether_capabilities().workspace_move;
                if advertised && let WorkspaceMoveTarget::Existing { path } = &request.target {
                    self.session_cwds.insert(request.session_id.clone(), path.clone());
                }
                self.answer_extension(advertised, request, responder, |_| None)
            })
            .await
            .if_request(async |request: ListSessionsRequest, responder| {
                self.answer_scripted(request, responder, |request| self.list_sessions(request))
            })
            .await
            .if_request(async |request: CloseSessionRequest, responder| {
                let _ = self.recorder.close_session.send(request.clone());
                self.answer_scripted(request, responder, |_| Some(CloseSessionResponse::new()))
            })
            .await
            .if_request(async |request: WorkspaceStatusPayload, responder| {
                let advertised = self.aether_capabilities().workspace_status;
                self.answer_extension(advertised, request, responder, |request| {
                    self.workspace_status_of(&request.session_id)
                })
            })
            .await
            .if_request(async |request: ChatChannelJoinParams, responder| {
                self.answer_scripted(request, responder, |_| self.chat.clone())
            })
            .await
            .if_request(async |request: AuthStatusRequest, responder| {
                self.answer_scripted(request, responder, |_| self.auth_status.clone())
            })
            .await
            .if_request(async |request: LoginAuthRequest, responder| {
                let _ = self.recorder.login.send(request.clone());
                let Some((request, responder)) = self.holds.hand_over(request, responder) else {
                    return Ok(());
                };
                if self.login_methods.iter().any(|method| method.as_str() == request.method_id.0.as_ref()) {
                    self.signed_in = true;
                    responder.respond(LoginAuthResponse::new())
                } else {
                    responder.respond_with_error(acp::Error::invalid_params())
                }
            })
            .await
            .if_request(async |request: SetSessionConfigOptionRequest, responder| {
                self.set_config_option(request, responder)
            })
            .await
            .if_request(async |request: PromptRequest, responder| self.take_prompt(request, responder))
            .await
            .if_request(async |request: ResumeSessionRequest, responder| self.resume(request, responder, &cx))
            .await
            .if_notification(async |notification: CancelSessionNotification| {
                let _ = self.recorder.cancel.send(notification);
                Ok(())
            })
            .await
            .if_notification(async |notification: McpRequest| {
                let _ = self.recorder.mcp.send(notification);
                Ok(())
            })
            .await
            .done()
    }

    fn describe_chain(&self) -> impl std::fmt::Debug {
        "FakeAgent"
    }
}

impl FakeAgent {
    fn advertise(mut self, enable: impl FnOnce(&mut AetherCapabilities)) -> Self {
        let mut capabilities = AetherCapabilities::of(&self.initialize.capabilities);
        enable(&mut capabilities);
        let session = self.initialize.capabilities.session.take().unwrap_or_default();
        self.initialize.capabilities.session = Some(session.meta(Some(capabilities.to_meta())));
        self
    }

    fn mcp(mut self, enable: impl FnOnce(McpCapabilities) -> McpCapabilities) -> Self {
        let session = self.initialize.capabilities.session.take().unwrap_or_default();
        let mcp = enable(session.mcp.clone().unwrap_or_default());
        self.initialize.capabilities.session = Some(session.mcp(mcp));
        self
    }

    fn aether_capabilities(&self) -> AetherCapabilities {
        AetherCapabilities::of(&self.initialize.capabilities)
    }

    fn remote_info(&self) -> Option<RemoteServerInfo> {
        RemoteServerInfo::from_meta(self.initialize.meta.as_ref())
    }

    /// Answers an `_aether/*` request like `aether acp` when the extension is advertised, and like any other ACP
    /// agent, which does not know the method, when it is not.
    fn answer_extension<T: JsonRpcRequest>(
        &self,
        advertised: bool,
        request: T,
        responder: Responder<T::Response>,
        scripted: impl FnOnce(&T) -> Option<T::Response>,
    ) -> Answered<T> {
        if !advertised {
            responder.respond_with_error(acp::Error::method_not_found())?;
            return Ok(Handled::Yes);
        }
        self.answer_scripted(request, responder, scripted)
    }

    fn answer_scripted<T: JsonRpcRequest>(
        &self,
        request: T,
        responder: Responder<T::Response>,
        scripted: impl FnOnce(&T) -> Option<T::Response>,
    ) -> Answered<T> {
        let Some((request, responder)) = self.holds.hand_over(request, responder) else {
            return Ok(Handled::Yes);
        };
        match scripted(&request) {
            Some(response) => {
                responder.respond(response)?;
                Ok(Handled::Yes)
            }
            None => Ok(Handled::No { message: (request, responder), retry: false }),
        }
    }

    fn workspace_status_of(&self, session_id: &str) -> Option<WorkspaceStatusResponse> {
        match self.session_cwds.get(session_id) {
            Some(cwd) => Some(WorkspaceStatusResponse { display_dir: cwd.display().to_string(), git_ref: None }),
            None => self.workspace_statuses.get(session_id).cloned(),
        }
    }

    fn set_config_option(
        &mut self,
        request: SetSessionConfigOptionRequest,
        responder: Responder<SetSessionConfigOptionResponse>,
    ) -> Result<(), acp::Error> {
        let _ = self.recorder.config.send(request.clone());
        let Some((request, responder)) = self.holds.hand_over(request, responder) else {
            return Ok(());
        };
        let option = self.config_options.iter_mut().find(|option| option.config_id == request.config_id);
        if let Some(SessionConfigOption { kind: SessionConfigKind::Select(select), .. }) = option
            && let SessionConfigOptionValue::Id { value } = request.value
        {
            select.current_value = value;
        }
        responder.respond(SetSessionConfigOptionResponse::new(self.config_options.clone()))
    }

    fn script(self, turn: Turn) -> Self {
        self.queue.0.lock().unwrap().script = Some(Arc::new(turn));
        self
    }

    fn take_prompt(&self, request: PromptRequest, responder: Responder<PromptResponse>) -> Result<(), acp::Error> {
        let _ = self.recorder.prompt.send(request.clone());
        let Some((request, responder)) = self.holds.hand_over(request, responder) else {
            return Ok(());
        };
        self.queue.receive(request, responder)
    }

    fn search_prompts(&self, request: &PromptSearchParams) -> PromptSearchResponse {
        let results = self
            .prompt_history
            .iter()
            .rev()
            .filter_map(|prompt| {
                let match_start = prompt.find(&request.query)?;
                Some(super::prompt_search_hit(prompt, match_start, match_start + request.query.len()))
            })
            .collect();
        super::prompt_search_response(&request.query, results)
    }

    fn list_sessions(&self, request: &ListSessionsRequest) -> Option<ListSessionsResponse> {
        let matching: Vec<&SessionInfo> = self
            .sessions
            .as_ref()?
            .iter()
            .filter(|session| request.cwd.as_ref().is_none_or(|cwd| session.cwd == *cwd))
            .collect();
        let start = request.cursor.as_ref().map_or(0, |cursor| cursor.0.parse().unwrap_or(0)).min(matching.len());
        let end = self.session_page_size.map_or(matching.len(), |size| (start + size).min(matching.len()));
        let next_cursor = (end < matching.len()).then(|| SessionListCursor::new(end.to_string()));
        let page = matching[start..end].iter().copied().cloned().collect();
        Some(ListSessionsResponse::new(page).next_cursor(next_cursor))
    }

    fn new_session(
        &self,
        request: NewSessionRequest,
        responder: Responder<NewSessionResponse>,
    ) -> Answered<NewSessionRequest> {
        let _ = self.recorder.new_session.send(request.clone());
        if !self.signed_in {
            return responder.respond_with_error(acp::Error::auth_required()).map(|()| Handled::Yes);
        }
        self.answer_scripted(request, responder, |_| self.new_session.clone())
    }

    fn resume(
        &mut self,
        request: ResumeSessionRequest,
        responder: Responder<ResumeSessionResponse>,
        cx: &ConnectionTo<Client>,
    ) -> Result<(), acp::Error> {
        let _ = self.recorder.resume.send(request.clone());
        if !self.signed_in {
            return responder.respond_with_error(acp::Error::auth_required());
        }
        self.session_cwds.insert(request.session_id.to_string(), request.cwd.0.clone());
        let Some((request, responder)) = self.holds.hand_over(request, responder) else {
            return Ok(());
        };
        if request.replay_from.is_none() {
            return responder.respond(ResumeSessionResponse::new());
        }
        for notification in &self.replay {
            cx.send_notification(notification.clone())?;
        }
        cx.send_notification(idle_notification(request.session_id.clone(), None))?;
        cx.send_notification(replay_complete(request.session_id))?;
        responder.respond(ResumeSessionResponse::new())?;
        for notification in &self.live {
            cx.send_notification(notification.clone())?;
        }
        Ok(())
    }
}

type Answered<T> = Result<Handled<(T, Responder<<T as JsonRpcRequest>::Response>)>, acp::Error>;

enum Turn {
    Reply(String),
    Updates(Vec<SessionUpdate>),
    Elicit { message: String, question: Box<Question> },
}

impl Question {
    fn request(&self, scope: ElicitationSessionScope, id: String, message: &str) -> CreateElicitationRequest {
        match self {
            Self::Form(schema) => {
                CreateElicitationRequest::new(ElicitationFormMode::new(scope, schema.clone()), message)
            }
            Self::Url(url) => CreateElicitationRequest::new(ElicitationUrlMode::new(scope, id, url.clone()), message),
            Self::ArtifactReview(meta) => {
                CreateElicitationRequest::new(ElicitationFormMode::new(scope, review_schema()), message)
                    .meta(meta.to_meta())
            }
            Self::Permission(_) => unreachable!("a permission is asked with session/request_permission"),
        }
    }
}

fn review_schema() -> ElicitationSchema {
    let decisions = ArtifactReviewDecision::ALL.map(|decision| decision.to_string()).to_vec();
    ElicitationSchema::new().property("decision", StringPropertySchema::new().enum_values(decisions), true).property(
        "feedback",
        StringPropertySchema::new(),
        false,
    )
}

#[derive(Default)]
struct TurnQueue {
    cx: Option<ConnectionTo<Client>>,
    running: Option<RunningTurn>,
    waiting: VecDeque<(PromptRequest, Responder<PromptResponse>)>,
    refusal: Option<acp::Error>,
    taken: usize,
    script: Option<Arc<Turn>>,
    asked: Option<RequestCancellationHandle>,
}

struct RunningTurn {
    session_id: SessionId,
    message_id: String,
}

impl TurnQueue {
    fn start(&mut self, request: PromptRequest, responder: Responder<PromptResponse>) {
        if self.running.is_none() {
            self.send(running_notification(request.session_id.clone()));
            let message_id = format!("message-{}", self.taken + 1);
            self.running = Some(RunningTurn { session_id: request.session_id.clone(), message_id });
        }
        self.take(request, responder);
    }

    fn take(&mut self, request: PromptRequest, responder: Responder<PromptResponse>) {
        self.taken += 1;
        let user_message_id = format!("user-message-{}", self.taken);
        let echo = super::user_message(&user_message_id, request.prompt);
        self.send(UpdateSessionNotification::new(request.session_id, echo));
        let _ = responder.respond(PromptResponse::new(user_message_id));
    }

    fn send(&self, notification: UpdateSessionNotification) {
        if let Some(cx) = &self.cx {
            let _ = cx.send_notification(notification);
        }
    }
}

#[derive(Default)]
struct Holds(HashMap<TypeId, Box<dyn Any + Send + Sync>>);

impl Holds {
    fn hand_over<T: JsonRpcRequest>(
        &self,
        request: T,
        responder: Responder<T::Response>,
    ) -> Option<(T, Responder<T::Response>)> {
        let held = self
            .0
            .get(&TypeId::of::<T>())
            .and_then(|held| held.downcast_ref::<mpsc::UnboundedSender<(T, Responder<T::Response>)>>());
        match held {
            Some(sender) => {
                let _ = sender.send((request, responder));
                None
            }
            None => Some((request, responder)),
        }
    }
}

struct Recorder {
    connection: mpsc::UnboundedSender<ConnectionTo<Client>>,
    initialize: mpsc::UnboundedSender<InitializeRequest>,
    new_session: mpsc::UnboundedSender<NewSessionRequest>,
    login: mpsc::UnboundedSender<LoginAuthRequest>,
    config: mpsc::UnboundedSender<SetSessionConfigOptionRequest>,
    prompt: mpsc::UnboundedSender<PromptRequest>,
    resume: mpsc::UnboundedSender<ResumeSessionRequest>,
    cancel: mpsc::UnboundedSender<CancelSessionNotification>,
    mcp: mpsc::UnboundedSender<McpRequest>,
    search: mpsc::UnboundedSender<PromptSearchParams>,
    close_session: mpsc::UnboundedSender<CloseSessionRequest>,
    extensions: mpsc::UnboundedSender<String>,
}

impl Recorder {
    fn new(turns: QueuedTurns, hang_up: Arc<Notify>) -> (Self, FakeAgentRequests) {
        let (connection, connection_rx) = mpsc::unbounded_channel();
        let (initialize, initialize_rx) = mpsc::unbounded_channel();
        let (new_session, new_session_rx) = mpsc::unbounded_channel();
        let (login, login_rx) = mpsc::unbounded_channel();
        let (config, config_rx) = mpsc::unbounded_channel();
        let (prompt, prompt_rx) = mpsc::unbounded_channel();
        let (resume, resume_rx) = mpsc::unbounded_channel();
        let (cancel, cancel_rx) = mpsc::unbounded_channel();
        let (mcp, mcp_rx) = mpsc::unbounded_channel();
        let (search, search_rx) = mpsc::unbounded_channel();
        let (close_session, close_session_rx) = mpsc::unbounded_channel();
        let (extensions, extensions_rx) = mpsc::unbounded_channel();
        let recorder = Self {
            connection,
            initialize,
            new_session,
            login,
            config,
            prompt,
            resume,
            cancel,
            mcp,
            search,
            close_session,
            extensions,
        };
        let requests = FakeAgentRequests {
            connection: AgentConnection::Waiting(connection_rx),
            initialize: initialize_rx,
            new_session: new_session_rx,
            login: login_rx,
            config: config_rx,
            prompt: prompt_rx,
            resume: resume_rx,
            cancel: cancel_rx,
            mcp: mcp_rx,
            search: search_rx,
            close_session: close_session_rx,
            extensions: extensions_rx,
            turns,
            held: HashMap::new(),
            hang_up,
        };
        (recorder, requests)
    }
}

const REPLAYED_MESSAGE_ID: &str = "message";

fn message(session_id: &str, message_id: &str, text: &str) -> UpdateSessionNotification {
    UpdateSessionNotification::new(SessionId::new(session_id), super::message_chunk(message_id, text))
}
