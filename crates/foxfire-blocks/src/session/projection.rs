use crate::agent::{
    Activity, AgentState, ChildTranscript, Message, MessageContent, Setting, SettingValue, ToolState, TranscriptId,
    TranscriptSync,
};
use crate::workspace::WorkspaceState;
use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v2::schema as acp;
use foxfire_acp::conversation::{
    ConversationContent, ConversationItemId, ConversationPatch, ItemState, Notice, NoticeLevel, SubAgent, ToolCall,
};
use foxfire_core::command::Command;
use foxfire_core::elicitation::{ElicitationId, PendingElicitation};
use foxfire_core::session_core::{Effect, Input, Projection, SessionCoreConfig};
use foxfire_core::session_model::{SessionSetting, WorkspaceAccess};

#[cfg(test)]
#[path = "projection_test.rs"]
mod tests;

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
    transcript: Option<TranscriptId>,
    // Local notices occupy view slots but have no transcript index.
    messages: Vec<(ConversationItemId, Option<Message>)>,
    settings: Vec<Setting>,
    completed_turns: Option<u64>,
}

impl Presentation {
    pub(super) fn new(config: SessionCoreConfig) -> Self {
        Self {
            patch: ConversationPatch::new(config.session_response.session_id.clone()),
            config,
            transcript: None,
            messages: Vec::new(),
            settings: Vec::new(),
            completed_turns: None,
        }
    }

    pub(super) fn update(&mut self, state: &AgentState, transcript: &mut TranscriptSync) -> Input {
        if transcript.transcript() != &state.transcript {
            return Projection::remote(None, self.patch.take_changes(), None, Vec::new());
        }
        self.apply(state, transcript.take_changes())
    }

    fn apply<'a>(&mut self, state: &AgentState, changes: impl Iterator<Item = (usize, &'a Message)>) -> Input {
        let mut effects = Vec::new();
        let switched = self.transcript.as_ref() != Some(&state.transcript);
        let metadata = switched || self.settings != state.settings;
        if switched {
            self.patch = ConversationPatch::new(state.session_id.clone());
            self.transcript = Some(state.transcript.clone());
            self.messages.clear();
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
        for (index, message) in changes {
            let slot = self.messages.get(index).map(|(id, _)| *id);
            let id = set_message(&mut self.patch, slot, index, message);
            let open = message.open.then(|| message.clone());
            if let Some(previous) = self.messages.get_mut(index) {
                previous.1 = open;
            } else {
                self.messages.push((id, open));
            }
        }
        self.patch.set_activity(state.activity);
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

    pub(super) fn unavailable(&mut self, reason: &str) -> Input {
        self.patch.set_activity(Activity::Idle);
        for (index, (id, message)) in self.messages.iter_mut().enumerate() {
            if let Some(mut message) = message.take() {
                cancel(&mut message);
                set_message(&mut self.patch, Some(*id), index, &message);
            }
        }
        self.append_notice(NoticeLevel::Error, &format!("Agent unavailable: {reason}"));
        Projection::remote(None, self.patch.take_changes(), Some(Vec::new()), Vec::new())
    }

    pub(super) fn notice(&mut self, level: NoticeLevel, text: &str) -> Input {
        self.append_notice(level, text);
        Projection::remote(None, self.patch.take_changes(), None, Vec::new())
    }

    fn append_notice(&mut self, level: NoticeLevel, text: &str) {
        self.patch.set_item(
            None,
            None,
            ItemState::Sealed,
            ConversationContent::Notice(Notice { level, text: text.into() }),
        );
    }
}

fn cancel(message: &mut Message) {
    message.open = false;
    if let MessageContent::Tool { status, agents, .. } = &mut message.content {
        if *status == ToolState::Running {
            *status = ToolState::Cancelled;
        }
        for child in agents {
            if child.status == Some(ToolState::Running) {
                child.status = Some(ToolState::Cancelled);
            }
            for message in &mut child.messages {
                cancel(message);
            }
        }
    }
}

fn set_message(
    patch: &mut ConversationPatch,
    slot: Option<ConversationItemId>,
    index: usize,
    message: &Message,
) -> ConversationItemId {
    let mut id = message.protocol_id.clone();
    let state = if message.open { ItemState::Open } else { ItemState::Sealed };
    let content = match &message.content {
        MessageContent::User { text } => ConversationContent::User(vec![text.clone().into()]),
        MessageContent::Assistant { text } => ConversationContent::Assistant(vec![text.clone().into()]),
        MessageContent::Thought { text } => ConversationContent::Thought(vec![text.clone().into()]),
        MessageContent::Notice { text, error } => ConversationContent::Notice(Notice {
            level: if *error { NoticeLevel::Error } else { NoticeLevel::Info },
            text: text.clone(),
        }),
        MessageContent::Tool { title, status, agents } => ConversationContent::Tool(ToolCall::projected(
            id.take().unwrap_or_else(|| index.to_string()),
            title.clone(),
            *status,
            agents.iter().map(child_agent).collect(),
        )),
        MessageContent::Artifacts { items } => ConversationContent::Artifact((**items).clone()),
    };
    patch.set_item(slot, id.map(Into::into), state, content)
}

fn child_agent(child: &ChildTranscript) -> SubAgent {
    let mut snapshot = ConversationPatch::new(child.session.clone());
    for (index, message) in child.messages.iter().enumerate() {
        set_message(&mut snapshot, None, index, message);
    }
    SubAgent::projected(child.title.clone(), child.status, snapshot)
}
