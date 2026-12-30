use super::*;
use foxfire_blocks::file_tree::{EntryKind, file_tree_api, list_files};
use foxfire_blocks::files::FileSelected;
use foxfire_core::command::GitReviewCommand;
use foxfire_core::composer::file_listing::FileListing;
use foxfire_core::session_core::{Effect, Intent};
use futures::StreamExt;

#[tokio::test]
async fn session_lists_nested_workspace_files_without_review() -> TestResult {
    let repo = TestWorkspace::new().file("z.txt", "").files((0..130).map(|n| (format!("src/{n:03}"), "")));
    #[cfg(unix)]
    let repo = repo.symlink("src", "alias");
    let fixture = Fixture::open(repo).await?;
    let mut view = AttachedSession::open(&fixture.client, None).await?;
    view.core.on_input(view.session.try_next().ok_or(TestError::Ended)?);
    assert_eq!(view.core.files(), FileListing::Pending);
    view.core.take_effects();
    view.core.ensure_files();
    assert!(view.core.take_effects().is_empty());
    view.until(|core| core.files() != FileListing::Pending).await;
    assert!(view.core.take_effects().iter().any(|effect| matches!(effect, Effect::WorkspaceFilesChanged)));
    let files = view.core.files().into_result().map_err(io::Error::other)?;
    assert_eq!(files.root, view.core.session().working_dir());
    assert_eq!(files.paths.len(), 131);
    assert_eq!(files.paths[0].as_str(), "src/000");
    assert_eq!(files.paths[129].as_str(), "src/129");
    assert_eq!(files.paths[130].as_str(), "z.txt");
    assert_eq!(files.attachment(&files.paths[0]).path, files.root.join("src/000"));
    assert!(view.core.git_review().is_none());
    assert_eq!(fixture.client.list().await?.len(), 1);
    view.session.shutdown().await;
    fixture.shutdown().await
}

#[tokio::test]
async fn git_workspace_picker_still_requests_the_review_listing() -> TestResult {
    let repo = TestWorkspace::new().git_init().file("a", "data");
    repo.commit("initial");
    let fixture = Fixture::open(repo).await?;
    let mut view = AttachedSession::open(&fixture.client, None).await?;
    while let Some(input) = view.session.try_next() {
        view.core.on_input(input);
    }
    view.core.take_effects();
    view.core.ensure_files();
    assert!(matches!(
        view.core.take_effects().as_slice(),
        [Effect::Dispatch(Intent::GitReview(GitReviewCommand::Open(_)))]
    ));
    view.session.shutdown().await;
    fixture.shutdown().await
}

#[tokio::test]
async fn selection_is_per_instance_and_repeated_events_preserve_state_revision() -> TestResult {
    let fixture = Fixture::open(TestWorkspace::new().file("a", "data")).await?;
    let tree = fixture.tree(None).await?;
    let other = fixture.tree(None).await?;
    let mut events = tree.events::<FileSelected>().await?;
    let path = RepoPath::parse("a")?;
    tree.select(path.clone()).await?;
    tree.call(file_tree_api::Select { path: path.clone() }).await?;
    for _ in 0..2 {
        let event = events.next().await.ok_or(TestError::Ended)??;
        assert_eq!(event.data, FileSelected { path: path.clone(), line: None });
        assert_eq!(event.revision, 1);
    }
    fs::remove_file(fixture.repo.path("a"))?;
    assert!(matches!(tree.read(path.clone(), 0, 1).await, Err(CallError::Domain(TreeError::NotFound))));
    tree.refresh().await?;
    let state = tree.watch().await?;
    assert_eq!(state.current().state.selected, Some(path));
    assert_eq!(state.current().state.listing_revision, 1);
    assert_eq!(other.watch().await?.current().state.selected, None);
    fixture.shutdown().await
}

#[tokio::test]
async fn scoped_pages_are_ordered_and_cursors_are_bound_to_directory_and_refresh() -> TestResult {
    let repo =
        TestWorkspace::new().dir("src/sub").dir("src-other").files((0..260).rev().map(|n| (format!("src/{n:03}"), "")));
    let fixture = Fixture::open(repo).await?;
    let tree = fixture.tree(Some("src")).await?;
    let mut page = tree.list(None, None).await?;
    let cursor = page.next.clone();
    assert!(cursor.is_some());
    assert!(matches!(
        tree.list(Some(RepoPath::parse("src/sub")?), cursor.clone()).await,
        Err(CallError::Domain(TreeError::StaleCursor))
    ));
    let mut entries = page.entries;
    while let Some(next) = page.next {
        page = tree.list(None, Some(next)).await?;
        entries.extend(page.entries);
    }
    assert_eq!(entries.len(), 261);
    assert_eq!(entries[260].path.as_str(), "src/sub");
    assert_eq!(entries[260].kind, EntryKind::Directory);
    for (n, entry) in entries[..260].iter().enumerate() {
        assert_eq!(entry.path.as_str(), format!("src/{n:03}"));
        assert_eq!(entry.kind, EntryKind::File);
    }
    let files = list_files(&tree).await?;
    assert!(files.iter().eq(entries[..260].iter().map(|entry| &entry.path)));
    tree.refresh().await?;
    assert!(matches!(tree.list(None, cursor).await, Err(CallError::Domain(TreeError::StaleCursor))));
    assert!(matches!(
        tree.list(Some(RepoPath::parse("src-other")?), None).await,
        Err(CallError::Domain(TreeError::OutsideRoot))
    ));
    assert!(matches!(tree.select(RepoPath::parse("src/sub")?).await, Err(CallError::Domain(TreeError::NotFile))));
    fixture.shutdown().await
}

#[tokio::test]
async fn reads_are_bounded_binary_ranges() -> TestResult {
    let fixture = Fixture::open(TestWorkspace::new().file("data", [0, 255, 1, 2])).await?;
    let tree = fixture.tree(None).await?;
    let path = RepoPath::parse("data")?;
    assert_eq!(tree.read(path.clone(), 1, 2).await?, [255, 1]);
    assert_eq!(tree.read(path.clone(), 3, 65536).await?, [2]);
    assert_eq!(tree.read(path.clone(), 4, 1).await?, Vec::<u8>::new());
    assert!(matches!(tree.read(path, 0, 65537).await, Err(CallError::Domain(TreeError::LimitExceeded))));
    fixture.shutdown().await
}

#[cfg(unix)]
#[tokio::test]
async fn symlinks_cannot_escape_workspace_or_configured_subtree() -> TestResult {
    let outside = TestWorkspace::new().file("secret", "secret");
    let repo = TestWorkspace::new().dir("src").file("private", "private").symlink(outside.root(), "escape");
    symlink("../private", repo.path("src/link"))?;
    let fixture = Fixture::open(repo).await?;
    assert!(fixture.tree(Some("escape")).await.is_err());
    let tree = fixture.tree(None).await?;
    assert!(tree.list(Some(RepoPath::parse("escape")?), None).await.is_err());
    let path = RepoPath::parse("escape/secret")?;
    assert!(tree.read(path.clone(), 0, 10).await.is_err());
    assert!(tree.select(path).await.is_err());
    let scoped = fixture.tree(Some("src")).await?;
    assert_eq!(scoped.list(None, None).await?.entries[0].kind, EntryKind::Symlink);
    assert!(scoped.read(RepoPath::parse("src/link")?, 0, 10).await.is_err());
    assert!(scoped.select(RepoPath::parse("src/link")?).await.is_err());
    fixture.shutdown().await
}
