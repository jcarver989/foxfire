use crate::support::{TestError, replying, texts};
use agent_client_protocol as acp;
use agent_client_protocol::v2::schema::{CancelSessionNotification, PromptRequest};
use foxfire_acp::testing::{FakeAgent, FakeAgentRequests};
use foxfire_core::testing::TestWorkspace;
use foxfire_desktop::testing::{DesktopHarness, DesktopHarnessBuilder};
use foxfire_desktop::threads::{Thread, ThreadStatus};
use rouge::widgets::tokens::MotionScale;
use std::path::PathBuf;

#[test]
fn enter_or_secondary_enter_sends_the_prompt_and_clears_the_composer_and_shift_enter_does_not() {
    let (mut harness, thread) = DesktopHarness::alpha(replying("alpha-session", "hello"));
    assert!(harness.bounds("transcript-row-0").is_none(), "an empty thread shows no rows");
    assert!(harness.bounds("stop").is_none(), "nothing runs yet");

    harness.send(thread, "hi there");
    harness.send(thread, "again");
    assert_eq!(texts(thread), ["hi there", "hello", "again", "hello"]);
    assert!(harness.shows("composer-text", ""));
    assert!(harness.bounds("transcript-row-3").is_some(), "the second reply is painted");

    harness.type_text("once more");
    harness.press("secondary-enter");
    harness.run_until(|_| texts(thread).len() == 6);
    assert!(harness.shows("composer-text", ""));

    harness.type_text("line one");
    harness.press("shift-enter");
    harness.type_text("line two");
    assert!(harness.shows("composer-text", "line one\nline two"));
    assert_eq!(texts(thread).len(), 6, "shift-enter sends nothing");
}

#[test]
fn stop_takes_the_place_of_send_while_the_turn_runs_and_cancels_it() -> Result<(), TestError> {
    let (mut harness, thread, mut requests) = working_thread("/alpha");
    assert_eq!(thread.status(), ThreadStatus::Running);
    assert!(harness.bounds("stop").is_some());
    assert!(harness.bounds("send").is_none());

    harness.click("stop")?;

    let cancel = harness.next(requests.received::<CancelSessionNotification>());
    assert_eq!(cancel.session_id.0.as_ref(), "alpha-session");
    Ok(())
}

#[test]
fn a_prompt_written_during_the_turn_brings_send_back_to_queue_it() -> Result<(), TestError> {
    let (mut harness, thread, _requests) = working_thread("/alpha");

    harness.type_text("and then this");
    assert!(harness.bounds("stop").is_none());
    harness.click("send")?;
    harness.run_until(|_| thread.with_core(|core| !core.queued_prompts().is_empty()).unwrap_or(false));

    assert!(harness.shows("composer-text", ""));
    assert!(harness.bounds("stop").is_some(), "the emptied composer offers stop again");
    Ok(())
}

#[test]
fn every_prompt_the_agent_rejects_at_once_is_given_back() -> Result<(), TestError> {
    let (mut harness, thread, mut requests) = working_thread("/alpha");
    harness.type_text("and then this");
    harness.click("send")?;
    harness.next(requests.received::<PromptRequest>());

    for _ in 0..2 {
        let (_, responder) = requests.held::<PromptRequest>().try_recv()?;
        responder.respond_with_error(acp::Error::internal_error())?;
    }
    harness.run_until(|_| thread.with_core(|core| core.queued_prompts().is_empty()).unwrap_or(false));

    assert!(harness.shows("composer-text", "work forever\nand then this"));
    Ok(())
}

#[test]
fn escape_stops_the_running_turn_and_keeps_the_draft() {
    let (mut harness, _, mut requests) = working_thread("/alpha");
    harness.type_text("half a thought");

    harness.press("escape");

    let cancel = harness.next(requests.received::<CancelSessionNotification>());
    assert_eq!(cancel.session_id.0.as_ref(), "alpha-session");
    assert!(harness.shows("composer-text", "half a thought"));
}

#[test]
fn escape_closes_the_file_menu_before_it_stops_the_turn() {
    let workspace = TestWorkspace::new().git_init().file("README.md", "# alpha\n");
    let (mut harness, _, mut requests) = working_thread(workspace.root());
    harness.type_text("@read");
    harness.run_until_painted("completion-item-0");

    harness.press("escape");
    assert!(harness.bounds("completion-menu").is_none());
    harness.press("escape");
    harness.next(requests.received::<CancelSessionNotification>());

    assert!(harness.shows("composer-text", "@read"));
}

#[test]
fn each_thread_keeps_its_own_transcript_and_draft_across_selection() -> Result<(), TestError> {
    let (mut harness, alpha) = DesktopHarnessBuilder::default()
        .agent("/alpha", replying("alpha-session", "from alpha"))
        .agent("/beta", replying("beta-session", "from beta"))
        .start("/alpha");
    harness.send(alpha, "one");
    harness.type_text("alpha draft");
    let beta = harness.start_thread("/beta");
    assert!(harness.bounds("transcript-row-0").is_none(), "beta's transcript is empty");
    assert!(harness.shows("composer-text", ""));

    harness.click("thread-row-0")?;
    assert!(harness.bounds("transcript-row-1").is_some(), "alpha's exchange is painted");
    assert!(harness.shows("composer-text", "alpha draft"));

    harness.click("thread-row-1")?;
    harness.send(beta, "two");
    assert_eq!(texts(alpha), ["one", "from alpha"]);
    assert_eq!(texts(beta), ["two", "from beta"]);
    Ok(())
}

#[test]
fn stop_stays_still_and_leaves_showing_activity_to_the_status() {
    let (mut harness, thread, _requests) =
        working(DesktopHarnessBuilder::default().motion(MotionScale::Full), "/alpha");
    assert_eq!(thread.status(), ThreadStatus::Running);
    assert!(harness.bounds("stop-glyph").is_some(), "Stop is offered while the turn runs");
    assert!(harness.bounds("stop-spinner").is_none(), "Stop does not spin");
    assert!(harness.bounds("activity").is_some(), "the status shows the activity");
}

fn working_thread(cwd: impl Into<PathBuf>) -> (DesktopHarness, Thread, FakeAgentRequests) {
    working(DesktopHarnessBuilder::default(), cwd)
}

fn working(builder: DesktopHarnessBuilder, cwd: impl Into<PathBuf>) -> (DesktopHarness, Thread, FakeAgentRequests) {
    let cwd = cwd.into();
    let (agent, mut requests) = FakeAgent::new("alpha-session").hold::<PromptRequest>().capture();
    let (mut harness, thread) = builder.agent(&cwd, agent).start(&cwd);
    harness.type_text("work forever");
    harness.press("enter");
    harness.next(requests.received::<PromptRequest>());
    (harness, thread, requests)
}

#[test]
fn clicking_the_composer_after_clicking_away_lets_the_user_type_again() -> Result<(), TestError> {
    let (mut harness, _) = DesktopHarness::alpha(replying("alpha-session", "hello"));

    harness.click("new-thread-heading")?;
    harness.type_text("lost");
    assert!(harness.shows("composer-text", ""), "nothing is focused after clicking away");

    harness.click("composer-text")?;
    harness.type_text("found");
    assert!(harness.shows("composer-text", "found"));
    Ok(())
}
