use crate::support::notices;
use agent_client_protocol::v2::schema as acp;
use foxfire_acp::conversation::{Conversation, NoticeLevel};
use foxfire_acp::testing::{message_chunk, model_select, on_session, pricing_content, texts};
use foxfire_core::command::{GitReviewCommand, Reply, RequestId, ReviewSource};
use foxfire_core::elicitation::{Elicitation, ElicitationId, PendingElicitation};
use foxfire_core::session_core::{Effect, Intent, Projection, SessionView, ViewInput};
use foxfire_core::session_model::SessionSetting;
use foxfire_core::testing::SessionCoreConfigBuilder;
use std::path::Path;

#[test]
fn a_view_recovers_missing_edits_without_replaying_local_notices() {
    let mut view = core();
    let mut host = Conversation::new("shared");
    let snapshot = |host: &Conversation| {
        ViewInput::Projection(Box::new(Projection { snapshot: Some(host.clone()), ..Projection::default() }))
    };
    view.on_input(snapshot(&host));
    view.notify("local");
    assert!(view.take_effects().is_empty());
    host.apply_event(&on_session("shared", message_chunk("reply", "one")));
    let base = (host.id(), host.revision());
    host.apply_event(&on_session("shared", message_chunk("reply", " two")));
    view.on_input(ViewInput::Projection(Box::new(Projection {
        edits: vec![host.patch_since(Some(base))],
        ..Projection::default()
    })));
    assert!(matches!(view.take_effects().as_slice(), [Effect::Dispatch(Intent::Resync)]));
    assert_eq!(texts(view.conversation()), ["local"]);
    view.on_input(snapshot(&host));
    view.on_input(snapshot(&host));
    assert_eq!(texts(view.conversation()), ["local", "one two"]);
    assert!(view.take_effects().is_empty());
}

#[test]
fn a_loaded_artifact_is_handed_to_whoever_asked_for_it_and_not_kept() {
    let mut core = SessionView::new(SessionCoreConfigBuilder::new().build());
    let page = pricing_content(1);
    let caller = RequestId::next();
    core.load_artifact(Some(caller), page.id());
    assert!(matches!(
        &core.take_effects()[..],
        [Effect::Dispatch(Intent::LoadArtifact(id))] if *id == page.id()
    ));

    core.on_input(ViewInput::ArtifactLoaded { id: page.id(), result: Ok(page.clone()) });
    assert!(matches!(
        &core.take_effects()[..],
        [Effect::Reply(origin, Reply::ArtifactLoaded(loaded))] if *origin == Some(caller) && *loaded == page
    ));
    core.on_input(ViewInput::ArtifactLoaded { id: page.id(), result: Ok(page) });
    assert!(core.take_effects().is_empty());
    assert_eq!(core.conversation().items(), []);
}

#[test]
fn a_git_review_only_reads_a_shared_working_tree() {
    let shared = review_source(&SessionCoreConfigBuilder::new().working_dir("/repo"));
    let remote = review_source(&SessionCoreConfigBuilder::new().remote_workspace());

    assert!(matches!(shared, Some(ReviewSource::Workspace)));
    assert!(matches!(remote, Some(ReviewSource::Unavailable(_))));
}

#[test]
fn a_stale_acp_request_cannot_change_the_current_agent_session() {
    let mut core = SessionView::new(SessionCoreConfigBuilder::new().config_options(vec![model("slow")]).build());
    core.set_config_option(acp::SetSessionConfigOptionRequest::new("previous", "model", "fast"));
    assert_eq!(core.session().config_options()[0].current_value(), Some("slow"));
    assert!(core.take_effects().is_empty());
}

#[test]
fn selecting_a_value_announces_the_new_setting_before_asking_the_agent_to_apply_it() {
    let mut core = SessionView::new(SessionCoreConfigBuilder::new().config_options(vec![model("slow")]).build());

    core.set_config_option(acp::SetSessionConfigOptionRequest::new(core.session_id().clone(), "model", "fast"));

    assert!(matches!(
        core.take_effects()[..],
        [Effect::SessionSettingsChanged(SessionSetting::ConfigOptions), Effect::Dispatch(Intent::SetConfigOption(_))]
    ));
    assert_eq!(core.session().config_options()[0].current_value(), Some("fast"));
}

#[test]
fn an_agent_without_auth_status_is_not_asked_for_it() {
    let mut core = core();

    core.refresh_auth_status();

    assert!(core.take_effects().is_empty());
    assert_eq!(core.session().auth_status(), None);
}

#[test]
fn losing_the_connection_ends_a_workspace_move_and_withdraws_the_question() {
    let mut core = core();
    let question = Elicitation::Url { source: "Agent".into(), message: "Sign in".into(), url: "https://x.test".into() };
    let questions = vec![PendingElicitation::projected(ElicitationId::next(), None, question)];
    core.on_input(ViewInput::Projection(Box::new(Projection { questions, ..Projection::default() })));
    core.begin_workspace_move();
    core.take_effects();

    core.on_input(ViewInput::ConnectionClosed);

    assert!(core.foreground().is_idle());
    assert!(core.elicitation().is_none());
    assert!(matches!(core.take_effects()[..], [Effect::ElicitationDismissed, Effect::ConnectionClosed]));
}

#[test]
fn a_view_asks_for_nothing_new_while_the_session_changes() {
    let mut core = core();
    core.begin_workspace_move();
    assert!(matches!(core.take_effects()[..], [Effect::Dispatch(Intent::ListWorkspaces)]));

    core.new_session();
    core.resume_session(&"saved".into(), Path::new("/saved"));
    core.begin_workspace_move();
    core.submit(None, "too early".into());

    assert!(matches!(&core.take_effects()[..], [Effect::Reply(None, Reply::SubmissionRestored(_))]));
    let refused = ["clear", "resume", "move workspace"]
        .map(|action| format!("Cannot {action} while a prompt or session transition is in progress"));
    assert_eq!(notices(&core, NoticeLevel::Info), refused);
}

fn core() -> SessionView {
    SessionView::new(SessionCoreConfigBuilder::new().build())
}

fn model(current: &str) -> acp::SessionConfigOption {
    model_select(current, &[("fast", "Fast"), ("slow", "Slow")])
}

fn review_source(config: &SessionCoreConfigBuilder) -> Option<ReviewSource> {
    let mut core = SessionView::new(config.build());
    core.open_git_review();
    core.take_effects().into_iter().find_map(|effect| match effect {
        Effect::Dispatch(Intent::GitReview(GitReviewCommand::Open(source))) => Some(source),
        _ => None,
    })
}
