use agent_client_protocol::v2::schema::{PermissionOption, PermissionOptionKind};
use foxfire_acp::artifact_review::ArtifactReviewElicitationMeta;
use foxfire_acp::testing::{FakeAgent, Question};
use foxfire_core::testing::TestWorkspace;
use rouge::core::inspect::Stage;
use rouge::core::{Point, Size};
use support::browser::{BrowserBuilder, TestError};

mod support;

#[tokio::test]
async fn a_conversation_is_held_with_a_relay() -> Result<(), TestError> {
    let mut browser = BrowserBuilder::pointer().build().await?;
    assert!(browser.ui.text_bounds("No thread selected").is_some());
    browser.open_thread().await?;
    browser
        .until(|ui| ui.bounds_of("composer-text").is_some() && ui.bounds_of("new-thread-connecting").is_none())
        .await;
    browser.press_on("composer-text").await?;
    browser.ui.type_text("hello?");
    assert!(browser.ui.press("enter"));
    browser.until(|ui| ui.text_bounds("Hello from the relay.").is_some()).await;
    Ok(())
}

#[tokio::test]
async fn a_permission_can_be_granted_or_left_with_escape() -> Result<(), TestError> {
    let mut browser = BrowserBuilder::pointer().agent(asks_permission).open().await?;
    browser.press_on("composer-text").await?;
    browser.ui.type_text("run it");
    assert!(browser.ui.press("enter"));
    browser.until(|ui| ui.bounds_of("thread-relay-status-needs-input-speech-bubble").is_some()).await;
    browser.press_on("permission-option-0").await?;
    browser.until(|ui| ui.bounds_of("elicitation").is_none()).await;

    browser.press_on("composer-text").await?;
    browser.ui.type_text("run it again");
    assert!(browser.ui.press("enter"));
    browser.until(|ui| ui.bounds_of("elicitation").is_some()).await;
    assert!(browser.ui.press("escape"));
    browser.until(|ui| ui.bounds_of("elicitation").is_none()).await;
    Ok(())
}

#[tokio::test]
async fn the_sidebar_resizes_hides_and_reopens_at_its_previous_width() -> Result<(), TestError> {
    let mut browser = BrowserBuilder::pointer().build().await?;
    let ui = &mut browser.ui;
    let initial = ui.rect_of("sidebar")?.size.width;
    let edge = ui.center_of("panel-resize-handle")?;
    ui.drag_on("panel-resize-handle", Point::new(edge.x + 81.0, edge.y))?;
    let wider = ui.rect_of("sidebar")?.size.width;
    assert!(wider > initial);

    ui.click_on("toggle-sidebar")?;
    assert!(ui.bounds_of("sidebar").is_none());
    assert_eq!(ui.rect_of("main")?.size.width, ui.rect_of("relay")?.size.width);
    ui.click_on("toggle-sidebar")?;
    assert_eq!(ui.rect_of("sidebar")?.size.width, wider);
    ui.run(0.25).await;
    ui.double_click_on("panel-resize-handle")?;
    assert_eq!(ui.rect_of("sidebar")?.size.width, initial);
    Ok(())
}

#[tokio::test]
async fn hiding_the_sidebar_keeps_the_draft_and_which_groups_are_folded() -> Result<(), TestError> {
    let mut browser = BrowserBuilder::pointer().open().await?;
    browser.press_on("composer-text").await?;
    let ui = &mut browser.ui;
    ui.type_text("unsent draft");
    assert!(ui.press("secondary-b"));
    assert!(ui.bounds_of("sidebar").is_none());
    let (toggle, header) = (ui.rect_of("toggle-sidebar")?, ui.rect_of("thread-header")?);
    assert!(header.contains(toggle.center()));
    ui.click_on("toggle-sidebar")?;
    assert!(ui.bounds_of("sidebar").is_some() && ui.text_bounds("unsent draft").is_some());

    browser.press_on("project-relay-toggle").await?;
    assert!(browser.ui.bounds_of("thread-relay").is_none());
    browser.ui.press("secondary-b");
    browser.ui.press("secondary-b");
    browser.ui.run(0.25).await;
    assert!(browser.ui.bounds_of("thread-relay").is_none());
    browser.press_on("project-relay-toggle").await?;
    assert!(browser.ui.bounds_of("thread-relay").is_some());
    Ok(())
}

#[tokio::test]
async fn the_interface_size_is_independent_of_pixel_density() -> Result<(), TestError> {
    for density in [1.0, 2.0] {
        let mut browser = BrowserBuilder::pointer().scale(density).build().await?;
        let ui = &mut browser.ui;
        assert!((ui.scale() - density).abs() < f32::EPSILON);
        assert!(ui.press("secondary-="));
        assert!(ui.scale() > density);
        assert!(ui.press("secondary-0"));
        assert!((ui.scale() - density).abs() < f32::EPSILON);
    }
    Ok(())
}

