#![cfg(all(feature = "host", not(target_arch = "wasm32")))]

use foxfire_runtime::testing::websocket;
use std::collections::BTreeMap;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::task::yield_now;
use tokio_tungstenite::accept_hdr_async;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};

use clankerdiff_core::{DiffSide, LineAnchor, RepoPath, Review, ReviewSubmission, SourcePath};
use foxfire_blocks::diff::{Diff, DiffView, LiveRequest};
use foxfire_blocks::session::{ConnectionHeaderError, ReviewDriver, ReviewOverride};
use foxfire_blocks::workspace;
use foxfire_core::command::{GitReviewCommand, Reply, RequestId, ReviewSource};
use foxfire_core::composer::file_listing::FileListing;
use foxfire_core::session_core::{SessionView, ViewInput};
use foxfire_core::testing::{FakeGit, SessionCoreConfigBuilder, TestWorkspace};
use foxfire_remote::Invocation;
use foxfire_review::{
    BaseSelection, ConnectionState, DiffDocument, DiffReviewEvent, DiffScope, Lookup, LookupReply, LookupRequest,
    RepositoryAction, ReviewTarget,
};
use foxfire_runtime::{Block, FrameTransport, RpcServer, RuntimeError};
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
    let open = GitReviewCommand::Open(ReviewSource::Workspace);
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
    let diff = client.list().await?.into_iter().find(|info| info.kind == Diff::NAME).ok_or(Error::Missing)?;
    let state = client.attach::<Diff>(diff.id).await?.state().await?;
    assert!(matches!(state.state.view, DiffView::Empty));
    assert!(serde_json::to_value(&state.state)?["live"].is_number());
    second.dispatch(open);
    document(&mut second, |_| true).await;
    assert_eq!(client.list().await?.len(), 2);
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
        yield_now().await;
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
    review.dispatch(GitReviewCommand::Open(ReviewSource::Workspace));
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
    review.dispatch(GitReviewCommand::Open(ReviewSource::Workspace));
    let ViewInput::GitReview(state) = review.next().await else { panic!("expected failure") };
    assert!(matches!(state.connection, ConnectionState::Failed(_)));
    assert_eq!(client.list().await?, []);
    assert!(review.is_open());
    let Some(ViewInput::GitReview(cached)) = review.open(ReviewSource::Workspace) else {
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
    let source = ReviewSource::Workspace;
    assert!(!review.is_open());
    assert!(review.open(source.clone()).is_none());
    assert!(review.is_open());
    assert!(review.open(source.clone()).is_none());
    let doc = document(&mut review, |_| true).await;
    let Some(ViewInput::GitReview(state)) = review.open(source.clone()) else { return Err(Error::Missing) };
    assert!(!state.capabilities.repository);
    assert!(state.capabilities.submit);
    assert_eq!(client.list().await?.len(), 1);
    let Some(ViewInput::GitReview(failed)) = review.agent_failed() else { return Err(Error::Missing) };
    assert!(!failed.capabilities.submit);
    assert!(state.capabilities.submit);
    assert!(Arc::ptr_eq(failed.snapshot.as_ref().ok_or(Error::Missing)?, &doc));
    let origin = Some(RequestId::default());
    for event in [
        DiffReviewEvent::RepositoryAction(RepositoryAction::StageAll),
        DiffReviewEvent::SubmitReview(ReviewSubmission { comments: vec![], formatted: "feedback".into() }),
    ] {
        review.dispatch(GitReviewCommand::Event(origin, event));
        let ViewInput::Reply(request, Reply::GitReviewAction(Err(error))) = review.next().await else {
            panic!("expected explicit rejection")
        };
        assert_eq!(request, origin);
        assert_ne!(error.to_string(), "");
    }
    assert_eq!(repo.git(&["diff", "--cached", "--name-only"]), "");
    review.dispatch(GitReviewCommand::Event(origin, DiffReviewEvent::SetTarget(DiffScope::Staged.into())));
    document(&mut review, |doc| doc.target == DiffScope::Staged.into()).await;
    let Some(ViewInput::GitReview(state)) = review.open(source.clone()) else { return Err(Error::Missing) };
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
    let source = ReviewSource::Workspace;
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
        if let ViewInput::GitReview(state) = resumed.next().await {
            assert!(!state.capabilities.repository && !state.capabilities.submit);
            assert!(!matches!(state.connection, ConnectionState::Failed(_)));
            if state.snapshot.is_some() {
                break;
            }
        }
    }
    resumed.shutdown().await;
    while !client.list().await?.is_empty() {
        yield_now().await;
    }
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn resuming_an_expired_lease_opens_a_new_review() -> Result<(), Error> {
    let repo = TestWorkspace::new().git_init().file("file", "original\n");
    repo.commit("initial");
    let host = workspace::builder(repo.root()).await?.build()?;
    let client = host.client();
    let mut review = ReviewDriver::new(client.clone());
    review.open(ReviewSource::Workspace);
    document(&mut review, |_| true).await;
    let lease = review.detach().ok_or(Error::Missing)?;
    client.attach::<Diff>(lease).await?.close().await?;

    let mut resumed = ReviewDriver::resume(client.clone(), lease);
    document(&mut resumed, |_| true).await;
    let current = client.list().await?;
    assert_eq!(current.len(), 1);
    assert_ne!(current[0].id, lease);
    resumed.shutdown().await;
    assert_eq!(client.list().await?, []);
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn a_websocket_override_passes_headers_and_acts_on_the_served_repository() -> Result<(), Error> {
    let served = TestWorkspace::new().git_init().file("changed.txt", "edited\n");
    let host = workspace::builder(served.root()).await?.build()?;
    let rpc = RpcServer::new(&host, Duration::ZERO);
    let (listener, url) = websocket::bind().await?;
    let serving = tokio::spawn(async move {
        let (stream, _) = listener.accept().await?;
        let socket = accept_hdr_async(stream, |request: &Request, response: Response| {
            assert_eq!(request.headers()["authorization"], "Bearer test");
            Ok(response)
        })
        .await
        .map_err(io::Error::other)?;
        websocket::serve(&rpc, FrameTransport::from_websocket(socket)).await;
        io::Result::Ok(())
    });
    let mut review = ReviewDriver::new(host.client());
    let headers = vec!["Authorization: Bearer test".parse()?];
    review.set_override(Some(ReviewOverride::WebSocket { url, headers }));
    review.open(ReviewSource::Workspace);
    document(&mut review, |doc| doc.files.len() == 1).await;
    review.dispatch(GitReviewCommand::Event(None, DiffReviewEvent::RepositoryAction(RepositoryAction::StageAll)));
    assert!(matches!(next_reply(&mut review, None).await, Reply::GitReviewAction(Ok(()))));
    assert_eq!(served.git(&["status", "--porcelain"]), "A  changed.txt");
    review.shutdown().await;
    serving.await.map_err(io::Error::other)??;
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn a_review_that_cannot_be_opened_says_why_without_falling_back() -> Result<(), Error> {
    let repo = TestWorkspace::new().git_init().file("local.txt", "local edit\n");
    let host = workspace::builder(repo.root()).await?.build()?;
    let missing = "foxfire-test-no-such-review-host";
    let unresolved = "unable to resolve the review endpoint";
    for (configured, source, reason) in [
        (Some(stdio(missing, &repo)), ReviewSource::Workspace, missing),
        (Some(stdio("true", &repo)), ReviewSource::Workspace, "`true`"),
        (Some(ReviewOverride::Unavailable(unresolved.into())), ReviewSource::Workspace, unresolved),
        (None, ReviewSource::Unavailable("no diff here".into()), "no diff here"),
    ] {
        let mut review = ReviewDriver::new(host.client());
        review.set_override(configured);
        review.open(source);
        let ViewInput::GitReview(state) = review.next().await else { panic!("expected a failure") };
        assert_eq!(state.label(), "failed");
        assert!(state.status().is_some_and(|status| status.contains(reason)), "{:?}", state.status());
        review.shutdown().await;
    }
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn a_review_lists_the_files_of_the_repository_it_reads_as_they_change() -> Result<(), Error> {
    let git = FakeGit::new("/repo").with_committed("src/lib.rs", "pub fn a() {}\n").with_untracked("notes.md", "n");
    let mut shown = Shown::open(git.clone()).await?;
    assert_eq!(shown.view.files(), FileListing::Pending);

    shown.until(|files| *files != FileListing::Pending).await;

    let FileListing::Listed(files) = shown.view.files() else { panic!("listed: {:?}", shown.view.files()) };
    assert_eq!(files.root, Path::new("/repo"));
    assert_eq!(files.paths.iter().map(RepoPath::as_str).collect::<Vec<_>>(), ["notes.md", "src/lib.rs"]);
    let mention = files.attachment(&files.paths[1]);
    assert_eq!((mention.path.as_path(), mention.display_name.as_str()), (Path::new("/repo/src/lib.rs"), "src/lib.rs"));

    git.add_file("src/new.rs", "pub fn b() {}\n");
    shown.until(|files| matches!(files, FileListing::Listed(files) if files.paths.len() == 3)).await;
    Ok(())
}

#[tokio::test]
async fn files_outside_a_repository_fail_with_the_reason() -> Result<(), Error> {
    let mut shown = Shown::open(FakeGit::not_a_repository("/repo")).await?;

    shown.until(|files| *files != FileListing::Pending).await;

    let files = shown.view.files();
    assert!(matches!(&files, FileListing::Failed(reason) if reason.contains("not inside a Git worktree")), "{files:?}");
    Ok(())
}

/// A view of the review a fake repository serves.
struct Shown {
    view: SessionView,
    review: ReviewDriver,
}

impl Shown {
    async fn open(git: FakeGit) -> Result<Self, Error> {
        let mut view = SessionView::new(SessionCoreConfigBuilder::new().build());
        view.ensure_git_review();
        let host = workspace::builder(TestWorkspace::new().root()).await?.build()?;
        let mut review = ReviewDriver::new(host.client());
        review.set_override(Some(ReviewOverride::InMemory(git)));
        review.open(ReviewSource::Workspace);
        Ok(Self { view, review })
    }

    async fn until(&mut self, done: impl Fn(&FileListing) -> bool) {
        while !done(&self.view.files()) {
            let input = self.review.next().await;
            self.view.on_input(input);
        }
    }
}

fn stdio(program: &str, repo: &TestWorkspace) -> ReviewOverride {
    let dir = repo.root().to_owned();
    let args = vec![repo.root_string()];
    ReviewOverride::Stdio(Invocation { program: program.into(), args, dir, env: BTreeMap::new() })
}

async fn next_reply(review: &mut ReviewDriver, origin: Option<RequestId>) -> Reply {
    loop {
        if let ViewInput::Reply(request, reply) = review.next().await {
            assert_eq!(request, origin);
            return reply;
        }
    }
}

async fn document(review: &mut ReviewDriver, matches: impl Fn(&DiffDocument) -> bool) -> Arc<DiffDocument> {
    loop {
        match review.next().await {
            ViewInput::GitReview(state) => {
                assert!(!matches!(state.connection, ConnectionState::Failed(_)), "{state:?}");
                if let Some(doc) = &state.snapshot
                    && matches(doc)
                {
                    return doc.clone();
                }
            }
            ViewInput::Reply(_, Reply::GitReviewAction(Ok(()))) => (),
            ViewInput::Reply(_, reply) => panic!("{reply:?}"),
            _ => panic!("expected a publication or a reply"),
        }
    }
}

#[derive(Debug, Error)]
enum Error {
    #[error(transparent)]
    Header(#[from] ConnectionHeaderError),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    #[error("missing review data")]
    Missing,
}
