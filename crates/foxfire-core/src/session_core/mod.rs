mod acp_reducer;
mod projection;
mod prompts;
mod transitions;

pub use projection::{NativeUpdate, Projection, ViewAction};

pub use prompts::{QueuedPrompt, prompt_suggestion_text};

use crate::command::{AgentCommand, Command, CommandResult, GitReviewCommand, Reply, RequestId, ReviewSource};
use crate::composer::file_listing::FileListing;
use crate::composer::prompt_search::PromptSearchState;
use crate::composer::submission::Submission;
use crate::elicitation::{Elicitation, ElicitationAnswer, ElicitationId, PendingElicitation};
use crate::session_model::{SessionModel, SessionSetting, WorkspaceAccess, WorkspaceStatus};
use agent_client_protocol::v2::schema as acp;
use clankerdiff_client::{ClientState, DiffReviewEvent};
use foxfire_acp::aether::WorkspaceEntry;
use foxfire_acp::artifact::ArtifactId;
use foxfire_acp::artifact::comment::ResolveCommentParams;
use foxfire_acp::client::AcpEvent;
use foxfire_acp::conversation::{Conversation, NoticeLevel};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;

pub enum Input {
    Projection(Box<Projection>),
    Native(Box<NativeUpdate>),
    WorkspaceFiles(FileListing),
    Event(AcpEvent),
    Elicitation(PendingElicitation),
    Result(CommandResult),
}

pub struct SessionCore {
    projected: bool,
    session: SessionModel,
    conversation: Conversation,
    available_commands: Vec<CommandEntry>,
    prompt_suggestions: Vec<acp::PromptSuggestion>,
    foreground: ForegroundOperation,
    queued_prompts: Vec<QueuedPrompt>,
    ended_turn: Option<TurnEnd>,
    pub(crate) questions: Vec<PendingElicitation>,
    pub(crate) concurrent_questions: bool,
    git_review: GitReview,
    workspace_files: Option<FileListing>,
    artifact_loads: Vec<(ArtifactId, Option<RequestId>)>,
    prompt_search: PromptSearchState,
    effects: Vec<Effect>,
}

/// Initial presentation shared by the application hosts. No ACP handshake is required for a view.
#[derive(Clone)]
pub struct SessionViewConfig {
    pub session_id: acp::SessionId,
    pub model: SessionModel,
}

impl From<SessionCoreConfig> for SessionViewConfig {
    fn from(config: SessionCoreConfig) -> Self {
        Self { session_id: config.session_response.session_id.clone(), model: SessionModel::from_config(config) }
    }
}

#[derive(Clone)]
pub struct SessionCoreConfig {
    pub initialize_response: acp::InitializeResponse,
    pub session_response: acp::NewSessionResponse,
    pub working_dir: PathBuf,
    pub workspace_status: WorkspaceStatus,
    pub workspace_access: WorkspaceAccess,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct CommandEntry {
    pub name: String,
    pub description: String,
    pub has_input: bool,
    pub hint: Option<String>,
    pub skill: bool,
}

#[derive(Debug)]
pub enum Effect {
    Dispatch(Command),
    ElicitationRequested,
    ElicitationDismissed,
    TurnFinished,
    SessionChanged,
    SessionSettingsChanged(SessionSetting),
    GitReviewChanged,
    WorkspaceFilesChanged,
    WorkspacesListed(Vec<WorkspaceEntry>),
    PromptSearchUpdated,
    ConnectionClosed,
    Reply(Option<RequestId>, Reply),
}

#[derive(Debug, Default, Clone)]
pub enum ForegroundOperation {
    #[default]
    Idle,
    PreparingPrompt(Option<RequestId>, Submission),
    CreatingSession {
        previous_selections: Vec<(String, String)>,
    },
    ResumingSession {
        session_id: acp::SessionId,
        cwd: PathBuf,
        moved: bool,
    },
    ListingWorkspaces,
    PickingWorkspace,
    MovingWorkspace,
}

impl SessionCore {
    pub fn new(config: impl Into<SessionViewConfig>) -> Self {
        let config = config.into();
        let conversation = Conversation::new(config.session_id);
        Self {
            projected: false,
            session: config.model,
            conversation,
            available_commands: Vec::new(),
            prompt_suggestions: Vec::new(),
            foreground: ForegroundOperation::Idle,
            queued_prompts: Vec::new(),
            ended_turn: None,
            questions: Vec::new(),
            concurrent_questions: false,
            git_review: GitReview::Closed,
            workspace_files: None,
            artifact_loads: Vec::new(),
            prompt_search: PromptSearchState::default(),
            effects: Vec::new(),
        }
    }

