use super::*;
use foxfire_core::native::local_status;
use foxfire_runtime::{BlockKey, Lifetime};

#[tokio::test]
async fn status_survives_sessions_and_tracks_ref_changes() -> TestResult {
    let repo = TestWorkspace::new().git_init().file("a", "original");
    repo.commit("initial");
    let host = workspace::builder(repo.root()).await?.build()?;
    let (id, initial) = {
        let workspace = workspace::ensure(&host.client()).await?;
        (*workspace.id(), workspace.state().await?.state)
    };
    let client = host.client();
    let workspace = workspace::ensure(&client).await?;
    assert_eq!(*workspace.id(), id);
    let instances = client.list().await?;
    assert_eq!(instances.len(), 1);
    assert_eq!(instances[0].key.as_ref().map(BlockKey::as_str), Some("workspace"));
    assert_eq!(instances[0].lifetime, Lifetime::Runtime);
    assert_eq!(initial.display_dir, local_status(&repo.root().canonicalize()?).display_dir);
    assert_eq!(initial.git_ref.as_deref(), Some("main"));
    assert!(initial.review_available);
    repo.git(&["switch", "-c", "feature"]);
    workspace.refresh().await?;
    let refreshed = workspace.state().await?.state;
    assert_eq!(refreshed.workspace_id, initial.workspace_id);
    assert_eq!(refreshed.git_ref.as_deref(), Some("feature"));
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn browsing_does_not_require_git() -> TestResult {
    let fixture = Fixture::open(TestWorkspace::new().file("notes", "hello")).await?;
    let state = workspace::ensure(&fixture.client).await?.state().await?.state;
    assert!(!state.review_available);
    assert!(state.git_ref.is_none());
    let tree = fixture.tree(None).await?;
    let page = tree.list(None, None).await?;
    assert_eq!(page.entries[0].path.as_str(), "notes");
    let path = page.entries[0].path.clone();
    assert_eq!(tree.read(path.clone(), 0, 5).await?, b"hello");
    let diff = fixture.diff().await?;
    assert!(matches!(diff.changed_files(0, 1).await, Err(CallError::Domain(DiffError::Unavailable))));
    assert!(matches!(diff.open(path, 1, Side::New).await, Err(CallError::Domain(DiffError::Unavailable))));
    assert_eq!(diff.state().await?.state.view, DiffView::Empty);
    fixture.shutdown().await
}
