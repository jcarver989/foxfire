use super::{
    CommandEntry, Effect, ForegroundOperation, QueuedPrompt, SessionState, SessionViewConfig, SuggestedPrompt,
};
use crate::command::{GitReviewCommand, Reply, RequestId, ReviewSource};
use crate::composer::file_listing::FileListing;
use crate::composer::prompt_search::PromptSearchState;
use crate::composer::submission::Submission;
use crate::elicitation::{ElicitationAnswer, ElicitationId, PendingElicitation};
use crate::session_model::{SessionSetting, WorkspaceAccess, WorkspaceStatus};
use agent_client_protocol::v2::schema::{AuthStatusResponse, Meta, SessionId, SetSessionConfigOptionRequest};
use clankerdiff_client::{ClientState, DiffReviewEvent};
use foxfire_acp::aether::{McpServerStatusEntry, PromptSearchParams, PromptSearchResponse, WorkspaceMoveTarget};
use foxfire_acp::artifact::comment::ResolveCommentParams;
use foxfire_acp::artifact::{ArtifactContent, ArtifactId};
use foxfire_acp::client::LoadError;
use foxfire_acp::client::{AcpClientError, AcpEvent};
use foxfire_acp::config::LocalConfigOption;
use foxfire_acp::conversation::{Activity, Conversation, ConversationPatch, NoticeLevel, ViewCursor};
use std::mem;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// One front end's view of a session it does not own. It asks for changes with an [`Intent`].
pub struct SessionView {
    state: SessionState,
    cursor: ViewCursor,
    git_review: GitReview,
    workspace_files: Option<FileListing>,
    artifact_loads: Vec<(ArtifactId, Option<RequestId>)>,
    prompt_search: PromptSearchState,
    prompt_meta: Option<Meta>,
    effects: Vec<Effect>,
}

/// Something a view asks of the session's owner, its workspace or its review.
#[derive(Debug, Clone)]
pub enum Intent {
    Submit(Option<RequestId>, Submission),
    /// Sends the suggestion with this ID. The submission labels it, for a view to show or restore.
    Suggestion(Option<RequestId>, u64, Submission),
    /// Sends a review's formatted feedback as a prompt.
    Review(Option<RequestId>, Submission),
    Answer(ElicitationId, ElicitationAnswer),
    Cancel,
    NewSession,
    ListSessions,
    PreviewSession(SessionId),
    ResumeSession {
        session_id: SessionId,
        cwd: PathBuf,
    },
    SetConfigOption(SetSessionConfigOptionRequest),
    Authenticate(String),
    AuthenticateMcpServer(String),
    FetchAuthStatus,
    SearchPrompts(PromptSearchParams),
    ListWorkspaces,
    MoveWorkspace(WorkspaceMoveTarget),
    CancelWorkspacePick,
    /// Reads the status of the working directory the view shows.
    RefreshWorkspace {
        cwd: PathBuf,
    },
    ResolveComment(ResolveCommentParams),
    LoadArtifact(ArtifactId),
    GitReview(GitReviewCommand),
    Resync,
}

pub enum ViewInput {
    Projection(Box<Projection>),
    Native(Box<NativeUpdate>),
    WorkspaceFiles(FileListing),
    WorkspaceStatus { cwd: PathBuf, status: WorkspaceStatus },
    GitReview(Arc<ClientState>),
    PromptSearch { query: String, result: Result<PromptSearchResponse, AcpClientError> },
    ArtifactLoaded { id: ArtifactId, result: Result<ArtifactContent, LoadError> },
    Reply(Option<RequestId>, Reply),
    Failed(String),
    ConnectionClosed,
}

/// An update from the shared agent and transcript streams.
#[derive(Default)]
pub struct Projection {
    pub snapshot: Option<Conversation>,
    pub edits: Vec<ConversationPatch>,
    pub settings: Option<Vec<LocalConfigOption>>,
    pub commands: Option<Vec<CommandEntry>>,
    pub suggestions: Option<Vec<SuggestedPrompt>>,
    pub queued: Option<Vec<QueuedPrompt>>,
    pub questions: Vec<PendingElicitation>,
    pub activity: Activity,
    pub effects: Vec<Effect>,
    pub unavailable: Option<String>,
}

