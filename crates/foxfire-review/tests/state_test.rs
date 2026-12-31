use foxfire_review::{ClientState, DiffDocument, RemoteError, RemoteErrorCode, ReviewTarget};
use std::sync::Arc;

#[test]
fn actions_follow_the_selected_comparison() {
    let worktree = ClientState::connected(Arc::default(), Arc::default());
    assert!(worktree.capabilities.repository);
    let branch = DiffDocument { target: ReviewTarget::Branch, ..DiffDocument::default() };
    let state = ClientState::connected(Arc::new(branch), Arc::default());
    assert!(!state.capabilities.repository);
    assert!(state.capabilities.lookups && state.capabilities.submit);
}

#[test]
fn health_updates_do_not_reinstall_unchanged_content() {
    let state = ClientState::connected(Arc::default(), Arc::default());
    let mut snapshot = None;
    let mut files = None;
    assert!(state.snapshot_if_changed(&mut snapshot).is_some());
    assert!(state.files_if_changed(&mut files).is_some());

    let mut next = state.clone();
    next.error = Some(RemoteError::new(RemoteErrorCode::Watcher, "repository offline"));
    assert_ne!(state, next);
    assert_eq!(next.status().as_deref(), Some("repository offline"));
    assert!(next.snapshot_if_changed(&mut snapshot).is_none());
    assert!(next.files_if_changed(&mut files).is_none());
}
