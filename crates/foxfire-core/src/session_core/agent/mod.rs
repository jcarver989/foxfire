mod events;
mod prompts;
mod transitions;

use super::{Effect, ForegroundOperation, NativeUpdate, SessionCoreConfig, SessionState, SessionViewConfig, ViewInput};
use crate::command::{AgentCommand, CommandResult, Reply, RequestId};
use crate::elicitation::{ElicitationAnswer, ElicitationId, PendingElicitation};
use crate::session_model::{SessionSetting, WorkspaceStatus};
use agent_client_protocol::v2::schema::{
    AuthStatusResponse, CancelSessionNotification, PromptSuggestion, SessionConfigOption, SetSessionConfigOptionRequest,
};
use foxfire_acp::TurnOutcome;
use foxfire_acp::aether::PromptSearchParams;
use foxfire_acp::artifact::comment::ResolveCommentParams;
use foxfire_acp::client::AcpEvent;
use foxfire_acp::conversation::NoticeLevel;
use std::mem;
use std::ops::Deref;

/// The owner of an agent's session. It interprets the agent's events and decides what to ask of the agent.
pub struct AgentSession {
    state: SessionState,
    /// What the agent wrote for each of the state's prompt suggestions.
    suggested: Vec<PromptSuggestion>,
    next_suggestion: u64,
    ended_turn: Option<TurnOutcome>,
    workspace_status: Option<WorkspaceStatus>,
    commands: Vec<AgentCommand>,
    effects: Vec<Effect>,
}

pub enum AgentInput {
    Event(AcpEvent),
    Result(CommandResult),
}

impl Deref for AgentSession {
    type Target = SessionState;

    fn deref(&self) -> &SessionState {
        &self.state
    }
}

impl AgentSession {
    pub fn new(config: SessionCoreConfig) -> Self {
        Self {
            state: SessionState::new(SessionViewConfig::from(config)),
            suggested: Vec::new(),
            next_suggestion: 0,
            ended_turn: None,
            workspace_status: None,
            commands: Vec::new(),
            effects: Vec::new(),
        }
    }

    pub fn take_commands(&mut self) -> Vec<AgentCommand> {
        mem::take(&mut self.commands)
    }

    pub fn take_effects(&mut self) -> Vec<Effect> {
        mem::take(&mut self.effects)
    }

    pub fn on_input(&mut self, input: AgentInput) {
        match input {
            AgentInput::Event(event) => self.on_event(event),
            AgentInput::Result(result) => self.on_result(result),
        }
    }

    pub fn cancel(&mut self) {
        self.state.questions.clear();
        if self.state.waiting_for_response() {
            self.dispatch(AgentCommand::Cancel(CancelSessionNotification::new(self.session_id().clone())));
        }
    }

    pub fn answer_elicitation(&mut self, id: ElicitationId, answer: ElicitationAnswer) {
        if let Some(question) = self.state.take_question(id) {
            question.answer(answer);
        }
    }

    pub fn set_config_option(&mut self, request: SetSessionConfigOptionRequest) {
        if self.state.select_config_value(&request) {
            self.settings_changed(SessionSetting::ConfigOptions);
        }
        self.request_config_option(request);
    }

    pub fn authenticate(&mut self, method_id: String) {
        self.dispatch(AgentCommand::Authenticate { method_id });
    }

    pub fn fetch_auth_status(&mut self) {
        self.dispatch(AgentCommand::FetchAuthStatus);
    }

    pub fn authenticate_mcp_server(&mut self, server_name: String) {
        self.dispatch(AgentCommand::AuthenticateMcpServer { session_id: self.session_id().clone(), server_name });
    }

    pub fn search_prompts(&mut self, params: PromptSearchParams) {
        self.dispatch(AgentCommand::SearchPrompts(params));
    }

    /// Marks a comment's thread done, or reopens it.
    pub fn resolve_comment(&mut self, params: ResolveCommentParams) {
        self.dispatch(AgentCommand::ResolveComment(params));
    }

    /// Keeps whole drafts and sign-in state off the shared stream.
    pub fn native_update(&mut self, previous_queue: &mut Vec<RequestId>, effects: Vec<Effect>) -> ViewInput {
        let state = &self.state;
        let ids = state.queued_prompts.iter().map(|p| p.request_id);
        let queued = if ids.clone().eq(previous_queue.iter().copied()) {
            None
        } else {
            *previous_queue = ids.collect();
            Some(state.queued_prompts.clone())
        };
        ViewInput::Native(Box::new(NativeUpdate {
            cwd: state.session.working_dir().to_owned(),
            workspace_status: self.workspace_status.take(),
            auth_status: state.session.auth_status().cloned(),
            server_statuses: state.session.server_statuses().to_vec(),
            foreground: state.foreground.clone(),
            queued,
            effects,
        }))
    }