#[tokio::test]
async fn a_phone_holds_a_conversation_with_taps_and_keeps_it_when_left() -> Result<(), TestError> {
    let mut browser = BrowserBuilder::touch().agent(asks_permission).build().await?;
    assert!(browser.ui.bounds_of("threads-nav-large").is_some() && browser.ui.bounds_of("sidebar").is_none());
    browser.open_thread().await?;
    browser
        .until(|ui| ui.bounds_of("composer-text").is_some() && ui.bounds_of("new-thread-connecting").is_none())
        .await;
    assert!(browser.ui.rect_of("send")?.size.height >= 44.0);

    browser.press_on("composer-text").await?;
    assert!(browser.ui.accepts_text(), "the composer takes focus on tap");
    browser.ui.type_text("run it");
    browser.press_on("send").await?;
    browser.until(|ui| ui.bounds_of("elicitation").is_some()).await;
    browser.press_on("conversation-nav-back").await?;
    assert!(browser.ui.bounds_of("composer").is_none() && !browser.ui.accepts_text());
    browser.open_thread().await?;
    assert!(browser.ui.bounds_of("elicitation").is_some(), "Back doesn't cancel the current turn");
    browser.press_on("stop").await?;
    browser.until(|ui| ui.bounds_of("elicitation").is_none()).await;

    browser.press_on("composer-text").await?;
    browser.ui.type_text("unsent draft");
    browser.ui.press("enter");
    browser.ui.type_text("second line");
    assert!(browser.ui.text_bounds("unsent draft").is_some(), "Return doesn't send a touch draft");
    browser.ui.swipe(Point::new(8.0, 180.0), Point::new(355.0, 180.0));
    browser.ui.run(0.5).await;
    assert!(browser.ui.bounds_of("composer").is_none() && !browser.ui.accepts_text());
    browser.open_thread().await?;
    assert!(browser.ui.text_bounds("unsent draft").is_some() && browser.ui.text_bounds("second line").is_some());
    Ok(())
}

#[tokio::test]
async fn resizing_the_touch_conversation_keeps_the_draft_and_lifts_send_above_the_keyboard() -> Result<(), TestError> {
    let mut browser = BrowserBuilder::touch().open().await?;
    browser.press_on("composer-text").await?;
    let ui = &mut browser.ui;
    ui.type_text("draft across rotation");
    let original = ui.rect_of("send")?;

    ui.set_keyboard_inset(290.0);
    ui.run(1.0).await;
    let send = ui.rect_of("send")?;
    assert!(send.max().y <= 490.0);
    assert!(original.max().y > send.max().y);
    assert!(ui.rect_of("conversation-surface")?.origin.y >= ui.rect_of("conversation-nav")?.max().y);

    ui.set_keyboard_inset(0.0);
    ui.set_size(Size::new(850.0, 430.0));
    ui.run(1.0).await;
    assert!(ui.text_bounds("draft across rotation").is_some());
    browser.press_on("send").await?;
    browser.until(|ui| ui.text_bounds("Hello from the relay.").is_some()).await;
    let ui = &mut browser.ui;
    let transcript = ui.rect_of("transcript-view")?;
    assert!(transcript.origin.y >= ui.rect_of("conversation-nav")?.max().y);
    assert!(transcript.max().y <= ui.rect_of("composer")?.origin.y);
    Ok(())
}

#[tokio::test]
async fn a_tablet_keeps_the_stack_and_a_readable_list_when_rotated() -> Result<(), TestError> {
    let mut browser = BrowserBuilder::touch().size(820.0, 1180.0).open().await?;
    assert!(browser.ui.bounds_of("sidebar").is_none());
    browser.press_on("composer-text").await?;
    browser.ui.type_text("tablet draft");
    browser.ui.set_size(Size::new(1180.0, 820.0));
    browser.ui.run(1.0).await;
    assert!(browser.ui.bounds_of("conversation-screen").is_some(), "rotation keeps the conversation open");
    assert!(browser.ui.text_bounds("tablet draft").is_some());
    browser.press_on("conversation-nav-back").await?;
    assert!(browser.ui.bounds_of("threads-nav-large").is_some());
    assert!(browser.ui.rect_of("project-relay")?.size.width <= 600.0);
    Ok(())
}