/// Application-only state, delivered independently of shared settings and history.
pub struct NativeUpdate {
    pub(super) cwd: PathBuf,
    /// The status of a directory the session moved to, once it has been read.
    pub(super) workspace_status: Option<WorkspaceStatus>,
    pub(super) auth_status: Option<AuthStatusResponse>,
    pub(super) server_statuses: Vec<McpServerStatusEntry>,
    pub(super) foreground: ForegroundOperation,
    pub(super) queued: Option<Vec<QueuedPrompt>>,
    pub(super) effects: Vec<Effect>,
}

#[derive(Debug, PartialEq)]
enum GitReview {
    Closed,
    Opening,
    Open(Arc<ClientState>),
}

impl Deref for SessionView {
    type Target = SessionState;

    fn deref(&self) -> &SessionState {
        &self.state
    }
}

impl SessionView {
    pub fn new(config: impl Into<SessionViewConfig>) -> Self {
        Self {
            state: SessionState::new(config.into()),
            cursor: ViewCursor::default(),
            git_review: GitReview::Closed,
            workspace_files: None,
            artifact_loads: Vec::new(),
            prompt_search: PromptSearchState::default(),
            prompt_meta: None,
            effects: Vec::new(),
        }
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

    pub fn prompt_search(&self) -> &PromptSearchState {
        &self.prompt_search
    }

    /// Metadata for every prompt this view sends that has none of its own, such as who wrote it.
    pub fn set_prompt_meta(&mut self, meta: Option<Meta>) {
        self.prompt_meta = meta;
    }

    pub fn take_effects(&mut self) -> Vec<Effect> {
        mem::take(&mut self.effects)
    }

    pub fn on_input(&mut self, input: ViewInput) {
        match input {
            ViewInput::Projection(update) => self.apply_projection(*update),
            ViewInput::Native(update) => self.apply_native(*update),
            ViewInput::WorkspaceFiles(files) => {
                self.workspace_files = Some(files);
                self.effects.push(Effect::WorkspaceFilesChanged);
            }
            ViewInput::WorkspaceStatus { cwd, status } => {
                if self.state.session.working_dir() == cwd {
                    self.state.session.set_workspace_status(status);
                }
            }
            ViewInput::GitReview(state) => {
                if self.git_review != GitReview::Closed {
                    self.git_review = GitReview::Open(state);
                    self.effects.push(Effect::GitReviewChanged);
                }
            }
            ViewInput::PromptSearch { query, result } => {
                if self.prompt_search.on_response(&query, result) {
                    self.effects.push(Effect::PromptSearchUpdated);
                }
            }
            ViewInput::ArtifactLoaded { id, result } => {
                let waiting: Vec<_> = self.artifact_loads.extract_if(.., |(waited, _)| *waited == id).collect();
                match result {
                    Ok(content) => self.effects.extend(
                        waiting
                            .into_iter()
                            .map(|(_, origin)| Effect::Reply(origin, Reply::ArtifactLoaded(content.clone()))),
                    ),
                    Err(error) => tracing::warn!(%id, %error, "an artifact could not be shown"),
                }
            }
            ViewInput::Reply(origin, reply) => self.effects.push(Effect::Reply(origin, reply)),
            ViewInput::Failed(error) => self.report_error(&error),
            ViewInput::ConnectionClosed => {
                self.state.conversation.apply_event(&AcpEvent::ConnectionClosed);
                self.state.foreground = ForegroundOperation::Idle;
                self.dismiss_questions();
                self.git_review = GitReview::Closed;
                self.effects.push(Effect::ConnectionClosed);
            }
        }
    }

    pub fn submit(&mut self, origin: Option<RequestId>, submission: Submission) {
        if self.state.foreground.is_idle() {
            let submission = self.with_meta(submission);
            self.dispatch(Intent::Submit(origin, submission));
        } else {
            self.effects.push(Effect::Reply(origin, Reply::SubmissionRestored(submission)));
        }
    }

    pub fn send_suggestion(&mut self, origin: Option<RequestId>, index: usize) {
        if let Some(SuggestedPrompt { id, label }) = self.state.prompt_suggestions.get(index) {
            let (id, submission) = (*id, self.with_meta(label.as_str().into()));
            self.dispatch(Intent::Suggestion(origin, id, submission));
        }
    }

    pub fn search_prompts(&mut self, query: &str) {
        if self.prompt_search.set_query(query) {
            self.dispatch(Intent::SearchPrompts(PromptSearchParams { query: query.to_owned(), limit: None }));
        } else {
            self.effects.push(Effect::PromptSearchUpdated);
        }
    }

    pub fn cancel(&mut self) {
        self.dismiss_questions();
        if self.state.waiting_for_response() {
            self.dispatch(Intent::Cancel);
        }
    }

    pub fn answer_elicitation(&mut self, id: ElicitationId, answer: ElicitationAnswer) {
        if self.state.take_question(id).is_some() {
            self.dispatch(Intent::Answer(id, answer));
            if !self.state.questions.is_empty() {
                self.effects.push(Effect::ElicitationRequested);
            }
        }
    }

    pub fn set_config_option(&mut self, request: SetSessionConfigOptionRequest) {
        if &request.session_id != self.session_id() {
            return;
        }
        if self.state.select_config_value(&request) {
            self.effects.push(Effect::SessionSettingsChanged(SessionSetting::ConfigOptions));
        }
        self.dispatch(Intent::SetConfigOption(request));
    }

    pub fn authenticate(&mut self, method_id: String) {
        self.dispatch(Intent::Authenticate(method_id));
    }

    pub fn refresh_auth_status(&mut self) {
        if self.state.session.supports_auth_status() {
            self.dispatch(Intent::FetchAuthStatus);
        }
    }

    pub fn authenticate_mcp_server(&mut self, server_name: String) {
        self.dispatch(Intent::AuthenticateMcpServer(server_name));
    }

    pub fn new_session(&mut self) {
        self.switch("clear", Intent::NewSession);
    }

    pub fn list_sessions(&mut self) {
        self.dispatch(Intent::ListSessions);
    }

    pub fn preview_session(&mut self, session_id: SessionId) {
        self.dispatch(Intent::PreviewSession(session_id));
    }

    pub fn resume_session(&mut self, session_id: &SessionId, cwd: &Path) {
        self.switch("resume", Intent::ResumeSession { session_id: session_id.clone(), cwd: cwd.to_owned() });
    }

    pub fn begin_workspace_move(&mut self) {
        if self.switch("move workspace", Intent::ListWorkspaces) {
            self.state.foreground = ForegroundOperation::ListingWorkspaces;
        }
    }

    pub fn move_workspace(&mut self, target: WorkspaceMoveTarget) {
        self.state.foreground = ForegroundOperation::MovingWorkspace;
        self.dispatch(Intent::MoveWorkspace(target));
    }

    pub fn cancel_workspace_pick(&mut self) {
        if matches!(self.state.foreground, ForegroundOperation::PickingWorkspace) {
            self.state.foreground = ForegroundOperation::Idle;
            self.dispatch(Intent::CancelWorkspacePick);
        }
    }

    pub fn refresh_workspace_status(&mut self) {
        self.dispatch(Intent::RefreshWorkspace { cwd: self.state.session.working_dir().to_owned() });
    }

    /// Only review-backed workspaces need to open a review to browse files.
    pub fn ensure_files(&mut self) {
        if self.workspace_files.is_none() {
            self.ensure_git_review();
        }
    }

    pub fn open_git_review(&mut self) {
        let source = if self.state.session.workspace_access() == WorkspaceAccess::Local {
            ReviewSource::Workspace
        } else {
            ReviewSource::Unavailable("no review endpoint configured for this remote workspace".to_owned())
        };
        self.git_review = GitReview::Opening;
        self.dispatch(Intent::GitReview(GitReviewCommand::Open(source)));
    }

    pub fn ensure_git_review(&mut self) {
        if self.git_review == GitReview::Closed {
            self.open_git_review();
        }
    }

    pub fn send_review_event(&mut self, origin: Option<RequestId>, event: DiffReviewEvent) {
        if let DiffReviewEvent::SubmitReview(submission) = event {
            if self.state.foreground.is_idle() {
                let submission = self.with_meta(submission.formatted.as_str().into());
                self.dispatch(Intent::Review(origin, submission));
            } else {
                self.notify("Cannot submit review while a prompt or session transition is in progress");
            }
        } else if self.git_review != GitReview::Closed {
            self.dispatch(Intent::GitReview(GitReviewCommand::Event(origin, event)));
        }
    }

    pub fn close_git_review(&mut self) {
        if mem::replace(&mut self.git_review, GitReview::Closed) != GitReview::Closed {
            self.dispatch(Intent::GitReview(GitReviewCommand::Close));
        }
    }

    pub fn load_artifact(&mut self, origin: Option<RequestId>, id: ArtifactId) {
        self.artifact_loads.push((id, origin));
        self.dispatch(Intent::LoadArtifact(id));
    }

    /// Marks a comment's thread done, or reopens it.
    pub fn resolve_comment(&mut self, params: ResolveCommentParams) {
        if &params.session_id == self.session_id() {
            self.dispatch(Intent::ResolveComment(params));
        }
    }

    pub fn notify(&mut self, message: &str) {
        self.cursor.notice(&mut self.state.conversation, NoticeLevel::Info, message);
    }

    pub fn report_error(&mut self, message: &str) {
        self.cursor.notice(&mut self.state.conversation, NoticeLevel::Error, message);
    }

    fn switch(&mut self, action: &str, intent: Intent) -> bool {
        let refusal = self.state.refusal(action);
        match &refusal {
            Some(refusal) => self.notify(refusal),
            None => self.dispatch(intent),
        }
        refusal.is_none()
    }

    fn with_meta(&self, submission: Submission) -> Submission {
        Submission { meta: submission.meta.or_else(|| self.prompt_meta.clone()), ..submission }
    }

    fn dispatch(&mut self, intent: Intent) {
        self.effects.push(Effect::Dispatch(intent));
    }

    fn dismiss_questions(&mut self) {
        if !self.state.questions.is_empty() {
            self.state.questions.clear();
            self.effects.push(Effect::ElicitationDismissed);
        }
    }

    fn apply_native(&mut self, update: NativeUpdate) {
        let state = &mut self.state;
        if update.cwd != state.session.working_dir() {
            state.session.set_working_dir(update.cwd);
        }
        if let Some(status) = update.workspace_status {
            state.session.set_workspace_status(status);
        }
        if let Some(status) = update.auth_status {
            state.session.set_auth_status(status);
        }
        state.session.update_server_statuses(update.server_statuses);
        state.foreground = update.foreground;
        if let Some(queue) = update.queued {
            state.queued_prompts = queue;
        }
        self.effects.extend(update.effects);
    }

    fn apply_projection(&mut self, update: Projection) {
        let conversation = &mut self.state.conversation;
        if update.snapshot.is_some_and(|snapshot| !self.cursor.install(conversation, snapshot))
            || !update.edits.into_iter().all(|patch| self.cursor.apply(conversation, patch))
        {
            self.dispatch(Intent::Resync);
        }
        if let Some(error) = update.unavailable {
            self.state.conversation.cancel_pending();
            self.state.queued_prompts.clear();
            self.report_error(&format!("Agent unavailable: {error}"));
        } else {
            self.state.conversation.set_activity(update.activity);
        }
        if let Some(settings) = update.settings {
            self.state.session.set_config_options(settings);
        }
        let state = &mut self.state;
        if let Some(commands) = update.commands {
            state.available_commands = commands;
        }
        if let Some(suggestions) = update.suggestions {
            state.prompt_suggestions = suggestions;
        }
        if let Some(queued) = update.queued {
            state.queued_prompts = queued;
        }
        let turn_finished = update.effects.iter().any(|effect| matches!(effect, Effect::TurnFinished));
        self.effects.extend(update.effects);
        if turn_finished {
            self.refresh_workspace_status();
        }
        let previous = self.elicitation().map(|(id, _)| id);
        self.state.questions = update.questions;
        let current = self.elicitation().map(|(id, _)| id);
        if previous != current {
            self.effects.push(if current.is_some() {
                Effect::ElicitationRequested
            } else {
                Effect::ElicitationDismissed
            });
        }
    }
}
