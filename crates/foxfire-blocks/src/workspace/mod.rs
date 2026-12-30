//! Status of the workspace granted by the host.
use foxfire_runtime::block;
#[cfg(feature = "client")]
use foxfire_runtime::{BlockHandle, BlockKey, Client, Lifetime, RuntimeError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
mod native;
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
pub use native::builder;
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
pub(crate) use native::catalog;

/// Workspace scope is supplied by the host, never by the caller.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceConfig {}

/// Inspect the current workspace without starting an agent.
#[block(name = "foxfire.workspace", version = 2, config = WorkspaceConfig, state = WorkspaceState)]
pub trait Workspace {
    /// Re-read the display directory and current Git reference.
    fn refresh() -> Result<(), WorkspaceError>;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceState {
    /// Opaque identity of this host's workspace grant, independent of the display path.
    pub workspace_id: String,
    pub display_dir: String,
    pub git_ref: Option<String>,
    pub review_available: bool,
}

#[derive(Debug, Error, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceError {
    #[error("workspace status worker failed")]
    Unavailable,
}

/// Get the same runtime-owned status instance from any client session.
#[cfg(feature = "client")]
pub async fn ensure(client: &Client) -> Result<BlockHandle<Workspace>, RuntimeError> {
    client.ensure::<Workspace>(BlockKey::parse("workspace")?, WorkspaceConfig {}).lifetime(Lifetime::Runtime).await
}
