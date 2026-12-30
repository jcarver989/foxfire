#[cfg(not(target_arch = "wasm32"))]
use agent_client_protocol::v2::schema::SessionId;
use foxfire_acp::artifact::ArtifactId;
#[cfg(not(target_arch = "wasm32"))]
use foxfire_acp::artifact::{ArtifactContent, ArtifactFetchParams, ArtifactFetchResponse};
use foxfire_acp::client::AcpClientError;
#[cfg(not(target_arch = "wasm32"))]
use foxfire_acp::client::AcpClientHandle;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum LoadError {
    #[error("failed to fetch the artifact: {0}")]
    Fetch(#[from] AcpClientError),
    #[error("the session sent content other than artifact {0}")]
    Mismatch(ArtifactId),
    #[error("there is nowhere to keep artifacts: {0}")]
    Unavailable(String),
}

/// Fetch a single version without a cache and verify it against its content digest.
#[cfg(not(target_arch = "wasm32"))]
pub async fn fetch(
    handle: &AcpClientHandle,
    session_id: SessionId,
    id: ArtifactId,
) -> Result<ArtifactContent, LoadError> {
    let ArtifactFetchResponse { content } = handle.request(ArtifactFetchParams { session_id, id }).await?;
    if content.id() != id {
        return Err(LoadError::Mismatch(id));
    }
    Ok(content)
}
