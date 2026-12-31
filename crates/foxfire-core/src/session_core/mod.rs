mod agent;
mod view;

pub use agent::{AgentInput, AgentSession};
pub use view::{Intent, NativeUpdate, Projection, SessionView, SubmissionSource, ViewInput};

use crate::command::{Reply, RequestId};
use crate::composer::submission::Submission;
use crate::elicitation::{Elicitation, ElicitationId, PendingElicitation};
use crate::session_model::{SessionModel, SessionSetting, WorkspaceAccess, WorkspaceStatus};
use agent_client_protocol::v2::schema as acp;
use foxfire_acp::TurnOutcome;
use foxfire_acp::aether::WorkspaceEntry;
use foxfire_acp::conversation::Conversation;
pub use foxfire_acp::prompt::{CommandEntry, ComposerControls, QueuedPromptPreview, SuggestedPrompt};
use std::mem;
use std::path::PathBuf;
use std::sync::Arc;

/// What the agent's owner and every view of it know about a session.
pub struct SessionState {
    session: SessionModel,
    conversation: Conversation,
    controls: Arc<ComposerControls>,
    foreground: ForegroundOperation,
    queued_prompts: Vec<QueuedPrompt>,
    questions: Vec<PendingElicitation>,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedPrompt {
    pub request_id: RequestId,
    pub origin: Option<RequestId>,
    pub idempotency_key: acp::IdempotencyKey,
    pub submission: Submission,
}

/// What a front end reacts to. Only a [`SessionView`] asks for an [`Intent`] to be dispatched.
#[derive(Debug)]
pub enum Effect {
    Dispatch(Intent),
    ElicitationRequested,
    ElicitationDismissed,
    TurnFinished,
    /// The agent stopped working, even if it was cancelled, failed or has more prompts waiting.
    TurnEnded(TurnOutcome),
    /// The agent took a prompt, or never will.
    PromptSettled {
        idempotency_key: acp::IdempotencyKey,
        accepted: bool,
    },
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

impl SessionState {
    fn new(SessionViewConfig { session_id, model }: SessionViewConfig) -> Self {
        Self {
            session: model,
            conversation: Conversation::new(session_id),
            controls: Arc::default(),
            foreground: ForegroundOperation::Idle,
            queued_prompts: Vec::new(),
            questions: Vec::new(),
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

    pub fn controls(&self) -> &Arc<ComposerControls> {
        &self.controls
    }

    fn controls_mut(&mut self) -> &mut ComposerControls {
        Arc::make_mut(&mut self.controls)
    }

    pub fn available_commands(&self) -> &[CommandEntry] {
        &self.controls.commands
    }

    pub fn prompt_suggestions(&self) -> &[SuggestedPrompt] {
        &self.controls.suggestions
    }

    pub fn foreground(&self) -> &ForegroundOperation {
        &self.foreground
    }

    /// Full drafts, available only to the owner and its embedded view.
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

    pub fn waiting_for_response(&self) -> bool {
        self.conversation.is_running() || !self.controls.queued.is_empty() || !self.queued_prompts.is_empty()
    }

    pub fn is_agent_busy(&self) -> bool {
        self.waiting_for_response() || self.conversation.any_running()
    }

    /// Why switching sessions has to wait, if it does.
    fn refusal(&self, action: &str) -> Option<String> {
        let busy = !self.foreground.is_idle() || self.waiting_for_response();
        busy.then(|| format!("Cannot {action} while a prompt or session transition is in progress"))
    }

    fn take_question(&mut self, id: ElicitationId) -> Option<PendingElicitation> {
        let index = self.questions.iter().position(|question| question.id == id)?;
        Some(self.questions.remove(index))
    }

    /// Shows a selection before the agent confirms it.
    fn select_config_value(&mut self, request: &acp::SetSessionConfigOptionRequest) -> bool {
        matches!(&request.value, acp::SessionConfigOptionValue::Id { value }
            if self.session.update_config_option_value(&request.config_id.0, &value.0))
    }
}

impl ForegroundOperation {
    pub fn is_idle(&self) -> bool {
        matches!(self, Self::Idle)
    }

    fn take_prepared_prompt(&mut self) -> Option<(Option<RequestId>, Submission)> {
        match mem::take(self) {
            Self::PreparingPrompt(origin, submission) => Some((origin, submission)),
            other => {
                *self = other;
                None
            }
        }
    }
}

fn suggestion_label(suggestion: &acp::PromptSuggestion) -> String {
    let parts = suggestion.prompt.iter().filter_map(|block| match block {
        acp::ContentBlock::Text(text) => Some(text.text.trim()),
        acp::ContentBlock::ResourceLink(link) => Some(link.name.as_str()),
        _ => None,
    });
    parts.filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ")
}
