use super::*;
use clankerdiff_core::SourcePath;
use foxfire_blocks::diff::{self, BaseSelection, LivePage, LiveReply, LiveRequest, LiveWrite, Repository};
use foxfire_review::{DiffReviewEvent, DiffScope, Lookup, LookupReply, LookupRequest};

#[tokio::test]
async fn live_publications_are_small_and_reads_are_view_pinned() -> TestResult {
    let fixture = Fixture::open(repository()).await?;
    let first = fixture.diff().await?;
    let other = fixture.diff().await?;
    first.review(LiveRequest::Start).await?;
    other.review(LiveRequest::Start).await?;
    let mut watch = first.watch().await?;
    let old = loop {
        let state = &watch.current().state;
        let revision = state.live.ok_or(TestError::Ended)?;
        assert!(serde_json::to_vec(state)?.len() < 128);
        assert!(matches!(other.live_page(revision, 0).await, Err(CallError::Domain(DiffError::StaleDocument))));
        match first.live_page(revision, 0).await {
            Ok(LivePage::Complete(model)) if model.snapshot.as_ref().is_some_and(|doc| doc.files.len() == 2) => {
                break revision;
            }
            Ok(_) | Err(CallError::Domain(DiffError::StaleDocument)) => {
                watch.changed().await?;
            }
            Err(error) => return Err(error.into()),
        }
    };
    assert!(matches!(
        first.repository_action(LiveWrite(DiffReviewEvent::Refresh)).await,
        Err(CallError::Domain(DiffError::Unavailable))
    ));
    let lookup =
        Lookup { token: 42, request: LookupRequest::Source(SourcePath::External { id: 1, display: "missing".into() }) };
    assert!(matches!(
        first.review(LiveRequest::Lookup(lookup)).await?,
        LiveReply::Lookup(LookupReply::Source { token: 42, result: Err(_), .. })
    ));
    assert!(matches!(first.review(LiveRequest::SetTarget(DiffScope::Staged.into())).await?, LiveReply::Action(Ok(()))));
    while watch.current().state.live == Some(old) {
        watch.changed().await?;
    }
    assert!(matches!(first.live_page(old, 0).await, Err(CallError::Domain(DiffError::StaleDocument))));
    fixture.shutdown().await
}

#[tokio::test]
async fn live_patch_follows_worktree_changes_without_refresh() -> TestResult {
    let fixture = Fixture::open(repository()).await?;
    let diff = fixture.diff().await?;
    diff.review(LiveRequest::Start).await?;
    diff.open(RepoPath::parse("a")?, 1, Side::New).await?;
    let initial = ready(&diff, "a").await?;
    let mut watch = diff.watch().await?;
    fixture.repo.write("a", "updated\n");
    loop {
        if let DiffView::Ready { document, .. } = watch.current().state.view
            && document != initial
        {
            match diff.document(document, 0, 1024).await {
                Ok(page) if page.text.contains("+updated") => break,
                Ok(_) | Err(CallError::Domain(DiffError::StaleDocument)) => (),
                Err(error) => return Err(error.into()),
            }
        }
        watch.changed().await?;
    }
    assert!(matches!(diff.document(initial, 0, 1024).await, Err(CallError::Domain(DiffError::StaleDocument))));
    fixture.shutdown().await
}

#[tokio::test]
async fn document_pages_are_utf8_bounded_and_pinned_to_one_load() -> TestResult {
    let fixture = Fixture::open(repository()).await?;
    let first = fixture.diff().await?;
    let other = fixture.diff().await?;
    let b = RepoPath::parse("b")?;
    other.open(RepoPath::parse("a")?, 1, Side::Old).await?;
    first.open(b.clone(), 2, Side::New).await?;
    let id = ready(&first, "b").await?;
    let other_id = ready(&other, "a").await?;
    assert!(other.document(other_id, 0, 1024).await?.text.contains("+alpha"));
    assert!(matches!(first.document(other_id, 0, 12).await, Err(CallError::Domain(DiffError::StaleDocument))));
    let mut text = String::new();
    let mut offset = 0;
    loop {
        let page = first.document(id, offset, 4).await?;
        assert!((1..=4).contains(&page.text.len()));
        text.push_str(&page.text);
        let Some(next) = page.next else { break };
        offset = next;
    }
    assert!(text.contains("+β🦊"), "{text}");
    assert!(matches!(first.open(b.clone(), 0, Side::New).await, Err(CallError::Domain(DiffError::InvalidLine))));
    assert!(matches!(first.document(id, 0, 65537).await, Err(CallError::Domain(DiffError::InvalidPage))));
    first.open(b, 2, Side::New).await?;
    assert!(matches!(first.document(id, 0, 64).await, Err(CallError::Domain(DiffError::StaleDocument))));
    let reopened = ready(&first, "b").await?;
    assert_ne!(id, reopened);
    fixture.repo.write("b", "updated\n");
    first.refresh().await?;
    let updated = ready(&first, "b").await?;
    assert_ne!(updated, reopened);
    assert!(first.document(updated, 0, 1024).await?.text.contains("+updated"));
    fixture.shutdown().await
}

