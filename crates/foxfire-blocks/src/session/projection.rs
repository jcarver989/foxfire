use crate::agent::{Activity, AgentState, Setting, SettingValue};
use crate::workspace::WorkspaceState;
use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v2::schema as acp;
use foxfire_acp::conversation::{
    Conversation, ConversationId, ConversationItemId, ConversationPatch, NoticeLevel, Revision,
};
use foxfire_core::command::Command;
use foxfire_core::elicitation::{ElicitationId, PendingElicitation};
use foxfire_core::session_core::{Effect, Input, Projection, SessionCoreConfig};
use foxfire_core::session_model::{SessionSetting, WorkspaceAccess};

pub(super) fn config(state: Option<&AgentState>, workspace: &WorkspaceState) -> SessionCoreConfig {
    SessionCoreConfig {
        initialize_response: initialize(state.map_or("Remote agent", |s| &s.name)),
        session_response: state.map_or_else(|| acp::NewSessionResponse::new("remote"), session),
        working_dir: workspace.display_dir.clone().into(),
        workspace_status: super::summary(workspace),
        workspace_access: WorkspaceAccess::Remote,
    }
}

fn initialize(name: &str) -> acp::InitializeResponse {
    acp::InitializeResponse::new(ProtocolVersion::V2, acp::Implementation::new(name.to_owned(), ""))
}

fn session(state: &AgentState) -> acp::NewSessionResponse {
    acp::NewSessionResponse::new(state.session_id.clone()).config_options(options(&state.settings))
}

fn options(settings: &[Setting]) -> Vec<acp::SessionConfigOption> {
    settings
        .iter()
        .map(|setting| {
            let id = setting.id.clone();
            let name = setting.name.clone();
            match &setting.value {
                SettingValue::Boolean(value) => acp::SessionConfigOption::boolean(id, name, *value),
                SettingValue::Selection(value) => {
                    let choices: Vec<_> = setting
                        .choices
                        .iter()
                        .map(|choice| {
                            acp::SessionConfigSelectOption::new(choice.id.clone(), choice.name.clone())
                                .description(choice.description.clone())
                        })
                        .collect();
                    acp::SessionConfigOption::select(id, name, value.clone(), choices)
                }
            }
        })
        .collect()
}

pub(super) struct Presentation {
    config: SessionCoreConfig,
    patch: ConversationPatch,
    previous: Option<(ConversationId, Revision)>,
    notices: Vec<ConversationItemId>,
    settings: Vec<Setting>,
    completed_turns: Option<u64>,
}

impl Presentation {
    pub(super) fn new(config: SessionCoreConfig) -> Self {
        Self {
            patch: Conversation::new(config.session_response.session_id.clone()).into(),
            config,
            previous: None,
            notices: Vec::new(),
            settings: Vec::new(),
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

        let config = metadata.then(|| {
            self.settings.clone_from(&state.settings);
            self.config.initialize_response = initialize(&state.name);
            self.config.session_response = session(state);
            self.config.clone()
        });
        self.patch.present(conversation.patch_since(self.previous), &self.notices, state.activity);
        self.previous = Some((conversation.id(), conversation.revision()));
        // The initial counter includes history; coalesced updates need just one refresh.
        if self.completed_turns.replace(state.completed_turns).is_some_and(|last| state.completed_turns > last) {
            effects.push(Effect::TurnFinished);
            effects.push(Effect::Dispatch(Command::ReadWorkspaceStatus { cwd: self.config.working_dir.clone() }));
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
        Projection::remote(config, self.patch.take_changes(), Some(questions), effects)
    }

    pub(super) fn unavailable(&mut self, reason: &str, mut conversation: Conversation) -> Input {
        conversation.cancel_pending();
        self.patch.present(conversation.patch_since(self.previous), &self.notices, Activity::Idle);
        self.patch.notice(NoticeLevel::Error, format!("Agent unavailable: {reason}"));
        Projection::remote(None, self.patch.take_changes(), Some(Vec::new()), Vec::new())
    }

    pub(super) fn notice(&mut self, level: NoticeLevel, text: &str) -> Input {
        self.notices.push(self.patch.notice(level, text.into()));
        Projection::remote(None, self.patch.take_changes(), None, Vec::new())
    }
}
