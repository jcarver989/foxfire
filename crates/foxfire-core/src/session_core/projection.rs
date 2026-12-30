use super::{CommandEntry, Effect, ForegroundOperation, Input, QueuedPrompt, SessionCore, SessionCoreConfig};
use crate::command::RequestId;
use crate::composer::submission::Submission;
use crate::elicitation::{ElicitationAnswer, ElicitationId, PendingElicitation};
use crate::session_model::SessionModel;
use agent_client_protocol::v2::schema::PromptSuggestion;
use clankerdiff_core::ReviewSubmission;
use foxfire_acp::conversation::{ConversationId, ConversationPatch, NoticeLevel, Revision};

/// Presentation data for a session view. Responders and execution stay with the session owner.
pub struct Projection {
    session: Option<SessionModel>,
    conversation: ConversationPatch,
    commands: Vec<CommandEntry>,
    suggestions: Vec<PromptSuggestion>,
    foreground: ForegroundOperation,
    queued: Option<Vec<QueuedPrompt>>,
    questions: Option<Vec<PendingElicitation>>,
    effects: Vec<Effect>,
}

impl Projection {
    /// Project a remote read model without manufacturing native commands or queued drafts.
    /// Omitted metadata and questions leave the view's current values untouched.
    pub fn remote(
        config: Option<SessionCoreConfig>,
        conversation: ConversationPatch,
        questions: Option<Vec<PendingElicitation>>,
        effects: Vec<Effect>,
    ) -> Input {
        Input::Projection(Box::new(Self {
            session: config.map(SessionModel::from_config),
            conversation,
            commands: Vec::new(),
            suggestions: Vec::new(),
            foreground: ForegroundOperation::Idle,
            queued: Some(Vec::new()),
            questions,
            effects,
        }))
    }
}

/// Intents that need the original draft or a native application reply address.
#[derive(Debug, Clone)]
pub enum ViewAction {
    Submit(Option<RequestId>, Submission),
    Suggestion(Option<RequestId>, usize),
    Review(Option<RequestId>, ReviewSubmission),
    Answer(ElicitationId, ElicitationAnswer),
    Notice(NoticeLevel, String),
    CancelWorkspacePick,
}

/// Per-view delivery cursor. Avoid copying queued media on each streamed token.
#[derive(Default)]
pub struct ProjectionCursor {
    conversation: Option<(ConversationId, Revision)>,
    queue: Vec<RequestId>,
}

impl SessionCore {
    /// Only copy transcript items changed since the previous delivery to this view.
    pub fn project(&self, previous: &mut ProjectionCursor, effects: Vec<Effect>) -> Input {
        let conversation = self.conversation.patch_since(previous.conversation);
        previous.conversation = Some((self.conversation.id(), self.conversation.revision()));
        let ids = self.queued_prompts.iter().map(|p| p.request_id);
        let queued = if ids.clone().eq(previous.queue.iter().copied()) {
            None
        } else {
            previous.queue = ids.collect();
            Some(self.queued_prompts.clone())
        };
        Input::Projection(Box::new(Projection {
            session: Some(self.session.clone()),
            conversation,
            commands: self.available_commands.clone(),
            suggestions: self.prompt_suggestions.clone(),
            foreground: self.foreground.clone(),
            queued,
            questions: Some(self.questions.iter().map(PendingElicitation::for_view).collect()),
            effects,
        }))
    }

    pub(super) fn apply_projection(&mut self, update: Projection) {
        if !self.conversation.apply_patch(update.conversation) {
            return;
        }
        self.projected = true;
        if let Some(mut session) = update.session {
            session.set_workspace_status(self.session.workspace_status().clone());
            self.session = session;
        }
        self.available_commands = update.commands;
        self.prompt_suggestions = update.suggestions;
        self.foreground = update.foreground;
        if let Some(queue) = update.queued {
            self.queued_prompts = queue;
        }
        let previous = self.questions.last().map(|q| q.id);
        if let Some(questions) = update.questions {
            self.questions = questions;
        }
        self.effects.extend(
            update
                .effects
                .into_iter()
                .filter(|e| !matches!(e, Effect::ElicitationRequested | Effect::ElicitationDismissed)),
        );
        let current = self.questions.last().map(|q| q.id);
        if previous != current {
            self.effects.push(if current.is_some() {
                Effect::ElicitationRequested
            } else {
                Effect::ElicitationDismissed
            });
        }
    }
}
