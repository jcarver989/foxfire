use foxfire_artifacts::store::StoreError;
use foxfire_blocks::session::EmbeddedError;
use foxfire_core::connection::ConnectionError;
use foxfire_review_ratatui::{MarkdownCommitError, MarkdownStreamError};
use std::io;
use thiserror::Error;

/// Fatal errors that can terminate the TUI.
#[derive(Debug, Error)]
pub enum AppError {
    #[error(
        "ACP connection lost. The agent may still be running. No prompts were retried; reconnect and inspect the session before resubmitting"
    )]
    ConnectionLost,
    #[error("invalid agent command: {0}")]
    InvalidAgentCommand(#[source] agent_client_protocol::Error),
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("{0}")]
    Client(#[from] ConnectionError),
    #[error("could not create local artifact store: {0}")]
    ArtifactStore(#[from] StoreError),
    #[error("could not open embedded session: {0}")]
    Embedded(#[from] EmbeddedError),
    #[error(transparent)]
    Render(#[from] RenderError<io::Error>),
}

/// Failures while rendering a frame or committing rows to native scrollback.
#[derive(Debug, Error)]
pub enum RenderError<T> {
    #[error("terminal rendering failed: {0}")]
    Backend(#[source] T),
    #[error("streaming markdown layout failed: {0}")]
    MarkdownStream(#[from] MarkdownStreamError),
    #[error("streaming markdown history commit failed: {0}")]
    MarkdownCommit(#[from] MarkdownCommitError),
}
