use super::Task;
use crate::command::{AgentCommand, ChatCommand, ChatReply, CommandResult, PromptRejection, Reply};
use crate::connection::{list_sessions, resume_request};
use crate::session_model::initial_workspace_status;
use agent_client_protocol::v2::schema::{
    AuthStatusRequest, CancelSessionNotification, LoginAuthRequest, NewSessionRequest, PromptRequest,
    SetSessionConfigOptionRequest,
};
use agent_client_protocol::{ErrorCode, JsonRpcRequest, is_connection_terminated, is_incoming_transport_closed};
use foxfire_acp::aether::{
    McpRequest, SessionPreviewParams, WorkspaceListParams, WorkspaceMoveParams, WorkspaceStatusPayload,
};
use foxfire_acp::chat::{FoxfireMeta, PromptMeta};
use foxfire_acp::client::{AcpClientError, AcpClientHandle};
use futures::FutureExt;
use futures::stream::FuturesUnordered;

pub(super) type Requests = FuturesUnordered<Task>;

pub(super) fn execute(
    handle: &AcpClientHandle,
    command: AgentCommand,
    requests: &mut Requests,
) -> Option<CommandResult> {
    match command {
        AgentCommand::Prompt { request_id, session_id, content, sources, idempotency_key } => {
            let mut request = PromptRequest::new(session_id, content).idempotency_key(idempotency_key);
            if !sources.is_empty() {
                request = request.meta(PromptMeta { sources }.to_meta());
            }
            submit_request(handle, requests, request, move |result| CommandResult::Prompt {
                request_id,
                result: result.map(drop).map_err(prompt_rejection),
            });
        }
        AgentCommand::Cancel { session_id } => {
            return Some(CommandResult::Notified(handle.notify(CancelSessionNotification::new(session_id))));
        }
        AgentCommand::SetConfigOption { conversation_id, session_id, config_id, value } => submit_request(
            handle,
            requests,
            SetSessionConfigOptionRequest::new(session_id, config_id, value),
            move |result| CommandResult::ConfigOptionsUpdated { conversation_id, result },
        ),
        AgentCommand::AuthenticateMcpServer { session_id, server_name } => {
            let request = McpRequest::Authenticate { session_id: session_id.to_string(), server_name };
            return Some(CommandResult::Notified(handle.notify(request)));
        }
        AgentCommand::Authenticate { method_id } => {
            submit_request(handle, requests, LoginAuthRequest::new(method_id.clone()), move |result| {
                CommandResult::Reply(Reply::AuthenticationCompleted { method_id, result })
            });
        }
        AgentCommand::FetchAuthStatus => {
            submit_request(handle, requests, AuthStatusRequest::new(), CommandResult::AuthStatusFetched);
        }
        AgentCommand::ListSessions => {
            let handle = handle.clone();
            requests.push(async move { CommandResult::SessionsListed(list_sessions(&handle, None).await) }.boxed());
        }
        AgentCommand::ResumeSession { session_id, cwd } => {
            submit_request(handle, requests, resume_request(session_id.clone(), cwd), move |result| {
                CommandResult::ResumeSession { session_id, result }
            });
        }
        AgentCommand::NewSession { cwd, config_options } => {
            let request = NewSessionRequest::new(cwd).config_options(config_options);
            submit_request(handle, requests, request, CommandResult::NewSession);
        }
        AgentCommand::SearchPrompts(params) => {
            let query = params.query.clone();
            submit_request(handle, requests, params, move |result| CommandResult::PromptSearchResults {
                query,
                result,
            });
        }
        AgentCommand::SessionPreview { session_id } => {
            let request = SessionPreviewParams { session_id: session_id.to_string() };
            submit_request(handle, requests, request, move |result| {
                CommandResult::Reply(Reply::SessionPreviewLoaded { session_id, result })
            });
        }
        AgentCommand::ListWorkspaces { session_id } => {
            let request = WorkspaceListParams { session_id: session_id.to_string() };
            submit_request(handle, requests, request, CommandResult::WorkspacesListed);
        }
        AgentCommand::MoveWorkspace { session_id, target } => {
            let request = WorkspaceMoveParams { session_id: session_id.to_string(), target };
            submit_request(handle, requests, request, CommandResult::WorkspaceMoved);
        }
        AgentCommand::FetchWorkspaceStatus { session_id, cwd } => {
            let request = WorkspaceStatusPayload { session_id: session_id.to_string() };
            submit_request(handle, requests, request, move |result| {
                let status = result.unwrap_or_else(|_| initial_workspace_status(&cwd));
                CommandResult::WorkspaceResolved { cwd, status }
            });
        }
        AgentCommand::Chat(ChatCommand::Join(params)) => {
            let session_id = params.session_id.clone();
            submit_request(handle, requests, params, move |result| CommandResult::Chat {
                session_id,
                reply: ChatReply::Joined(result),
            });
        }
        AgentCommand::Chat(ChatCommand::Post(params)) => {
            let (session_id, key) = (params.session_id.clone(), params.key.clone());
            submit_request(handle, requests, params, move |result| CommandResult::Chat {
                session_id,
                reply: ChatReply::Posted { key, result },
            });
        }
        AgentCommand::Chat(ChatCommand::History(params)) => {
            let session_id = params.session_id.clone();
            submit_request(handle, requests, params, move |result| CommandResult::Chat {
                session_id,
                reply: ChatReply::History(result),
            });
        }
        AgentCommand::Chat(ChatCommand::Read(params)) => return Some(CommandResult::Notified(handle.notify(params))),
        AgentCommand::ResolveComment(params) => {
            submit_request(handle, requests, params, |result| CommandResult::Notified(result.map(|_| ())));
        }
    }
    None
}

fn prompt_rejection(error: AcpClientError) -> PromptRejection {
    match error {
        AcpClientError::Protocol(error) if error.code == ErrorCode::REQUEST_CANCELLED => PromptRejection::Cancelled,
        AcpClientError::Protocol(error) if is_incoming_transport_closed(&error) || is_connection_terminated(&error) => {
            PromptRejection::Interrupted
        }
        error => PromptRejection::Failed(error.to_string()),
    }
}

fn submit_request<T: JsonRpcRequest + Send + 'static>(
    handle: &AcpClientHandle,
    requests: &mut Requests,
    request: T,
    complete: impl FnOnce(Result<T::Response, AcpClientError>) -> CommandResult + Send + 'static,
) {
    let response = handle.request(request);
    requests.push(Box::pin(response.map(complete)));
}
