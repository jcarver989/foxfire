use super::AgentSession;
use crate::command::AgentCommand;
use crate::session_core::ForegroundOperation;
use crate::session_model::WorkspaceAccess;
use agent_client_protocol::v2::schema::{self as acp, SessionId};
use foxfire_acp::aether::WorkspaceMoveTarget;
use foxfire_acp::client::AcpClientError;
use std::mem;
use std::path::{Path, PathBuf};

impl AgentSession {
    pub fn new_session(&mut self) {
        if let Some(refusal) = self.state.refusal("clear") {
            return self.notify(&refusal);
        }
        self.reset_conversation(self.session_id().clone());
        let previous_selections: Vec<_> = self
            .state
            .session
            .config_options()
            .iter()
            .filter_map(|option| option.select().map(|select| (option.id.clone(), select.current_value.clone())))
            .collect();
        let config_options = if self.state.session.takes_initial_config_options() {
            previous_selections
                .iter()
                .map(|(id, value)| acp::InitialSessionConfigOption::new(id.as_str(), value.as_str()))
                .collect()
        } else {
            Vec::new()
        };
        self.state.foreground = ForegroundOperation::CreatingSession { previous_selections };
        self.dispatch(AgentCommand::NewSession { cwd: self.state.session.working_dir().to_path_buf(), config_options });
    }

    pub fn list_sessions(&mut self) {
        self.dispatch(AgentCommand::ListSessions);
    }

    pub fn preview_session(&mut self, session_id: SessionId) {
        self.dispatch(AgentCommand::SessionPreview { session_id });
    }

    pub fn resume_session(&mut self, session_id: &SessionId, cwd: &Path) {
        if let Some(refusal) = self.state.refusal("resume") {
            return self.notify(&refusal);
        }
        self.reset_conversation(session_id.clone());
        self.set_config_options(Vec::new());
        self.state.foreground = ForegroundOperation::ResumingSession {
            session_id: session_id.clone(),
            cwd: cwd.to_path_buf(),
            moved: false,
        };
        self.dispatch(AgentCommand::ResumeSession { session_id: session_id.clone(), cwd: cwd.to_path_buf() });
    }

    pub fn begin_workspace_move(&mut self) {
        if let Some(refusal) = self.state.refusal("move workspace") {
            return self.notify(&refusal);
        }
        self.state.foreground = ForegroundOperation::ListingWorkspaces;
        self.dispatch(AgentCommand::ListWorkspaces { session_id: self.session_id().clone() });
    }

    pub fn move_workspace(&mut self, target: WorkspaceMoveTarget) {
        self.state.foreground = ForegroundOperation::MovingWorkspace;
        self.dispatch(AgentCommand::MoveWorkspace { session_id: self.session_id().clone(), target });
    }

    pub fn cancel_workspace_pick(&mut self) {
        if matches!(self.state.foreground, ForegroundOperation::PickingWorkspace) {
            self.state.foreground = ForegroundOperation::Idle;
        }
    }

    pub(super) fn on_new_session(&mut self, result: Result<acp::NewSessionResponse, AcpClientError>) {
        let response = match result {
            Ok(response) => response,
            Err(error) => {
                return self.abandon_foreground_operation(&format!("Failed to create new session: {error}"));
            }
        };
        let ForegroundOperation::CreatingSession { previous_selections } = mem::take(&mut self.state.foreground) else {
            return;
        };
        if response.session_id != *self.session_id() {
            self.state.conversation.reset(response.session_id);
        }
        self.set_config_options(response.config_options);
        self.restore_config_selections(&previous_selections);
    }

    pub(super) fn on_resume_result(
        &mut self,
        session_id: &SessionId,
        result: Result<acp::ResumeSessionResponse, AcpClientError>,
    ) {
        let (cwd, moved) = match &self.state.foreground {
            ForegroundOperation::ResumingSession { session_id: expected, cwd, moved } if expected == session_id => {
                (cwd.clone(), *moved)
            }
            _ => return,
        };
        let response = match result {
            Ok(response) => response,
            Err(error) => {
                return self.abandon_foreground_operation(&format!("Failed to resume session: {error}"));
            }
        };
        if self.state.session.working_dir() != cwd {
            self.change_working_dir(cwd);
        }
        self.set_config_options(response.config_options);
        self.state.conversation.unconfirm_sub_agents();
        if moved {
            self.notify(&format!("Moved to {}", self.state.session.working_dir().display()));
        }
        self.state.foreground = ForegroundOperation::Idle;
    }

    pub(super) fn on_workspace_moved(&mut self, new_cwd: PathBuf) {
        let session_id = self.session_id().clone();
        self.reset_conversation(session_id.clone());
        self.state.foreground =
            ForegroundOperation::ResumingSession { session_id: session_id.clone(), cwd: new_cwd.clone(), moved: true };
        self.dispatch(AgentCommand::ResumeSession { session_id, cwd: new_cwd.clone() });
        self.change_working_dir(new_cwd);
    }

    pub(super) fn abandon_foreground_operation(&mut self, message: &str) {
        self.report_error(message);
        self.state.foreground = ForegroundOperation::Idle;
    }

    pub(super) fn request_config_option(&mut self, request: acp::SetSessionConfigOptionRequest) {
        self.dispatch(AgentCommand::SetConfigOption { conversation_id: self.state.conversation.id(), request });
    }

    pub fn refresh_workspace_status(&mut self) {
        if self.state.session.workspace_access() == WorkspaceAccess::Local {
            self.dispatch(AgentCommand::ReadWorkspaceStatus { cwd: self.state.session.working_dir().to_owned() });
        }
    }

    fn change_working_dir(&mut self, cwd: PathBuf) {
        self.state.session.set_working_dir(cwd);
        self.refresh_workspace_status();
    }

    fn reset_conversation(&mut self, session_id: SessionId) {
        self.state.conversation.reset(session_id);
        self.ended_turn = None;
        self.state.foreground.take_prepared_prompt();
    }

    fn restore_config_selections(&mut self, previous: &[(String, String)]) {
        for (config_id, value) in previous {
            let Some(option) = self.state.session.config_options().iter().find(|option| option.id == *config_id) else {
                continue;
            };
            let Some(select) = option.select() else {
                continue;
            };
            if select.current_value != *value {
                self.request_config_option(acp::SetSessionConfigOptionRequest::new(
                    self.session_id().clone(),
                    config_id.as_str(),
                    value.as_str(),
                ));
            }
        }
    }
}
