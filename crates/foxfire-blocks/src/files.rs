//! Portable workspace file contracts.

use std::num::NonZeroU32;

use foxfire_runtime::BlockEvent;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// A nonempty, slash-separated UTF-8 path relative to the workspace root.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "String")]
#[schemars(with = "String")]
pub struct RepoPath(String);

/// The path is not a portable workspace-relative path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("invalid workspace-relative path")]
pub struct InvalidPath;

impl RepoPath {
    /// Validates a path without normalizing or resolving its components.
    pub fn parse(path: impl Into<String>) -> Result<Self, InvalidPath> {
        let path = path.into();
        if path.contains(['\\', ':', '\0']) || path.split('/').any(|part| matches!(part, "" | "." | "..")) {
            return Err(InvalidPath);
        }
        Ok(Self(path))
    }

    /// Returns the original workspace-relative spelling.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for RepoPath {
    type Error = InvalidPath;

    fn try_from(path: String) -> Result<Self, Self::Error> {
        Self::parse(path)
    }
}

/// A file was selected in the workspace.
#[derive(BlockEvent, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[event(name = "foxfire.files.file_selected")]
#[serde(deny_unknown_fields)]
pub struct FileSelected {
    /// Path relative to the workspace root.
    pub path: RepoPath,
    /// Optional one-based line number.
    pub line: Option<NonZeroU32>,
}
