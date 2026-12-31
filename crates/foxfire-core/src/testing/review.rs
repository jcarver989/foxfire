use super::{FakeGit, FakeGitState};
use crate::command::Reply;
use clankerdiff_core::capabilities;
use foxfire_review::{ClientState, DiffReviewEvent, LookupReply, RemoteError, ReviewTarget};
use std::sync::Arc;
use tokio::sync::watch;

/// A private review target following a shared fake repository.
pub struct FakeReview {
    git: FakeGit,
    changes: watch::Receiver<FakeGitState>,
    target: ReviewTarget,
    state: Arc<ClientState>,
    pending: bool,
}

impl FakeReview {
    pub(super) fn new(git: FakeGit) -> Result<Self, RemoteError> {
        let changes = git.subscribe();
        let target = ReviewTarget::default();
        let snapshot = git.load_diff(&target)?;
        let state = ClientState::connected(Arc::new(snapshot), git.worktree_files());
        Ok(Self { git, changes, target, state: Arc::new(state), pending: true })
    }

    /// Publish the initial state and subsequent changes, preserving unchanged snapshot identities.
    pub async fn next_state(&mut self) -> Arc<ClientState> {
        while !self.pending {
            self.changes.changed().await.expect("the review owns the repository sender");
            if let Err(error) = self.refresh(self.target.clone())
                && self.state.error.as_ref() != Some(&error)
            {
                Arc::make_mut(&mut self.state).error = Some(error);
                self.pending = true;
            }
        }
        self.pending = false;
        self.state.clone()
    }

    /// Apply one request to this review or its shared repository.
    pub fn dispatch(&mut self, event: DiffReviewEvent) -> Reply {
        let result = match event {
            DiffReviewEvent::Lookup(lookup) => {
                let result = self.git.lookup(lookup.request.clone()).map_err(|error| error.to_string());
                return Reply::GitReviewLookup(LookupReply::new(lookup, result));
            }
            DiffReviewEvent::SetTarget(target) => self.refresh(target),
            DiffReviewEvent::SetBase(_) | DiffReviewEvent::Refresh => self.refresh(self.target.clone()),
            DiffReviewEvent::RepositoryAction(action) => self.git.apply(action),
            DiffReviewEvent::SubmitReview(_) | DiffReviewEvent::Cancel | DiffReviewEvent::CopyFormattedReview(_) => {
                Ok(())
            }
        };
        Reply::GitReviewAction(result.map_err(Into::into))
    }

    fn refresh(&mut self, target: ReviewTarget) -> Result<(), RemoteError> {
        let snapshot = self.git.load_diff(&target)?;
        let files = self.git.worktree_files();
        if self.state.snapshot.as_deref() != Some(&snapshot) {
            let state = Arc::make_mut(&mut self.state);
            state.snapshot = Some(Arc::new(snapshot));
            state.capabilities = capabilities(true, state.snapshot.as_deref());
            self.pending = true;
        }
        if self.state.files.as_ref() != Some(&files) {
            Arc::make_mut(&mut self.state).files = Some(files);
            self.pending = true;
        }
        if self.state.error.is_some() {
            Arc::make_mut(&mut self.state).error = None;
            self.pending = true;
        }
        self.target = target;
        Ok(())
    }
}
