use crate::artifact::ArtifactId;
use agent_client_protocol::Error;
use thiserror::Error as ThisError;

/// Errors returned by ACP client-side operations.
#[derive(Debug, ThisError)]
pub enum AcpClientError {
    /// The agent subprocess exited unexpectedly.
    #[error("agent subprocess crashed: {0}")]
    AgentCrashed(String),

    /// The ACP request/response exchange failed (`initialize`, `new_session`,
    /// `prompt`, etc.).
    #[error("ACP protocol error: {0}")]
    Protocol(#[source] Error),
}

/// Why an artifact's content could not be loaded.
#[derive(Debug, ThisError)]
pub enum LoadError {
    #[error("failed to fetch the artifact: {0}")]
    Fetch(#[from] AcpClientError),
    #[error("the session sent content other than artifact {0}")]
    Mismatch(ArtifactId),
    #[error("there is nowhere to keep artifacts: {0}")]
    Unavailable(String),
}