    /// The question the last input asked, until something watches for its withdrawal.
    pub fn unwatched_question(&mut self) -> Option<&mut PendingElicitation> {
        self.state.questions.last_mut().filter(|question| question.withdrawal.is_none())
    }

    fn on_result(&mut self, result: CommandResult) {
        match result {
            CommandResult::Prompt { request_id, result } => self.finish_prompt(request_id, result),
            CommandResult::Notified(Ok(())) | CommandResult::PromptSearchResults { .. } => {}
            CommandResult::Notified(Err(error)) => self.report_error(&error.to_string()),
            CommandResult::BackgroundFailed(error) => {
                if let Some((origin, submission)) = self.state.foreground.take_prepared_prompt() {
                    self.reply(origin, Reply::SubmissionRestored(submission));
                }
                self.report_error(&format!("Background task failed: {error}"));
            }
            CommandResult::NewSession(result) => self.on_new_session(result),
            CommandResult::ResumeSession { session_id, result } => self.on_resume_result(&session_id, result),
            CommandResult::ConfigOptionsUpdated { conversation_id, result } => {
                if conversation_id == self.state.conversation.id() {
                    match result {
                        Ok(response) => self.set_config_options(response.config_options),
                        Err(error) => {
                            tracing::warn!("set_session_config_option failed: {error}");
                            self.report_error(&format!("Failed to update setting: {error}"));
                        }
                    }
                }
            }
            CommandResult::SubmissionPrepared(outcome) => self.finish_submission(outcome),
            CommandResult::WorkspaceResolved { cwd, status } => {
                if self.state.session.working_dir() == cwd {
                    self.workspace_status = Some(status);
                }
            }
            CommandResult::SessionsListed(Ok(mut sessions)) => {
                sessions.retain(|session| session.session_id != *self.session_id());
                self.reply(None, Reply::SessionsListed(sessions));
            }
            CommandResult::SessionsListed(Err(error)) => {
                self.report_error(&format!("Failed to list sessions: {error}"));
            }
            CommandResult::SessionPreviewLoaded { session_id, result } => {
                self.reply(None, Reply::SessionPreviewLoaded { session_id, result });
            }
            CommandResult::AuthenticationCompleted { method_id, result } => {
                if let Err(error) = &result {
                    tracing::warn!("Provider authentication failed for {method_id}: {error}");
                }
                self.reply(None, Reply::AuthenticationCompleted { method_id, result });
            }
            CommandResult::AuthStatusFetched(Ok(response)) => self.set_auth_status(response),
            CommandResult::AuthStatusFetched(Err(error)) => tracing::warn!("auth/status failed: {error}"),
            CommandResult::WorkspacesListed(Ok(response)) => {
                self.state.foreground = ForegroundOperation::PickingWorkspace;
                self.effects.push(Effect::WorkspacesListed(response.workspaces));
            }
            CommandResult::WorkspacesListed(Err(error)) => {
                self.abandon_foreground_operation(&format!("Failed to list workspaces: {error}"));
            }
            CommandResult::WorkspaceMoved(Ok(response)) => self.on_workspace_moved(response.new_cwd),
            CommandResult::WorkspaceMoved(Err(error)) => {
                self.abandon_foreground_operation(&format!("Workspace move failed: {error}"));
            }
            CommandResult::ElicitationWithdrawn(request) => {
                self.state.questions.retain(|question| question.request_id != request);
            }
        }
    }

    fn notify(&mut self, message: &str) {
        self.state.conversation.append_notice(NoticeLevel::Info, message);
    }

    fn report_error(&mut self, message: &str) {
        self.state.conversation.append_notice(NoticeLevel::Error, message);
    }

    fn reply(&mut self, origin: Option<RequestId>, reply: Reply) {
        self.effects.push(Effect::Reply(origin, reply));
    }

    fn dispatch(&mut self, command: AgentCommand) {
        self.commands.push(command);
    }

    fn set_auth_status(&mut self, auth_status: AuthStatusResponse) {
        self.state.session.set_auth_status(auth_status);
        self.settings_changed(SessionSetting::AuthStatus);
    }

    fn set_config_options(&mut self, config_options: Vec<SessionConfigOption>) {
        self.state.session.update_config_options(config_options);
        self.settings_changed(SessionSetting::ConfigOptions);
    }

    fn settings_changed(&mut self, setting: SessionSetting) {
        self.effects.push(Effect::SessionSettingsChanged(setting));
    }

    fn end_turn(&mut self, outcome: TurnOutcome) {
        // A cancellation suppresses the bell even if other queued prompts finish.
        if self.ended_turn != Some(TurnOutcome::Cancelled) {
            self.ended_turn = Some(outcome);
        }
    }

    fn announce_if_settled(&mut self) {
        if !self.state.waiting_for_response()
            && self.ended_turn.take().is_some_and(|outcome| outcome != TurnOutcome::Cancelled)
        {
            self.effects.push(Effect::TurnFinished);
        }
    }
}
