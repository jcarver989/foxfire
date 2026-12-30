use super::{CommandEntry, Effect, ForegroundOperation, Input, QueuedPrompt, SessionCore};
use crate::command::RequestId;
use crate::composer::submission::Submission;
use crate::elicitation::{ElicitationAnswer, ElicitationId, PendingElicitation};
use agent_client_protocol::v2::schema::{AuthStatusResponse, PromptSuggestion};
use clankerdiff_core::ReviewSubmission;
use foxfire_acp::aether::McpServerStatusEntry;
use foxfire_acp::config::LocalConfigOption;
use foxfire_acp::conversation::{Activity, Conversation, ConversationPatch};
use std::path::PathBuf;

/// An update from the shared agent and transcript streams.
#[derive(Default)]
pub struct Projection {
    pub snapshot: Option<Conversation>,
    pub edits: Vec<ConversationPatch>,
    pub settings: Option<Vec<LocalConfigOption>>,
    pub questions: Vec<PendingElicitation>,
    pub activity: Activity,
    pub effects: Vec<Effect>,
    pub unavailable: Option<String>,
}

/// Application-only state, delivered independently of shared settings and history.
pub struct NativeUpdate {
    cwd: PathBuf,
    auth_status: Option<AuthStatusResponse>,
    server_statuses: Vec<McpServerStatusEntry>,
    commands: Vec<CommandEntry>,
    suggestions: Vec<PromptSuggestion>,
    foreground: ForegroundOperation,
    queued: Option<Vec<QueuedPrompt>>,
    effects: Vec<Effect>,
}

/// Intents that need the original draft or a native application reply address.
#[derive(Debug, Clone)]
pub enum ViewAction {
    Submit(Option<RequestId>, Submission),
    Suggestion(Option<RequestId>, usize),
    Review(Option<RequestId>, ReviewSubmission),
    Answer(ElicitationId, ElicitationAnswer),
    Resync,
    CancelWorkspacePick,
}

impl SessionCore {
    /// Keep draft bodies, sign-in state, and native prompt suggestions off the shared stream.
    pub fn native_update(&self, previous_queue: &mut Vec<RequestId>, effects: Vec<Effect>) -> Input {
        let ids = self.queued_prompts.iter().map(|p| p.request_id);
        let queued = if ids.clone().eq(previous_queue.iter().copied()) {
            None
        } else {
            *previous_queue = ids.collect();
            Some(self.queued_prompts.clone())
        };
        Input::Native(Box::new(NativeUpdate {
            cwd: self.session.working_dir().to_owned(),
            auth_status: self.session.auth_status().cloned(),
            server_statuses: self.session.server_statuses().to_vec(),
            commands: self.available_commands.clone(),
            suggestions: self.prompt_suggestions.clone(),
            foreground: self.foreground.clone(),
            queued,
            effects,
        }))
    }

    pub(super) fn apply_native(&mut self, update: NativeUpdate) {
        self.view.get_or_insert_default();
        if update.cwd != self.session.working_dir() {
            self.session.set_working_dir(update.cwd);
        }
        if let Some(status) = update.auth_status {
            self.session.set_auth_status(status);
        }
        self.session.update_server_statuses(update.server_statuses);
        self.available_commands = update.commands;
        self.prompt_suggestions = update.suggestions;
        self.foreground = update.foreground;
        if let Some(queue) = update.queued {
            self.queued_prompts = queue;
        }
        self.effects.extend(update.effects);
    }

    pub(super) fn apply_projection(&mut self, update: Projection) {
        let view = self.view.get_or_insert_default();
        if update.snapshot.is_some_and(|snapshot| !view.install(&mut self.conversation, snapshot))
            || !update.edits.into_iter().all(|patch| view.apply(&mut self.conversation, patch))
        {
            self.intent(ViewAction::Resync);
        }
        if let Some(error) = update.unavailable {
            self.conversation.cancel_pending();
            self.report_error(&format!("Agent unavailable: {error}"));
        } else {
            self.conversation.set_activity(update.activity);
        }
        if let Some(settings) = update.settings {
            self.session.set_config_options(settings);
        }
        self.effects.extend(update.effects);
        let previous = self.questions.last().map(|q| q.id);
        self.questions = update.questions;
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
