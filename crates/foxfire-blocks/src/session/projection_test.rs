use super::*;
use crate::agent::TranscriptRevision;
use foxfire_core::session_core::SessionCore;

#[test]
fn projects_stable_slots_across_notices_and_seals_without_text_changes() {
    let (mut view, mut core, mut state) = fixture();
    state.activity = Activity::Thinking;
    let mut messages = vec![Message {
        protocol_id: Some("real".into()),
        open: true,
        content: MessageContent::Thought { text: "hello".into() },
    }];
    core.on_input(view.apply(&state, messages.iter().enumerate()));
    let first = core.conversation().items()[0].id();
    assert_eq!(core.conversation().activity(), Activity::Thinking);
    core.on_input(view.notice(NoticeLevel::Info, "local"));
    let revision = core.conversation().revision();
    messages[0].open = false;
    messages.push(Message {
        protocol_id: None,
        open: false,
        content: MessageContent::Tool {
            title: "spawn".into(),
            status: ToolState::Success,
            agents: vec![ChildTranscript {
                session: "child".into(),
                title: None,
                status: Some(ToolState::Failed),
                messages: messages.clone(),
            }],
        },
    });
    state.activity = Activity::Idle;
    core.on_input(view.apply(&state, messages.iter().enumerate()));
    let items = core.conversation().items();
    assert_eq!(core.conversation().changed_indices(revision), [0, 2]);
    assert_eq!(items[0].id(), first);
    assert_eq!(items[0].protocol_id(), Some("real"));
    assert!(!items[0].is_open());
    assert_eq!(items[1].text().as_deref(), Some("local"));
    let ConversationContent::Tool(tool) = items[2].content() else { panic!("missing tool") };
    assert_eq!(tool.sub_agents[0].status(), Some(ToolState::Failed));
    assert_eq!(tool.sub_agents[0].items()[0].protocol_id(), Some("real"));
    assert!(!core.take_effects().iter().any(|e| matches!(e, Effect::TurnFinished)));
    state.transcript = TranscriptId("replacement".into());
    core.on_input(view.apply(&state, std::iter::empty()));
    assert_eq!(core.conversation().items(), []);
}

#[test]
fn state_only_updates_preserve_items_and_unavailability_cancels_open_work() {
    let (mut view, mut core, mut state) = fixture();
    state.activity = Activity::Working;
    let messages = [Message {
        protocol_id: Some("tool-42".into()),
        open: true,
        content: MessageContent::Tool { title: "run".into(), status: ToolState::Running, agents: vec![] },
    }];
    core.on_input(view.apply(&state, messages.iter().enumerate()));
    let revision = core.conversation().revision();
    core.take_effects();
    state.activity = Activity::Compacting;
    state.settings.push(Setting {
        id: "toggle".into(),
        name: "Toggle".into(),
        value: SettingValue::Boolean(true),
        choices: vec![],
    });
    core.on_input(view.apply(&state, std::iter::empty()));
    assert_eq!(core.conversation().activity(), Activity::Compacting);
    assert_eq!(core.conversation().changed_indices(revision).len(), 0);
    assert_eq!(core.session().config_options().len(), 1);
    assert!(matches!(core.take_effects().as_slice(), [Effect::SessionSettingsChanged(SessionSetting::ConfigOptions)]));
    core.on_input(view.unavailable("offline"));
    assert!(!core.is_agent_busy());
    assert_eq!(core.conversation().items()[0].protocol_id(), Some("tool-42"));
    assert!(!core.conversation().items()[0].is_open());
    assert_eq!(core.conversation().items()[1].text().as_deref(), Some("Agent unavailable: offline"));
    assert!(core.take_effects().is_empty());
}

fn fixture() -> (Presentation, SessionCore, AgentState) {
    let state = AgentState {
        name: "Test".into(),
        session_id: "root".into(),
        activity: Activity::Idle,
        queued: 0,
        completed_turns: 4,
        transcript: TranscriptId("initial".into()),
        revision: TranscriptRevision::default(),
        pending: vec![],
        settings: vec![],
        listing_sessions: false,
        list_revision: 0,
        sessions: vec![],
    };
    let config = config(
        Some(&state),
        &WorkspaceState {
            workspace_id: "test".into(),
            display_dir: "/test".into(),
            git_ref: None,
            review_available: false,
        },
    );
    (Presentation::new(config.clone()), SessionCore::new(config), state)
}
