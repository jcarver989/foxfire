//! Independent, revision-pinned views of a workspace review.

use clankerdiff_client::{ClientError, ClientState, DiffReviewEvent, LookupReply};
use std::num::NonZeroU32;
use std::sync::Arc;

use crate::files::RepoPath;
use foxfire_runtime::block;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Which changes to review. The default compares the worktree against HEAD.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BaseSelection {
    #[default]
    WorkingTree,
    Staged,
    Unstaged,
    /// Compare the worktree against the merge base with a named branch.
    Ref(String),
}

/// Initial comparison for a new view.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DiffConfig {
    #[serde(default)]
    pub base: BaseSelection,
}

/// Side containing the selected line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Old,
    New,
}

/// Position to reveal when the patch is ready.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DiffTarget {
    pub path: RepoPath,
    /// One-based source line.
    pub line: NonZeroU32,
    pub side: Side,
}

/// Opaque identifier for one successful load, not a state revision.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DocumentRevision(u64);

/// Current comparison and selection, without patch contents.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DiffState {
    pub base: BaseSelection,
    pub view: DiffView,
    /// Latest immutable renderer model, only populated for live reviews.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<serde_json::Value>")]
    pub live: Option<LiveState>,
}

/// A publication preserves Clankerdiff's shared document and file identities.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LiveState(pub Arc<ClientState>);

impl PartialEq for LiveState {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for LiveState {}

/// Only the embedded host may perform Git writes.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct LiveRequest {
    #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
    #[serde(skip)]
    embedded: bool,
    #[schemars(with = "serde_json::Value")]
    event: Option<DiffReviewEvent>,
}

#[cfg(feature = "client")]
impl LiveRequest {
    pub(crate) fn new(event: Option<DiffReviewEvent>) -> Self {
        Self {
            #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
            embedded: true,
            event,
        }
    }
}

/// Result of a live review command, retaining the renderer's lookup token.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub enum LiveReply {
    Action(#[schemars(with = "serde_json::Value")] Result<(), ClientError>),
    Lookup(#[schemars(with = "serde_json::Value")] LookupReply),
}

/// Only the ready state permits document reads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum DiffView {
    Empty,
    Loading { target: DiffTarget },
    Ready { target: DiffTarget, document: DocumentRevision },
    Failed { target: DiffTarget, error: DiffError },
}

/// Workspace-relative changed paths and the next zero-based file offset.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ChangedFilesPage {
    pub paths: Vec<RepoPath>,
    pub next: Option<u32>,
}

/// A UTF-8 patch fragment and the next byte offset, if any.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct DocumentPage {
    pub text: String,
    pub next: Option<u64>,
}

/// Repository failures do not expose Git diagnostics or host paths.
#[derive(Clone, Debug, PartialEq, Eq, Error, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DiffError {
    #[error("Git review unavailable")]
    Unavailable,
    #[error("line numbers start at one")]
    InvalidLine,
    #[error("invalid comparison base")]
    InvalidBase,
    #[error("invalid page offset or limit")]
    InvalidPage,
    #[error("no change at that path")]
    NotChanged,
    #[error("document no longer current")]
    StaleDocument,
    #[error("review load failed")]
    LoadFailed,
    #[error("too many pending loads")]
    Busy,
}

/// Inspect patches or drive an embedded Git review.
#[block(name = "foxfire.diff", version = 1, config = DiffConfig, state = DiffState)]
pub trait Diff {
    /// Start or interact with this instance's embedded review.
    fn review(request: LiveRequest) -> Result<LiveReply, DiffError>;
    /// Accept a selection; watch the view for completion.
    fn open(path: RepoPath, line: u32, side: Side) -> Result<(), DiffError>;
    /// Switch comparisons and reload any selection.
    fn set_base(base: BaseSelection) -> Result<(), DiffError>;
    /// Reload the selected patch without changing the target.
    fn refresh() -> Result<(), DiffError>;
    /// List current changed paths, up to 256 per request, starting at offset zero.
    fn changed_files(offset: u32, limit: u32) -> Result<ChangedFilesPage, DiffError>;
    /// Read a pinned patch from byte offset zero or a returned cursor (4–65536 bytes).
    fn document(revision: DocumentRevision, offset: u64, limit: u32) -> Result<DocumentPage, DiffError>;
}

#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
pub use native::{DiffActor, Repository, definition};

#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
mod native;
