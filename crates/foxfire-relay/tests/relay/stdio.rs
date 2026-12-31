use super::support::TestError;
use clankerdiff_core::{DiffReviewEvent, RepositoryAction};
use foxfire_blocks::session::{ReviewDriver, ReviewOverride};
use foxfire_blocks::workspace;
use foxfire_core::command::{GitReviewCommand, Reply, ReviewSource};
use foxfire_core::session_core::ViewInput;
use foxfire_core::testing::TestWorkspace;
use foxfire_remote::Invocation;
use std::collections::BTreeMap;

#[tokio::test]
async fn a_review_over_stdio_uses_the_served_workspace_and_denies_git_writes() -> Result<(), TestError> {
    let served = TestWorkspace::new().git_init().file("changed.txt", "edited\n");
    let local = TestWorkspace::new().git_init().file("local.txt", "local edit\n");
    let host = workspace::builder(local.root()).await?.build()?;
    let mut review = ReviewDriver::new(host.client());
    review.set_override(Some(ReviewOverride::Stdio(Invocation {
        program: env!("CARGO_BIN_EXE_foxfire-relay").into(),
        args: vec!["stdio".into(), "--cwd".into(), served.root_string()],
        dir: local.root().to_owned(),
        env: BTreeMap::new(),
    })));
    review.open(ReviewSource::Workspace);
    let ViewInput::GitReview(state) = review.next().await else { return Err(TestError::Closed) };
    let doc = state.snapshot.as_ref().ok_or(TestError::Closed)?;
    assert_eq!(doc.files.iter().map(|file| file.path.as_str()).collect::<Vec<_>>(), ["changed.txt"]);

    review.dispatch(GitReviewCommand::Event(None, DiffReviewEvent::RepositoryAction(RepositoryAction::StageAll)));
    loop {
        if let ViewInput::Reply(_, reply) = review.next().await {
            let Reply::GitReviewAction(Err(error)) = reply else { panic!("expected denied write") };
            assert!(error.to_string().contains("Remote repository writes are disabled"), "{error}");
            break;
        }
    }
    assert_eq!(served.git(&["status", "--porcelain"]), "?? changed.txt");
    review.shutdown().await;
    host.shutdown().await?;
    Ok(())
}
