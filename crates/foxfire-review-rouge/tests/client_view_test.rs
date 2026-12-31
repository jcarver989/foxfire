use clankerdiff_core::{
    DiffReviewCommand, DiffReviewEvent, RepoPath, RepoPathError, ReviewCapabilities, testing::DocumentBuilder,
};
use foxfire_review::{ClientState, ConnectionState};
use foxfire_review_rouge::{DiffClientView, DiffViewerOptions, ReviewOutput};
use foxfire_review_ui::ReviewTheme;
use rouge_core::{
    Point, Size, switch,
    testing::{TestError, TestUiBuilder},
};
use rouge_reactive::{Runtime, signal, stored};
use std::{cell::RefCell, rc::Rc, sync::Arc};

#[test]
fn unchanged_snapshot_does_not_complete_repository_work_or_drop_view() -> Result<(), RepoPathError> {
    let _runtime = Runtime::new().enter();
    let outputs = Rc::new(RefCell::new(Vec::new()));
    let (mut ui, client) = TestUiBuilder::default().build_with(|| {
        let sink = outputs.clone();
        let client = DiffClientView::mount(ReviewTheme::default(), DiffViewerOptions::default(), move |output| {
            sink.borrow_mut().push(output);
        });
        (client.view(), client)
    });
    assert!(!client.handle_command(DiffReviewCommand::Refresh));
    let snapshot = DocumentBuilder::new().changed("src/lib.rs", "old\n", "new\n").build();
    let mut state = ClientState {
        snapshot: Some(snapshot.clone()),
        files: None,
        connection: ConnectionState::Connected,
        capabilities: ReviewCapabilities::default(),
        error: None,
    };
    client.set_state(&state);
    ui.advance(0.0);
    let presentation = client.review().presentation_revision().get();
    assert!(client.handle_command(DiffReviewCommand::Refresh));
    let files: Arc<[RepoPath]> = vec![RepoPath::new("README.md")?].into();
    state.files = Some(files);
    client.set_state(&state);
    assert_eq!(client.review().presentation_revision().get(), presentation);
    assert!(!client.handle_command(DiffReviewCommand::Refresh));
    client.command_finished(Ok(()));
    assert!(client.handle_command(DiffReviewCommand::Refresh));
    assert_eq!(
        outputs.borrow().as_slice(),
        [ReviewOutput::Event(DiffReviewEvent::Refresh), ReviewOutput::Event(DiffReviewEvent::Refresh)]
    );
    state.snapshot = Some(DocumentBuilder::new().build());
    client.set_state(&state);
    ui.advance(0.0);
    client.set_state(&state);
    ui.advance(0.0);
    drop(ui);
    client.set_state(&state);
    assert!(!client.handle_command(DiffReviewCommand::Refresh));
    Ok(())
}

#[test]
fn loaded_view_fills_the_window() -> Result<(), TestError> {
    let _runtime = Runtime::new().enter();
    let (mut ui, client) = TestUiBuilder::default().size(1024.0, 768.0).build_with(|| {
        let client = DiffClientView::mount(ReviewTheme::default(), DiffViewerOptions::default(), |_| {});
        (client.view(), client)
    });
    client.set_state(&ClientState {
        snapshot: Some(DocumentBuilder::new().changed("src/lib.rs", "old\n", "new\n").build()),
        files: None,
        connection: ConnectionState::Connected,
        capabilities: ReviewCapabilities::default(),
        error: None,
    });
    ui.advance(0.0);
    let viewer = ui.bounds_of("diff-viewer").ok_or_else(|| TestError::Expected("mounted diff viewer".into()))?;
    assert_eq!(viewer.size, Size::new(1024.0, 768.0));
    ui.center_of("diff-row-1")?;
    Ok(())
}

#[test]
fn remounting_the_review_keeps_the_same_line_and_offset() -> Result<(), TestError> {
    let _runtime = Runtime::new().enter();
    let (mut ui, mount) = TestUiBuilder::default().size(1024.0, 768.0).build_with(|| {
        let position = stored(None);
        let mount = signal(false);
        let view = switch(
            move || mount.get(),
            move |_| {
                let client = DiffClientView::mount(ReviewTheme::default(), DiffViewerOptions::default(), |_| {})
                    .remember_viewport(position);
                client.set_state(&ClientState {
                    snapshot: Some(DocumentBuilder::new().changed("src/lib.rs", "old\n", &"new\n".repeat(100)).build()),
                    files: None,
                    connection: ConnectionState::Connected,
                    capabilities: ReviewCapabilities::default(),
                    error: None,
                });
                client.view()
            },
        );
        (view, mount)
    });
    ui.run_until_idle()?;
    let before = ui.center_of("diff-row-24")?;
    ui.scroll_on("diff-pane", Point::new(0.0, -237.0))?;
    ui.run_until_idle()?;
    let reading = ui.center_of("diff-row-24")?;
    assert!(reading.y < before.y);
    mount.toggle();
    ui.run_until_idle()?;
    assert_eq!(ui.center_of("diff-row-24")?, reading);
    Ok(())
}
