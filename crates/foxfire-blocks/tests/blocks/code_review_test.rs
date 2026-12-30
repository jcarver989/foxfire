use super::*;
use foxfire_blocks::follow_selection;
use foxfire_runtime::Limits;

#[tokio::test]
async fn deleted_files_can_still_be_selected_for_review() -> TestResult {
    let repo = changed_files();
    fs::remove_file(repo.path("a"))?;
    let fixture = Fixture::open(repo).await?;
    let review = CodeReview::create(&fixture.client).await?;
    let a = RepoPath::parse("a")?;
    review.tree.select(a.clone()).await?;
    assert!(patch(&review.diff, &a).await?.contains("-old a"));
    fixture.shutdown().await
}

#[tokio::test]
async fn rapid_selections_only_move_the_connected_diff() -> TestResult {
    let fixture = Fixture::open(changed_files()).await?;
    let first = CodeReview::create(&fixture.client).await?;
    let second = CodeReview::create(&fixture.client).await?;
    let a = RepoPath::parse("a")?;
    let b = RepoPath::parse("b")?;
    second.tree.select(a.clone()).await?;
    assert!(patch(&second.diff, &a).await?.contains("+new a"));
    let pinned = second.diff.state().await?;
    first.tree.select(a).await?;
    first.tree.select(b.clone()).await?;
    assert!(patch(&first.diff, &b).await?.contains("+new b"));
    assert_eq!(second.diff.state().await?, pinned);
    first.close().await?;
    second.close().await?;
    assert_eq!(fixture.client.list().await?, []);
    fixture.shutdown().await
}

#[tokio::test]
async fn dropping_the_handler_leaves_both_handles_usable_and_a_late_follower_catches_up() -> TestResult {
    let fixture = Fixture::open(changed_files()).await?;
    let CodeReview { tree, diff, selection } = CodeReview::create(&fixture.client).await?;
    drop(selection);
    let a = RepoPath::parse("a")?;
    let b = RepoPath::parse("b")?;
    tree.select(a.clone()).await?;
    assert_eq!(tree.state().await?.state.selected.as_ref(), Some(&a));
    assert_eq!(diff.state().await?.state.view, DiffView::Empty);
    tokio::select! {
        result = follow_selection(&tree, &diff) => panic!("follower exited: {result:?}"),
        result = async {
            assert!(patch(&diff, &a).await?.contains("+new a"));
            tree.select(b.clone()).await?;
            assert!(patch(&diff, &b).await?.contains("+new b"));
            Ok::<_, TestError>(())
        } => result?,
    }
    fixture.shutdown().await
}

#[tokio::test]
async fn partial_construction_releases_the_private_instances() -> TestResult {
    let repo = TestWorkspace::new();
    for limits in [Limits { instances: 1, ..Limits::default() }, Limits { subscriptions: 0, ..Limits::default() }] {
        let host = workspace::builder(repo.root()).await?.limits(limits).build()?;
        let client = crate::client(&host).await?;
        assert!(matches!(CodeReview::create(&client).await, Err(RuntimeError::LimitExceeded)));
        assert_eq!(client.list().await?, []);
        host.shutdown().await?;
    }
    Ok(())
}

fn changed_files() -> TestWorkspace {
    let repo = TestWorkspace::new().git_init().files([("a", "old a\n"), ("b", "old b\n")]);
    repo.commit("initial");
    repo.files([("a", "new a\n"), ("b", "new b\n")])
}

async fn patch(diff: &BlockHandle<Diff>, path: &RepoPath) -> TestResult<String> {
    let mut watch = diff.watch().await?;
    let id = wait_for_document(&mut watch, path).await?;
    let DiffView::Ready { target, .. } = &watch.current().state.view else { panic!("expected ready") };
    assert_eq!(target.side, Side::New);
    assert_eq!(target.line.get(), 1);
    Ok(diff.document(id, 0, 4096).await?.text)
}
