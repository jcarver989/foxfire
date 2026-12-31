//! Review state shared by Foxfire blocks and presenters, adapted from the MIT-licensed
//! `ClankerDiff` client (jcarver989/diff, 02a3e22). Transport belongs to the block runtime.

use clankerdiff_core::capabilities;
pub use clankerdiff_core::{
    BaseSelection, DiffDocument, DiffReviewEvent, DiffScope, Lookup, LookupAnswer, LookupReply, LookupRequest,
    RepoPath, RepositoryAction, ReviewCapabilities, ReviewTarget,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use thiserror::Error;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Error)]
pub enum ClientError {
    #[error("connection closed")]
    Disconnected,
    #[error("command may have completed before the connection was lost; verify before retrying")]
    OutcomeUnknown,
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("transport error: {0}")]
    Transport(String),
    #[error(transparent)]
    Remote(#[from] RemoteError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RemoteErrorCode {
    UnsupportedVersion,
    Protocol,
    Busy,
    Git,
    Watcher,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Error)]
#[error("{message}")]
pub struct RemoteError {
    pub code: RemoteErrorCode,
    pub message: String,
}

impl RemoteError {
    #[must_use]
    pub fn new(code: RemoteErrorCode, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum ConnectionState {
    Connecting,
    Connected,
    Failed(ClientError),
}

/// One publication for a review. Snapshot and file-list identities are independent:
/// a health or capability change must not reset the renderer's draft or viewport.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ClientState {
    pub snapshot: Option<Arc<DiffDocument>>,
    pub files: Option<Arc<[RepoPath]>>,
    pub connection: ConnectionState,
    pub capabilities: ReviewCapabilities,
    pub error: Option<RemoteError>,
}

impl ClientState {
    /// Derive the initial review capabilities from the selected comparison. Hosts
    /// may restrict them further according to the active session's grants.
    #[must_use]
    pub fn connected(snapshot: Arc<DiffDocument>, files: Arc<[RepoPath]>) -> Self {
        Self {
            capabilities: capabilities(true, Some(&snapshot)),
            snapshot: Some(snapshot),
            files: Some(files),
            connection: ConnectionState::Connected,
            error: None,
        }
    }

    #[must_use]
    pub fn same_snapshot(&self, other: &Self) -> bool {
        same(self.snapshot.as_ref(), other.snapshot.as_ref())
    }

    #[must_use]
    pub fn same_files(&self, other: &Self) -> bool {
        same(self.files.as_ref(), other.files.as_ref())
    }

    #[must_use]
    pub fn snapshot_if_changed(&self, installed: &mut Option<Arc<DiffDocument>>) -> Option<&Arc<DiffDocument>> {
        if_changed(self.snapshot.as_ref(), installed)
    }

    #[must_use]
    pub fn files_if_changed(&self, installed: &mut Option<Arc<[RepoPath]>>) -> Option<&Arc<[RepoPath]>> {
        if_changed(self.files.as_ref(), installed)
    }

    #[must_use]
    pub fn status(&self) -> Option<String> {
        match &self.connection {
            ConnectionState::Connected => self.error.as_ref().map(ToString::to_string),
            ConnectionState::Connecting if self.snapshot.is_some() => Some("Disconnected; reconnecting…".to_owned()),
            ConnectionState::Connecting => Some("Loading repository…".to_owned()),
            ConnectionState::Failed(error) => Some(error.to_string()),
        }
    }

    #[must_use]
    pub fn label(&self) -> &'static str {
        match self.connection {
            ConnectionState::Connecting if self.snapshot.is_some() => "reconnecting",
            ConnectionState::Connecting => "loading",
            ConnectionState::Connected => "connected",
            ConnectionState::Failed(_) => "failed",
        }
    }
}

impl Default for ClientState {
    fn default() -> Self {
        Self {
            snapshot: None,
            files: None,
            connection: ConnectionState::Connecting,
            capabilities: capabilities(false, None),
            error: None,
        }
    }
}

impl PartialEq for ClientState {
    fn eq(&self, other: &Self) -> bool {
        self.connection == other.connection
            && self.capabilities == other.capabilities
            && self.error == other.error
            && self.same_snapshot(other)
            && self.same_files(other)
    }
}

fn if_changed<'a, T: ?Sized>(current: Option<&'a Arc<T>>, installed: &mut Option<Arc<T>>) -> Option<&'a Arc<T>> {
    let current = current?;
    if installed.as_ref().is_some_and(|old| Arc::ptr_eq(old, current)) {
        return None;
    }
    *installed = Some(current.clone());
    Some(current)
}

fn same<T: ?Sized>(left: Option<&Arc<T>>, right: Option<&Arc<T>>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => Arc::ptr_eq(left, right),
        (None, None) => true,
        _ => false,
    }
}
