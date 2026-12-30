use crate::support::{Edges, TestError, replying};
use agent_client_protocol::v2::schema as acp;
use foxfire_acp::testing::FakeAgent;
use foxfire_desktop::testing::{DesktopHarness, DesktopHarnessBuilder};
use foxfire_desktop::threads::ThreadStatus;

#[test]
fn a_new_thread_shows_the_composer_under_a_heading_with_a_fire_kindling_behind_it() {
    let (mut harness, _) = DesktopHarness::alpha(replying("alpha-session", "hello"));
    let heading = harness.bounds("new-thread-heading").expect("a new thread asks what to build");
    let composer = harness.bounds("composer").expect("the composer is painted");

    assert!(harness.shows("new-thread-heading", "What do you want to build?"));
    assert!(heading.bottom() < composer.top(), "{heading:?} {composer:?}");
    assert!(harness.bounds("kindling").is_some(), "a fire kindles behind the composer");
}

#[test]
fn the_first_prompt_docks_the_composer_and_clears_the_heading_and_fire() {
    let (mut harness, thread) = DesktopHarness::alpha(replying("alpha-session", "hello"));
    let centered = harness.bounds("composer").expect("the composer is painted");

    harness.send(thread, "hi there");

    assert!(harness.bounds("new-thread-heading").is_none());
    assert!(harness.bounds("kindling").is_none());
    let docked = harness.bounds("composer").expect("the composer is painted");
    assert!(docked.top() > centered.top(), "the composer moves down to dock: {centered:?} {docked:?}");
}

#[test]
fn a_connecting_thread_already_asks_what_to_build_and_keeps_its_composer_in_place_once_connected()
-> Result<(), TestError> {
    let (agent, mut requests) = FakeAgent::new("alpha-session").hold::<acp::NewSessionRequest>().capture();
    let mut harness = DesktopHarnessBuilder::default().agent("/alpha", agent).build();
    let thread = harness.new_thread("/alpha");
    let (_, responder) = harness.next(requests.held::<acp::NewSessionRequest>());

    assert_eq!(thread.status(), ThreadStatus::Connecting);
    assert!(harness.shows("new-thread-heading", "What do you want to build?"));
    assert!(harness.shows("new-thread-connecting", "Connecting…"));
    let connecting = harness.bounds("composer").expect("the composer is painted");

    responder.respond(acp::NewSessionResponse::new("alpha-session"))?;
    harness.run_until(|_| thread.status() == ThreadStatus::Idle);

    assert!(harness.bounds("new-thread-connecting").is_none(), "the connecting message clears");
    assert_eq!(harness.bounds("composer"), Some(connecting), "the composer stays where it was");
    Ok(())
}

#[test]
fn the_status_row_sits_as_snug_under_a_new_threads_composer_as_under_a_docked_one() {
    let (mut harness, thread) = DesktopHarness::alpha(replying("alpha-session", "hello"));
    let gap = |harness: &mut DesktopHarness| {
        let [composer, bar] = ["composer", "composer-bar"].map(|id| harness.bounds(id).expect("painted"));
        bar.top() - composer.bottom()
    };
    let fresh = gap(&mut harness);

    harness.send(thread, "hi there");

    assert_eq!(fresh, gap(&mut harness));
}