#[tokio::test]
async fn comparison_and_listing_use_the_same_base() -> TestResult {
    let fixture = Fixture::open(repository()).await?;
    let diff = fixture.diff().await?;
    assert!(matches!(diff.changed_files(0, 0).await, Err(CallError::Domain(DiffError::InvalidPage))));
    let first = diff.changed_files(0, 1).await?;
    assert_eq!(first.next, Some(1));
    let second = diff.changed_files(1, 1).await?;
    assert_eq!(first.paths.len(), 1);
    assert_eq!(second.paths.len(), 1);
    assert_ne!(first.paths, second.paths);
    assert_eq!(second.next, None);
    diff.open(RepoPath::parse("a")?, 1, Side::New).await?;
    let revision = ready(&diff, "a").await?;
    diff.set_base(BaseSelection::Staged).await?;
    assert!(matches!(ready(&diff, "a").await, Err(TestError::Diff(CallError::Domain(DiffError::NotChanged)))));
    assert!(matches!(diff.document(revision, 0, 64).await, Err(CallError::Domain(DiffError::StaleDocument))));
    assert_eq!(diff.changed_files(0, 10).await?.paths, Vec::<RepoPath>::new());
    diff.set_base(BaseSelection::Unstaged).await?;
    ready(&diff, "a").await?;
    fixture.shutdown().await
}

#[tokio::test]
async fn subdirectory_cannot_select_siblings_or_follow_links() -> TestResult {
    let dir = repository().file("inside/local", "allowed");
    let root = dir.path("inside");
    #[cfg(unix)]
    symlink("../a", root.join("link"))?;
    let runtime = Runtime::builder().register(diff::definition(Repository::open(&root).await)).build()?;
    let fixture = Fixture::connect(dir, runtime).await?;
    let diff = fixture.diff().await?;
    assert!(matches!(diff.review(LiveRequest::Start).await, Err(CallError::Domain(DiffError::Unavailable))));
    let files = diff.changed_files(0, 10).await?.paths;
    assert!(files.iter().all(|path| matches!(path.as_str(), "local" | "link")));
    assert!(files.contains(&RepoPath::parse("local")?));
    diff.open(RepoPath::parse("a")?, 1, Side::New).await?;
    assert!(matches!(ready(&diff, "a").await, Err(TestError::Diff(CallError::Domain(DiffError::NotChanged)))));
    #[cfg(unix)]
    {
        diff.open(RepoPath::parse("link")?, 1, Side::New).await?;
        let id = ready(&diff, "link").await?;
        assert!(!diff.document(id, 0, 1024).await?.text.contains("alpha"));
    }
    fixture.shutdown().await
}

#[tokio::test]
async fn named_base_loads_tracked_patch_and_clean_tree_lists_nothing() -> TestResult {
    let dir = repository();
    dir.commit("initial");
    dir.git(&["branch", "review-base"]);
    let fixture = Fixture::open(dir).await?;
    let diff = fixture.diff().await?;
    assert_eq!(diff.changed_files(0, 1).await?.paths, Vec::<RepoPath>::new());
    fixture.repo.write("a", "new\n");
    diff.set_base(BaseSelection::Ref("review-base".into())).await?;
    diff.open(RepoPath::parse("a")?, 1, Side::Old).await?;
    let id = ready(&diff, "a").await?;
    let patch = diff.document(id, 0, 1024).await?.text;
    assert!(patch.contains("-alpha\n+new\n"), "{patch}");
    fixture.shutdown().await
}

fn repository() -> TestWorkspace {
    TestWorkspace::new().git_init().files([("a", "alpha\n"), ("b", "one\nβ🦊\n")])
}