    pub fn session(&self) -> &SessionModel {
        &self.session
    }

    pub fn session_id(&self) -> &acp::SessionId {
        self.conversation.session_id()
    }

    pub fn conversation(&self) -> &Conversation {
        &self.conversation
    }

    pub fn available_commands(&self) -> &[CommandEntry] {
        &self.available_commands
    }

    pub fn prompt_suggestions(&self) -> &[acp::PromptSuggestion] {
        &self.prompt_suggestions
    }

    pub fn foreground(&self) -> &ForegroundOperation {
        &self.foreground
    }

    pub fn queued_prompts(&self) -> &[QueuedPrompt] {
        &self.queued_prompts
    }

    /// Outstanding requests, including those from child sessions.
    pub fn questions(&self) -> impl ExactSizeIterator<Item = (ElicitationId, Option<&str>, &Elicitation)> {
        self.questions.iter().map(|p| (p.id, p.session.as_deref(), &p.elicitation))
    }

    pub fn elicitation(&self) -> Option<(ElicitationId, &Elicitation)> {
        self.questions.last().map(|p| (p.id, &p.elicitation))
    }

    pub fn git_review(&self) -> Option<&Arc<ClientState>> {
        match &self.git_review {
            GitReview::Open(state) => Some(state),
            GitReview::Closed | GitReview::Opening => None,
        }
    }

    pub fn files(&self) -> FileListing {
        self.workspace_files.clone().unwrap_or_else(|| FileListing::of(self.git_review().map(Arc::as_ref)))
    }

    /// Only review-backed workspaces need to open a review to browse files.
    pub fn ensure_files(&mut self) {
        if self.workspace_files.is_none() {
            self.ensure_git_review();
        }
    }

    pub fn prompt_search(&self) -> &PromptSearchState {
        &self.prompt_search
    }

    pub fn waiting_for_response(&self) -> bool {
        !self.conversation.turn().is_idle() || !self.queued_prompts.is_empty()
    }

    pub fn is_agent_busy(&self) -> bool {
        self.waiting_for_response() || self.conversation.any_running()
    }

    pub fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    pub fn on_input(&mut self, input: Input) {
        match input {
            Input::Projection(update) => self.apply_projection(*update),
            Input::Native(update) => self.apply_native(*update),
            Input::WorkspaceFiles(files) => {
                self.workspace_files = Some(files);
                self.effects.push(Effect::WorkspaceFilesChanged);
            }
            Input::Elicitation(pending) => self.ask(pending),
            Input::Event(event) => self.on_acp_event(event),
            Input::Result(result) => self.on_command_result(result),
        }
    }

    pub fn cancel(&mut self, notification: acp::CancelSessionNotification) {
        if &notification.session_id != self.session_id() {
            return;
        }
        self.dismiss_elicitation();
        if self.waiting_for_response() {
            self.dispatch(AgentCommand::Cancel(notification));
        }
    }

    pub fn answer_elicitation(&mut self, id: ElicitationId, answer: ElicitationAnswer) {
        if let Some(index) = self.questions.iter().position(|p| p.id == id) {
            let question = self.questions.remove(index);
            if self.projected {
                self.intent(ViewAction::Answer(id, answer));
                if !self.questions.is_empty() {
                    self.effects.push(Effect::ElicitationRequested);
                }
            } else {
                question.answer(answer);
            }
        }
    }

    pub fn set_config_option(&mut self, request: acp::SetSessionConfigOptionRequest) {
        if &request.session_id != self.session_id() {
            return;
        }
        if let acp::SessionConfigOptionValue::Id { value } = &request.value
            && self.session.update_config_option_value(&request.config_id.0, &value.0)
        {
            self.settings_changed(SessionSetting::ConfigOptions);
        }
        self.request_config_option(request);
    }

    pub fn authenticate(&mut self, method_id: String) {
        self.dispatch(AgentCommand::Authenticate { method_id });
    }

    pub fn refresh_auth_status(&mut self) {
        if self.session.supports_auth_status() {
            self.dispatch(AgentCommand::FetchAuthStatus);
        }
    }

    pub fn authenticate_mcp_server(&mut self, server_name: String) {
        self.dispatch(AgentCommand::AuthenticateMcpServer { session_id: self.session_id().clone(), server_name });
    }

