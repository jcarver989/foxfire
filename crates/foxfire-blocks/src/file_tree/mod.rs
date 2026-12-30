//! Browse and select files within a granted workspace.

use foxfire_runtime::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::files::{FileSelected, RepoPath};

#[cfg(feature = "client")]
mod client;
#[cfg(feature = "client")]
pub use client::list_files;

#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
mod native;
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
pub use native::{TreeActor, WorkspaceFs, definition};

/// Browse a workspace.
#[block(name = "foxfire.file_tree", version = 1, config = TreeConfig, state = TreeState, events(FileSelected))]
pub trait FileTree {
    /// List one page of children. Omit the directory to list the configured root.
    fn list(directory: Option<RepoPath>, cursor: Option<PageCursor>) -> Result<EntryPage, TreeError>;

    /// Select a workspace-relative file, including a path deleted from disk.
    fn select(path: RepoPath) -> Result<(), TreeError>;

    /// Invalidate listing cursors without changing the selection.
    fn refresh() -> Result<(), TreeError>;

    /// Read up to 65536 bytes from a file at a byte offset.
    fn read(path: RepoPath, offset: u64, length: u32) -> Result<Vec<u8>, TreeError>;
}

/// Scope of a file tree instance.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TreeConfig {
    /// A workspace-relative directory, or the entire granted workspace if omitted.
    pub root: Option<RepoPath>,
}

/// Current selection and listing generation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TreeState {
    /// Selected workspace-relative file.
    pub selected: Option<RepoPath>,
    /// Advances on each refresh.
    pub listing_revision: u64,
}

/// Continuation for a particular directory and listing revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PageCursor {
    directory: Option<RepoPath>,
    revision: u64,
    after: RepoPath,
}

/// A page of children in ascending path order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EntryPage {
    /// Children of the requested directory.
    pub entries: Vec<Entry>,
    /// Pass to the next list call, or stop if absent.
    pub next: Option<PageCursor>,
}

/// A workspace directory entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Entry {
    /// Workspace-relative path.
    pub path: RepoPath,
    /// Type without following symlinks.
    pub kind: EntryKind,
}

/// Type of a directory entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    File,
    Directory,
    Symlink,
    Other,
}

/// A file tree operation failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TreeError {
    #[error("path is outside the configured root")]
    OutsideRoot,
    #[error("path does not exist")]
    NotFound,
    #[error("expected a regular file")]
    NotFile,
    #[error("expected a directory")]
    NotDirectory,
    #[error("listing cursor is stale")]
    StaleCursor,
    #[error("request exceeds the file tree limit")]
    LimitExceeded,
    #[error("filesystem operation failed")]
    Unavailable,
}
