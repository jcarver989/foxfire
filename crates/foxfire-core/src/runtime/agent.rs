use super::{SessionRuntime, Task};
use crate::command::{AgentCommand, CommandResult, PromptRejection};
use crate::connection::{list_sessions, resume_request};
use crate::native::{build_attachments, local_status};
use agent_client_protocol::v2::schema::{AuthStatusRequest, LoginAuthRequest, NewSessionRequest};
use agent_client_protocol::{ErrorCode, JsonRpcRequest, is_connection_terminated, is_incoming_transport_closed};
use foxfire_acp::aether::{McpRequest, SessionPreviewParams, WorkspaceListParams, WorkspaceMoveParams};
use foxfire_acp::client::AcpClientError;
use futures::FutureExt;
use tokio::task::spawn_blocking;

impl SessionRuntime {
    pub fn dispatch(&mut self, command: AgentCommand) {
        match command {
            AgentCommand::PrepareSubmission { attachments, access } => {
                let preparing = self.start(blocking(move || {
                    CommandResult::SubmissionPrepared(build_attachments(&attachments, access))
                }));
                if let Some(superseded) = self.preparing.replace(preparing) {
                    superseded.abort();
                }
            }
            AgentCommand::ReadWorkspaceStatus { cwd } => {
                self.start(blocking(move || CommandResult::WorkspaceResolved { status: local_status(&cwd), cwd }));
            }
            AgentCommand::Prompt { request_id, request } => {
                self.request(request, move |result| CommandResult::Prompt {
                    request_id,
                    result: result.map(drop).map_err(prompt_rejection),
                });
            }
            AgentCommand::Cancel(notification) => {
                self.ready.push_back(CommandResult::Notified(self.handle.notify(notification)));
            }
            AgentCommand::SetConfigOption { conversation_id, request } => {
                self.request(request, move |result| CommandResult::ConfigOptionsUpdated { conversation_id, result });
            }
            AgentCommand::AuthenticateMcpServer { session_id, server_name } => {
                let request = McpRequest::Authenticate { session_id: session_id.to_string(), server_name };
                self.ready.push_back(CommandResult::Notified(self.handle.notify(request)));
            }
            AgentCommand::Authenticate { method_id } => {
                self.request(LoginAuthRequest::new(method_id.clone()), move |result| {
                    CommandResult::AuthenticationCompleted { method_id, result }
                });
            }
            AgentCommand::FetchAuthStatus => {
                self.request(AuthStatusRequest::new(), CommandResult::AuthStatusFetched);
            }
            AgentCommand::ListSessions => {
                let handle = self.handle.clone();
                self.requests
                    .push(async move { CommandResult::SessionsListed(list_sessions(&handle, None).await) }.boxed());
            }
            AgentCommand::ResumeSession { session_id, cwd } => {
                self.request(resume_request(session_id.clone(), cwd), move |result| CommandResult::ResumeSession {
                    session_id,
                    result,
                });
            }
            AgentCommand::NewSession { cwd, config_options } => {
                let request = NewSessionRequest::new(cwd).config_options(config_options);
                self.request(request, CommandResult::NewSession);
            }
            AgentCommand::SearchPrompts(params) => {
                let query = params.query.clone();
                self.request(params, move |result| CommandResult::PromptSearchResults { query, result });
            }
            AgentCommand::SessionPreview { session_id } => {
                let request = SessionPreviewParams { session_id: session_id.to_string() };
                self.request(request, move |result| CommandResult::SessionPreviewLoaded { session_id, result });
            }
            AgentCommand::ListWorkspaces { session_id } => {
                let request = WorkspaceListParams { session_id: session_id.to_string() };
                self.request(request, CommandResult::WorkspacesListed);
            }
            AgentCommand::MoveWorkspace { session_id, target } => {
                let request = WorkspaceMoveParams { session_id: session_id.to_string(), target };
                self.request(request, CommandResult::WorkspaceMoved);
            }
            AgentCommand::ResolveComment(params) => {
                self.request(params, |result| CommandResult::Notified(result.map(|_| ())));
            }
        }
    }

    fn request<T: JsonRpcRequest + Send + 'static>(
        &mut self,
        request: T,
        complete: impl FnOnce(Result<T::Response, AcpClientError>) -> CommandResult + Send + 'static,
    ) {
        let response = self.handle.request(request);
        self.requests.push(Box::pin(response.map(complete)));
    }
}

fn blocking(work: impl FnOnce() -> CommandResult + Send + 'static) -> Task {
    let working = spawn_blocking(work);
    Box::pin(async move { working.await.unwrap_or_else(|error| CommandResult::BackgroundFailed(error.to_string())) })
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