    pub fn open_git_review(&mut self) {
        let source = if self.session.workspace_access() == WorkspaceAccess::Local {
            ReviewSource::Local(self.session.working_dir().to_path_buf())
        } else {
            ReviewSource::Unavailable("no review endpoint configured for this remote workspace".to_owned())
        };
        self.git_review = GitReview::Opening;
        self.effects.push(Effect::Dispatch(Command::GitReview(GitReviewCommand::Open(source))));
    }

    pub fn send_review_event(&mut self, origin: Option<RequestId>, event: DiffReviewEvent) {
        if let DiffReviewEvent::SubmitReview(submission) = event {
            return self.submit_review(origin, submission);
        }
        if self.git_review != GitReview::Closed {
            self.effects.push(Effect::Dispatch(Command::GitReview(GitReviewCommand::Event(origin, event))));
        }
    }

    pub fn close_git_review(&mut self) {
        if std::mem::replace(&mut self.git_review, GitReview::Closed) != GitReview::Closed {
            self.effects.push(Effect::Dispatch(Command::GitReview(GitReviewCommand::Close)));
        }
    }

    pub fn ensure_git_review(&mut self) {
        if self.git_review == GitReview::Closed {
            self.open_git_review();
        }
    }

    pub fn load_artifact(&mut self, origin: Option<RequestId>, id: ArtifactId) {
        let session_id = self.session_id().clone();
        self.artifact_loads.push((id, origin));
        self.effects.push(Effect::Dispatch(Command::LoadArtifact { session_id, id }));
    }

    /// Marks a comment's thread done, or reopens it.
    pub fn resolve_comment(&mut self, params: ResolveCommentParams) {
        if &params.session_id == self.session_id() {
            self.dispatch(AgentCommand::ResolveComment(params));
        }
    }

    pub fn refresh_workspace_status(&mut self) {
        self.resolve_workspace(self.session.working_dir().to_path_buf());
    }

    pub fn notify(&mut self, message: &str) {
        if self.projected {
            self.intent(ViewAction::Notice(NoticeLevel::Info, message.into()));
        } else {
            self.conversation.append_notice(NoticeLevel::Info, message);
        }
    }

    pub fn report_error(&mut self, message: &str) {
        if self.projected {
            self.intent(ViewAction::Notice(NoticeLevel::Error, message.into()));
        } else {
            self.conversation.append_notice(NoticeLevel::Error, message);
        }
    }

    fn on_command_result(&mut self, result: CommandResult) {
        match result {
            CommandResult::Prompt { request_id, result } => {
                self.finish_prompt(request_id, result);
            }
            CommandResult::Notified(Err(error)) => self.report_error(&error.to_string()),
            CommandResult::BackgroundFailed(error) if self.projected => self.report_error(&error),
            CommandResult::BackgroundFailed(error) => {
                if let Some((origin, submission)) = self.foreground.take_prepared_prompt() {
                    self.reply(origin, Reply::SubmissionRestored(submission));
                }
                self.report_error(&format!("Background task failed: {error}"));
            }
            CommandResult::NewSession(Ok(response)) => {
                self.on_new_session(response.session_id, response.config_options);
            }
            CommandResult::NewSession(Err(error)) => {
                self.foreground = ForegroundOperation::Idle;
                self.report_error(&format!("Failed to create new session: {error}"));
            }
            CommandResult::ResumeSession { session_id, result } => self.on_resume_result(&session_id, result),
            CommandResult::ConfigOptionsUpdated { conversation_id, result }
                if conversation_id == self.conversation.id() =>
            {
                match result {
                    Ok(response) => {
                        self.session.update_config_options(response.config_options);
                        self.settings_changed(SessionSetting::ConfigOptions);
                    }
                    Err(error) => {
                        tracing::warn!("set_session_config_option failed: {error}");
                        self.report_error(&format!("Failed to update setting: {error}"));
                    }
                }
            }
            CommandResult::Notified(Ok(())) | CommandResult::ConfigOptionsUpdated { .. } => {}
            CommandResult::SubmissionPrepared(outcome) => self.finish_submission(outcome),
            CommandResult::WorkspaceResolved { cwd, status } => {
                if self.session.working_dir() == cwd {
                    self.session.set_workspace_status(status);
                }
            }
            CommandResult::SessionsListed(Ok(sessions)) => self.reply(None, Reply::SessionsListed(sessions)),
            CommandResult::SessionsListed(Err(error)) => {
                self.report_error(&format!("Failed to list sessions: {error}"));
            }
            CommandResult::AuthStatusFetched(Ok(response)) => self.set_auth_status(response),
            CommandResult::AuthStatusFetched(Err(error)) => {
                tracing::warn!("auth/status failed: {error}");
            }
            CommandResult::WorkspacesListed(Ok(response)) => {
                self.foreground = ForegroundOperation::PickingWorkspace;
                self.effects.push(Effect::WorkspacesListed(response.workspaces));
            }
            CommandResult::WorkspacesListed(Err(error)) => {
                self.abandon_workspace_move(&format!("Failed to list workspaces: {error}"));
            }
            CommandResult::WorkspaceMoved(Ok(response)) => self.on_workspace_moved(response.new_cwd),
            CommandResult::WorkspaceMoved(Err(error)) => {
                self.abandon_workspace_move(&format!("Workspace move failed: {error}"));
            }
            CommandResult::PromptSearchResults { query, result } => {
                if self.prompt_search.on_response(&query, result) {
                    self.effects.push(Effect::PromptSearchUpdated);
                }
            }
            CommandResult::GitReview(state) => {
                if self.git_review != GitReview::Closed {
                    self.git_review = GitReview::Open(state);
                    self.effects.push(Effect::GitReviewChanged);
                }
            }
            CommandResult::ElicitationWithdrawn(request) => {
                if let Some(index) = self.questions.iter().position(|p| p.request_id == request) {
                    self.questions.remove(index);
                    self.effects.push(Effect::ElicitationDismissed);
                }
            }
            CommandResult::ArtifactLoaded { id, result } => {
                let waiting: Vec<_> = self.artifact_loads.extract_if(.., |(waited, _)| *waited == id).collect();
                match result {
                    Ok(content) => {
                        for (_, origin) in waiting {
                            self.reply(origin, Reply::ArtifactLoaded(content.clone()));
                        }
                    }
                    Err(error) => tracing::warn!(%id, %error, "an artifact could not be shown"),
                }
            }
            CommandResult::Reply(origin, reply) => self.reply(origin, reply),
        }
    }

