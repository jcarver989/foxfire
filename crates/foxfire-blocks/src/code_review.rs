//! Application-level composition. Neither block needs to know about the other.

use foxfire_runtime::{BlockHandle, BlockId, CallError, Client, Events, Lifetime, RuntimeError, Watch};
use futures::StreamExt;

use crate::diff::{Diff, DiffConfig, DiffError, DiffExt, DiffState, DiffView, DocumentRevision, Side};
use crate::file_tree::{FileTree, TreeConfig};
use crate::files::{FileSelected, RepoPath};

/// Wait for the matching document or its load error, including the current snapshot.
/// For a new activation of an already-ready path, advance a pre-existing watch
/// past the old snapshot with `changed()` before calling this function.
pub async fn wait_for_document(
    watch: &mut Watch<DiffState>,
    path: &RepoPath,
) -> Result<DocumentRevision, CallError<DiffError>> {
    loop {
        match &watch.current().state.view {
            DiffView::Ready { target, document } if target.path == *path => return Ok(*document),
            DiffView::Failed { target, error } if target.path == *path => return Err(CallError::Domain(error.clone())),
            _ => {
                watch.changed().await.map_err(|_| RuntimeError::Closed)?;
            }
        }
    }
}

/// Follow current selection, including a selection made before attaching.
/// Run on the caller's executor until the tree closes or an open fails.
/// Dropping the future stops following. No selection leaves the target pinned.
pub async fn follow_selection(
    tree: &BlockHandle<FileTree>,
    diff: &BlockHandle<Diff>,
) -> Result<(), CallError<DiffError>> {
    let mut states = tree.watch().await?;
    let mut previous = None;
    loop {
        let selected = &states.current().state.selected;
        if *selected != previous {
            if let Some(path) = selected {
                diff.open(path.clone(), 1, Side::New).await?;
            }
            previous.clone_from(selected);
        }
        states.changed().await.map_err(|_| RuntimeError::Closed)?;
    }
}

/// The private instances of an open review, without connection-specific handles.
#[derive(Clone, Copy, Debug)]
pub struct ReviewLease {
    tree: BlockId,
    diff: BlockId,
}

#[derive(Clone)]
pub(crate) struct ReviewPair {
    pub tree: BlockHandle<FileTree>,
    pub diff: BlockHandle<Diff>,
}

impl ReviewPair {
    pub(crate) async fn create(client: &Client) -> Result<Self, RuntimeError> {
        let tree = client.create::<FileTree>(TreeConfig::default()).lifetime(Lifetime::Session).await?;
        let diff = client.create::<Diff>(DiffConfig::default()).lifetime(Lifetime::Session).await;
        if diff.is_err() {
            let _ = tree.close().await;
        }
        Ok(Self { tree, diff: diff? })
    }

    pub(crate) fn lease(&self) -> ReviewLease {
        ReviewLease { tree: *self.tree.id(), diff: *self.diff.id() }
    }

    pub(crate) async fn resume(client: &Client, ids: ReviewLease) -> Result<Self, RuntimeError> {
        let (tree, diff) = tokio::join!(client.attach::<FileTree>(ids.tree), client.attach::<Diff>(ids.diff));
        match (tree, diff) {
            (Ok(tree), Ok(diff)) => return Ok(Self { tree, diff }),
            (Err(RuntimeError::NotFound), Ok(diff)) => diff.close().await?,
            (Ok(tree), Err(RuntimeError::NotFound)) => tree.close().await?,
            (Err(RuntimeError::NotFound), Err(RuntimeError::NotFound)) => (),
            (_, Err(error)) | (Err(error), _) => return Err(error),
        }
        Self::create(client).await
    }

    pub(crate) async fn follow(self, mut events: Events<FileSelected>) -> Result<(), String> {
        while let Some(event) = events.next().await {
            let event = event.map_err(|e| e.to_string())?;
            let _ = activate(&self.diff, event.data).await;
        }
        Err(RuntimeError::Closed.to_string())
    }

    pub(crate) async fn close(self) -> Result<(), RuntimeError> {
        close_pair(&self.tree, &self.diff).await
    }
}

async fn close_pair(tree: &BlockHandle<FileTree>, diff: &BlockHandle<Diff>) -> Result<(), RuntimeError> {
    let (tree, diff) = tokio::join!(tree.close(), diff.close());
    tree.and(diff)
}

async fn activate(diff: &BlockHandle<Diff>, selected: FileSelected) -> Result<(), CallError<DiffError>> {
    diff.open(selected.path, selected.line.map_or(1, u32::from), Side::New).await
}

#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
pub use native::CodeReview;

#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
mod native {
    use super::{BlockHandle, Client, Diff, FileSelected, FileTree, ReviewPair, RuntimeError, activate, close_pair};
    use foxfire_runtime::{Event, Subscription};

    /// Session-owned views connected by a guard for future file activations.
    /// Drop just `selection` to leave both instances usable but unlinked.
    pub struct CodeReview {
        pub tree: BlockHandle<FileTree>,
        pub diff: BlockHandle<Diff>,
        pub selection: Subscription,
    }

    impl CodeReview {
        /// Create a private pair and subscribe before returning either handle.
        pub async fn create(client: &Client) -> Result<Self, RuntimeError> {
            let ReviewPair { tree, diff } = ReviewPair::create(client).await?;
            let target = diff.clone();
            let selection = client
                .on(&tree, move |event: Event<FileSelected>| {
                    let target = target.clone();
                    async move { activate(&target, event.data).await }
                })
                .await;
            if selection.is_err() {
                let _ = close_pair(&tree, &diff).await;
            }
            Ok(Self { tree, diff, selection: selection? })
        }

        /// Stop the callback and release both session leases promptly.
        pub async fn close(self) -> Result<(), RuntimeError> {
            self.selection.cancel().await;
            close_pair(&self.tree, &self.diff).await
        }
    }
}
