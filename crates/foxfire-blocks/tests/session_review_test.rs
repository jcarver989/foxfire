#![cfg(all(feature = "host", not(target_arch = "wasm32")))]

use std::io;
use std::sync::Arc;

use clankerdiff_client::{
    BaseSelection, ConnectionState, DiffDocument, DiffReviewEvent, DiffScope, Lookup, LookupReply, LookupRequest,
    RepositoryAction, ReviewTarget,
};
use clankerdiff_core::{DiffSide, LineAnchor, Review, ReviewSubmission, SourcePath};
use foxfire_blocks::diff::{Diff, DiffView, LiveRequest};
use foxfire_blocks::file_tree::FileTree;
use foxfire_blocks::session::ReviewDriver;
use foxfire_blocks::workspace;
use foxfire_core::command::{CommandResult, GitReviewCommand, Reply, RequestId, ReviewSource};
use foxfire_core::testing::TestWorkspace;
use foxfire_runtime::{Block, RuntimeError};
use futures::FutureExt;
use thiserror::Error;

#[tokio::test]
async fn live_reviews_have_private_targets_and_support_navigation_and_comments() -> Result<(), Error> {
    let repo = TestWorkspace::new().git_init().file("file", "original\n");
    repo.commit("initial");
    repo.git(&["checkout", "-b", "feature"]);
    repo.write("file", "committed\n");
    repo.commit("feature work");
    repo.write("file", "working\n");
    let host = workspace::builder(repo.root()).await?.build()?;
    let client = host.client();
    let mut first = ReviewDriver::new(client.clone());
    let mut second = ReviewDriver::new(client.clone());
    let open = GitReviewCommand::Open(ReviewSource::Local(repo.root().to_owned()));
    first.dispatch(open.clone());
    assert!(first.next().now_or_never().is_none());
    let doc = document(&mut first, |_| true).await;
    let file = &doc.files[0];
    let anchor = (0..file.hunks[0].lines.len())
        .find_map(|line| LineAnchor::for_line(file, DiffSide::New, 0, line))
        .ok_or(Error::Missing)?;
    let mut comments = Review::default();
    let id = comments.add_comment(anchor, "why?");
    let origin = Some(RequestId::default());
    let lookup = Lookup { token: 71, request: LookupRequest::Source(SourcePath::Repo(file.path.clone())) };
    first.dispatch(GitReviewCommand::Event(origin, DiffReviewEvent::Lookup(lookup)));
    let reply = next_reply(&mut first, origin).await;
    let Reply::GitReviewLookup(LookupReply::Source { token: 71, result: Ok(source), .. }) = reply else {
        panic!("{reply:?}")
    };
    assert_eq!(source.text(), "working\n");
    let tree = client.list().await?.into_iter().find(|info| info.kind == FileTree::NAME).ok_or(Error::Missing)?;
    let tree = client.attach::<FileTree>(tree.id).await?;
    assert!(tree.state().await?.state.selected.is_none());
    let diff = client.list().await?.into_iter().find(|info| info.kind == Diff::NAME).ok_or(Error::Missing)?;
    let state = client.attach::<Diff>(diff.id).await?.state().await?;
    assert!(matches!(state.state.view, DiffView::Empty));
    assert!(serde_json::to_value(&state.state)?["live"].is_number());
    second.dispatch(open);
    document(&mut second, |_| true).await;
    assert_eq!(client.list().await?.len(), 4);
    first.dispatch(GitReviewCommand::Event(origin, DiffReviewEvent::SetBase(BaseSelection::Ref("main".into()))));
    let pinned =
        document(&mut first, |doc| doc.commits.as_ref().is_some_and(|stack| stack.base.pinned() == Some("main"))).await;
    comments.reconcile(&pinned);
    assert!(!comments.comment(id).ok_or(Error::Missing)?.outdated);
    first.dispatch(GitReviewCommand::Event(origin, DiffReviewEvent::SetTarget(ReviewTarget::Branch)));
    document(&mut first, |doc| doc.target == ReviewTarget::Branch).await;
    second.dispatch(GitReviewCommand::Event(origin, DiffReviewEvent::SetTarget(DiffScope::Staged.into())));
    let staged = document(&mut second, |doc| doc.target == DiffScope::Staged.into()).await;
    assert_eq!(staged.files, []);
    first.dispatch(GitReviewCommand::Close);
    assert!(first.next().now_or_never().is_none());
    drop(second);
    while !client.list().await?.is_empty() {
        tokio::task::yield_now().await;
    }
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn repository_actions_require_the_embedded_driver_and_preserve_the_origin() -> Result<(), Error> {
    let repo = TestWorkspace::new().git_init().file("file", "original\n");
    repo.commit("initial");
    repo.write("file", "changed\n");
    let host = workspace::builder(repo.root()).await?.build()?;
    let client = host.client();
    let mut review = ReviewDriver::new(client.clone());
    review.dispatch(GitReviewCommand::Open(ReviewSource::Local(repo.root().to_owned())));
    document(&mut review, |_| true).await;
    let event = DiffReviewEvent::RepositoryAction(RepositoryAction::StageAll);
    let wire = serde_json::json!({"embedded": true, "event": event});
    assert!(serde_json::from_value::<LiveRequest>(wire).is_err());
    assert_eq!(repo.git(&["diff", "--cached", "--name-only"]), "");
    let origin = Some(RequestId::default());
    review.dispatch(GitReviewCommand::Event(origin, event.clone()));
    assert!(review.next().now_or_never().is_none());
    let reply = next_reply(&mut review, origin).await;
    assert!(matches!(reply, Reply::GitReviewAction(Ok(()))), "{reply:?}");
    assert_eq!(repo.git(&["diff", "--cached", "--name-only"]), "file");
    review.dispatch(GitReviewCommand::Event(origin, event));
    review.set_remote(true);
    let reply = next_reply(&mut review, origin).await;
    assert!(matches!(reply, Reply::GitReviewAction(Err(_))), "{reply:?}");
    review.dispatch(GitReviewCommand::Close);
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn unavailable_workspace_fails_and_closes_without_stale_results() -> Result<(), Error> {
    let repo = TestWorkspace::new();
    let host = workspace::builder(repo.root()).await?.build()?;
    let client = host.client();
    let mut review = ReviewDriver::new(client.clone());
    review.dispatch(GitReviewCommand::Open(ReviewSource::Local(repo.root().to_owned())));
    let CommandResult::GitReview(state) = review.next().await else { panic!("expected failure") };
    assert!(matches!(state.connection, ConnectionState::Failed(_)));
    assert_eq!(client.list().await?, []);
    assert!(review.is_open());
    let Some(CommandResult::GitReview(cached)) = review.open(ReviewSource::Local(repo.root().to_owned())) else {
        return Err(Error::Missing);
    };
    assert!(Arc::ptr_eq(&state, &cached));
    review.dispatch(GitReviewCommand::Close);
    assert!(review.next().now_or_never().is_none());
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn remote_opens_replay_restricted_state_and_reject_writes() -> Result<(), Error> {
    let repo = TestWorkspace::new().git_init().file("file", "original\n");
    repo.commit("initial");
    repo.write("file", "changed\n");
    let host = workspace::builder(repo.root()).await?.build()?;
    let client = host.client();
    let mut review = ReviewDriver::new(client.clone());
    review.set_remote(true);
    let source = ReviewSource::Local(repo.root().to_owned());
    assert!(!review.is_open());
    assert!(review.open(source.clone()).is_none());
    assert!(review.is_open());
    assert!(review.open(source.clone()).is_none());
    let doc = document(&mut review, |_| true).await;
    let Some(CommandResult::GitReview(state)) = review.open(source.clone()) else { return Err(Error::Missing) };
    assert!(!state.capabilities.repository);
    assert!(state.capabilities.submit);
    assert_eq!(client.list().await?.len(), 2);
    let Some(CommandResult::GitReview(failed)) = review.agent_failed() else { return Err(Error::Missing) };
    assert!(!failed.capabilities.submit);
    assert!(state.capabilities.submit);
    assert!(Arc::ptr_eq(failed.snapshot.as_ref().ok_or(Error::Missing)?, &doc));
    let origin = Some(RequestId::default());
    for event in [
        DiffReviewEvent::RepositoryAction(RepositoryAction::StageAll),
        DiffReviewEvent::SubmitReview(ReviewSubmission { comments: vec![], formatted: "feedback".into() }),
    ] {
        review.dispatch(GitReviewCommand::Event(origin, event));
        let CommandResult::Reply(request, Reply::GitReviewAction(Err(error))) = review.next().await else {
            panic!("expected explicit rejection")
        };
        assert_eq!(request, origin);
        assert_ne!(error.to_string(), "");
    }
    assert_eq!(repo.git(&["diff", "--cached", "--name-only"]), "");
    review.dispatch(GitReviewCommand::Event(origin, DiffReviewEvent::SetTarget(DiffScope::Staged.into())));
    document(&mut review, |doc| doc.target == DiffScope::Staged.into()).await;
    let Some(CommandResult::GitReview(state)) = review.open(source.clone()) else { return Err(Error::Missing) };
    assert!(!state.capabilities.repository && !state.capabilities.submit);
    review.dispatch(GitReviewCommand::Close);
    assert!(!review.is_open());
    assert!(review.open(source).is_none());
    review.shutdown().await;
    assert_eq!(client.list().await?.len(), 0);
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn replacement_cleans_up_interrupted_creation_and_discards_requests() -> Result<(), Error> {
    let repo = TestWorkspace::new().git_init().file("file", "original\n");
    repo.commit("initial");
    let host = workspace::builder(repo.root()).await?.build()?;
    let client = host.client();
    let mut review = ReviewDriver::new(client.clone());
    let source = ReviewSource::Local(repo.root().to_owned());
    review.dispatch(GitReviewCommand::Open(source.clone()));
    assert!(review.next().now_or_never().is_none());
    review.dispatch(GitReviewCommand::Event(None, DiffReviewEvent::Refresh));
    review.dispatch(GitReviewCommand::Open(source));
    document(&mut review, |_| true).await;
    let lease = review.detach().ok_or(Error::Missing)?;
    let mut resumed = ReviewDriver::resume(client.clone(), lease);
    assert!(resumed.is_open());
    resumed.set_remote(false);
    loop {
        if let CommandResult::GitReview(state) = resumed.next().await {
            assert!(!state.capabilities.repository && !state.capabilities.submit);
            assert!(!matches!(state.connection, ConnectionState::Failed(_)));
            if state.snapshot.is_some() {
                break;
            }
        }
    }
    resumed.shutdown().await;
    while !client.list().await?.is_empty() {
        tokio::task::yield_now().await;
    }
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn resuming_a_partial_lease_replaces_both_instances() -> Result<(), Error> {
    let repo = TestWorkspace::new().git_init().file("file", "original\n");
    repo.commit("initial");
    let host = workspace::builder(repo.root()).await?.build()?;
    let client = host.client();
    let mut review = ReviewDriver::new(client.clone());
    review.open(ReviewSource::Local(repo.root().to_owned()));
    document(&mut review, |_| true).await;
    let lease = review.detach().ok_or(Error::Missing)?;
    let original = client.list().await?;
    let tree = original.iter().find(|info| info.kind == FileTree::NAME).ok_or(Error::Missing)?;
    client.attach::<FileTree>(tree.id).await?.close().await?;

    let mut resumed = ReviewDriver::resume(client.clone(), lease);
    document(&mut resumed, |_| true).await;
    let current = client.list().await?;
    assert_eq!(current.len(), 2);
    assert!(current.iter().all(|new| original.iter().all(|old| old.id != new.id)));
    resumed.shutdown().await;
    assert_eq!(client.list().await?, []);
    host.shutdown().await?;
    Ok(())
}

async fn next_reply(review: &mut ReviewDriver, origin: Option<RequestId>) -> Reply {
    loop {
        if let CommandResult::Reply(request, reply) = review.next().await {
            assert_eq!(request, origin);
            return reply;
        }
    }
}

async fn document(review: &mut ReviewDriver, matches: impl Fn(&DiffDocument) -> bool) -> Arc<DiffDocument> {
    loop {
        match review.next().await {
            CommandResult::GitReview(state) => {
                assert!(!matches!(state.connection, ConnectionState::Failed(_)), "{state:?}");
                if let Some(doc) = &state.snapshot
                    && matches(doc)
                {
                    return doc.clone();
                }
            }
            CommandResult::Reply(_, Reply::GitReviewAction(Ok(()))) => (),
            other => panic!("{other:?}"),
        }
    }
}

#[derive(Debug, Error)]
enum Error {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    #[error("missing review data")]
    Missing,
}