    fn reply(&mut self, origin: Option<RequestId>, mut reply: Reply) {
        match &mut reply {
            Reply::SessionsListed(sessions) => {
                sessions.retain(|session| session.session_id != *self.session_id());
            }
            Reply::AuthenticationCompleted { method_id, result: Err(error) } => {
                tracing::warn!("Provider authentication failed for {method_id}: {error}");
            }
            _ => {}
        }
        self.effects.push(Effect::Reply(origin, reply));
    }

    fn intent(&mut self, action: ViewAction) {
        self.effects.push(Effect::Dispatch(Command::View(action)));
    }

    fn dispatch(&mut self, command: AgentCommand) {
        self.effects.push(Effect::Dispatch(Command::Agent(command)));
    }

    fn dismiss_elicitation(&mut self) {
        if !self.questions.is_empty() {
            self.questions.clear();
            self.effects.push(Effect::ElicitationDismissed);
        }
    }

    fn reset_conversation(&mut self, session_id: acp::SessionId) {
        self.conversation.reset(session_id);
        self.ended_turn = None;
        self.foreground.take_prepared_prompt();
    }

    fn can_start_foreground_operation(&self) -> bool {
        self.foreground.is_idle() && !self.waiting_for_response()
    }

    fn set_auth_status(&mut self, auth_status: acp::AuthStatusResponse) {
        self.session.set_auth_status(auth_status);
        self.settings_changed(SessionSetting::AuthStatus);
    }

    fn settings_changed(&mut self, setting: SessionSetting) {
        self.effects.push(Effect::SessionSettingsChanged(setting));
    }

    fn end_turn(&mut self, end: TurnEnd) {
        self.ended_turn = self.ended_turn.max(Some(end));
    }

    fn announce_if_settled(&mut self) {
        if !self.waiting_for_response() && self.ended_turn.take() == Some(TurnEnd::Finished) {
            self.effects.push(Effect::TurnFinished);
        }
    }
}

impl ForegroundOperation {
    pub fn is_idle(&self) -> bool {
        matches!(self, Self::Idle)
    }

    pub(crate) fn take_prepared_prompt(&mut self) -> Option<(Option<RequestId>, Submission)> {
        match std::mem::take(self) {
            Self::PreparingPrompt(origin, submission) => Some((origin, submission)),
            other => {
                *self = other;
                None
            }
        }
    }
}

#[derive(Debug, PartialEq)]
enum GitReview {
    Closed,
    Opening,
    Open(Arc<ClientState>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum TurnEnd {
    Finished,
    Cancelled,
}
