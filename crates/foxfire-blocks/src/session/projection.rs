use crate::agent::{Activity, AgentState, Setting};
use crate::workspace::WorkspaceState;
use foxfire_acp::conversation::{
    Conversation, ConversationId, ConversationItemId, ConversationPatch, NoticeLevel, Revision,
};
use foxfire_core::command::Command;
use foxfire_core::elicitation::{ElicitationId, PendingElicitation};
use foxfire_core::session_core::{Effect, Input, Projection, SessionViewConfig};
use foxfire_core::session_model::{SessionModel, SessionSetting};
use std::path::PathBuf;

pub(super) fn config(state: Option<&AgentState>, workspace: &WorkspaceState) -> SessionViewConfig {
    let (id, name, settings) = match state {
        Some(state) => (state.session_id.as_str(), state.name.as_str(), state.settings.clone()),
        None => ("remote", "Remote agent", Vec::new()),
    };
    SessionViewConfig {
        session_id: id.to_owned().into(),
        model: SessionModel::remote(name.to_owned(), settings, super::summary(workspace)),
    }
}

pub(super) struct Presentation {
    cwd: PathBuf,
    settings: Vec<Setting>,
    patch: ConversationPatch,
    previous: Option<(ConversationId, Revision)>,
    notices: Vec<ConversationItemId>,
    completed_turns: Option<u64>,
}

impl Presentation {
    pub(super) fn new(config: &SessionViewConfig) -> Self {
        Self {
            patch: Conversation::new(config.session_id.clone()).into(),
            cwd: config.model.working_dir().to_owned(),
            settings: config.model.config_options().to_vec(),
            previous: None,
            notices: Vec::new(),
            completed_turns: None,
        }
    }

    pub(super) fn update(&mut self, state: &AgentState, conversation: &Conversation) -> Input {
        let mut effects = Vec::new();
        let switched = self.previous.is_none_or(|(id, _)| id != state.transcript);
        let metadata = switched || self.settings != state.settings;
        if switched {
            self.notices.clear();
            effects.push(Effect::SessionChanged);
        } else if metadata {
            effects.push(Effect::SessionSettingsChanged(SessionSetting::ConfigOptions));
        }

        let settings = metadata.then(|| {
            self.settings.clone_from(&state.settings);
            self.settings.clone()
        });
        self.patch.present(conversation.patch_since(self.previous), &self.notices, state.activity);
        self.previous = Some((conversation.id(), conversation.revision()));
        // The initial counter includes history; coalesced updates need just one refresh.
        if self.completed_turns.replace(state.completed_turns).is_some_and(|last| state.completed_turns > last) {
            effects.push(Effect::TurnFinished);
            effects.push(Effect::Dispatch(Command::ReadWorkspaceStatus { cwd: self.cwd.clone() }));
        }
        let questions = state
            .pending
            .iter()
            .map(|request| {
                PendingElicitation::projected(
                    ElicitationId(request.id),
                    request.session_id.clone(),
                    request.question.clone(),
                )
            })
            .collect();
        Input::Projection(Box::new(Projection {
            settings,
            conversation: self.patch.take_changes(),
            questions: Some(questions),
            effects,
        }))
    }

    pub(super) fn unavailable(&mut self, reason: &str, mut conversation: Conversation) -> Input {
        conversation.cancel_pending();
        self.patch.present(conversation.patch_since(self.previous), &self.notices, Activity::Idle);
        self.patch.notice(NoticeLevel::Error, format!("Agent unavailable: {reason}"));
        Input::Projection(Box::new(Projection {
            settings: None,
            conversation: self.patch.take_changes(),
            questions: Some(Vec::new()),
            effects: Vec::new(),
        }))
    }

    pub(super) fn notice(&mut self, level: NoticeLevel, text: &str) -> Input {
        self.notices.push(self.patch.notice(level, text.into()));
        Input::Projection(Box::new(Projection {
            settings: None,
            conversation: self.patch.take_changes(),
            questions: None,
            effects: Vec::new(),
        }))
    }
}