#[tokio::test]
async fn the_footer_holds_its_status_with_a_readable_label_on_a_phone_and_a_tablet() -> Result<(), TestError> {
    let mut browser = BrowserBuilder::touch().agent(asks_permission).open().await?;
    assert!(browser.ui.bounds_of("status").is_none(), "a thread with nothing sent has no status");
    browser.press_on("composer-text").await?;
    browser.ui.type_text("run it");
    browser.press_on("send").await?;
    browser.until(|ui| ui.bounds_of("elicitation").is_some()).await;

    let ui = &mut browser.ui;
    for (width, height) in [(390.0, 780.0), (1180.0, 820.0)] {
        ui.set_size(Size::new(width, height));
        ui.run(0.5).await;
        let (bar, status) = (ui.rect_of("composer-bar")?, ui.rect_of("status")?);
        assert!(status.origin.x >= bar.origin.x && status.max().x <= bar.max().x, "at {width}: {bar:?} {status:?}");
        assert!(status.origin.y >= bar.origin.y && status.max().y <= bar.max().y, "at {width}: {bar:?} {status:?}");
        let (label, mark) = (ui.rect_of("status-label")?, ui.rect_of("activity")?);
        assert!(label.size.width > 2.0 * mark.size.width, "at {width} the label is readable: {label:?}");
    }
    Ok(())
}

#[tokio::test]
async fn changed_files_and_artifacts_are_reviewed_beside_the_conversation() -> Result<(), TestError> {
    let mut browser =
        BrowserBuilder::pointer().size(1360.0, 840.0).workspace(changed()).agent(asks_for_review).open().await?;
    browser.until(|ui| ui.bounds_of("changes-unseen").is_some()).await;
    browser.press_on("tab-files").await?;
    browser.until(|ui| ui.bounds_of("changes-viewer").is_some()).await;
    assert!(browser.ui.bounds_of("changes-unseen").is_none() && browser.ui.bounds_of("composer").is_none());
    assert!(browser.ui.bounds_of("tab-review").is_none(), "there is nothing to review yet");

    browser.press_on("tab-chat").await?;
    browser.press_on("composer-text").await?;
    browser.ui.type_text("plan it");
    browser.press_on("send").await?;
    browser.until(|ui| ui.bounds_of("elicitation-open-review").is_some()).await;
    browser.press_on("elicitation-open-review").await?;
    assert!(browser.ui.bounds_of("artifact-review").is_some());
    browser.press_on("tab-chat").await?;
    assert!(browser.ui.bounds_of("artifact-review").is_none() && browser.ui.bounds_of("tab-review").is_some());
    Ok(())
}

#[tokio::test]
async fn the_phone_shell_has_the_same_tabs() -> Result<(), TestError> {
    let mut browser = BrowserBuilder::touch().workspace(changed()).open().await?;
    browser.press_on("tab-files").await?;
    browser.until(|ui| ui.bounds_of("changes-viewer").is_some()).await;
    let (viewer, nav) = (browser.ui.rect_of("changes-viewer")?, browser.ui.rect_of("conversation-nav")?);
    assert!(viewer.origin.y >= nav.max().y, "{viewer:?} is under {nav:?}");
    browser.press_on("tab-chat").await?;
    assert!(browser.ui.bounds_of("composer").is_some(), "the chat tab returns to the phone conversation");
    Ok(())
}

#[tokio::test]
async fn a_dropped_connection_comes_back_with_the_transcript_and_draft_in_place() -> Result<(), TestError> {
    let mut browser = BrowserBuilder::pointer().open().await?;
    browser.press_on("composer-text").await?;
    browser.ui.type_text("first prompt");
    assert!(browser.ui.press("enter"));
    browser.until(|ui| ui.text_bounds("Hello from the relay.").is_some()).await;
    browser.ui.type_text("unsent draft");

    browser.ui.set_focused(false);
    browser.drop_connection();
    browser.until(|ui| ui.bounds_of("transcript-reconnect").is_some()).await;
    assert!(browser.ui.text_bounds("Hello from the relay.").is_some(), "the transcript stays on screen");
    browser.ui.set_focused(true);
    browser.until(|ui| ui.bounds_of("transcript-reconnect").is_none()).await;
    assert!(browser.ui.text_bounds("Hello from the relay.").is_some());
    assert!(browser.ui.text_bounds("unsent draft").is_some());
    assert!(browser.ui.bounds_of("new-thread-heading").is_none());
    Ok(())
}

fn asks_permission() -> FakeAgent {
    let allow = PermissionOption::new("allow", "Allow once", PermissionOptionKind::AllowOnce);
    FakeAgent::new("live").prompt_asks("Run it?", Question::Permission(vec![allow]))
}

fn asks_for_review() -> FakeAgent {
    let plan = ArtifactReviewElicitationMeta::new(None, "Retry plan", "# Retry plan\n\nCap retries.");
    FakeAgent::new("live").prompt_asks("Review the plan", Question::ArtifactReview(plan))
}

fn changed() -> TestWorkspace {
    let workspace = TestWorkspace::new().git_init().file("src/lib.rs", "old\n");
    workspace.commit("before");
    workspace.file("src/lib.rs", "new\n")
}
