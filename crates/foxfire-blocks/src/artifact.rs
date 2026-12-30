//! An immutable artifact version referenced by a live agent transcript.

use foxfire_acp::conversation::ConversationId;
use foxfire_runtime::block;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
mod native;
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
pub(crate) use native::{Publication, Sources};

/// Opening a resource fetches and verifies its digest before returning.
#[block(name = "foxfire.artifact", version = 2, config = ArtifactConfig, state = ArtifactState)]
pub trait Artifact {
    /// Read up to 65536 bytes of this version, starting at a byte offset.
    fn read(offset: u64) -> Result<ArtifactPage, ArtifactError>;
}

/// Select a digest from the specified transcript, including earlier versions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ArtifactConfig {
    pub transcript: ConversationId,
    pub id: String,
}

/// Metadata for a verified resource. Its handle closes on transcript revocation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactState {
    pub version: ArtifactConfig,
    pub media_type: String,
    pub length: u64,
}

/// A bounded byte range. Follow `next` until it is absent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactPage {
    pub bytes: Vec<u8>,
    pub next: Option<u64>,
}

/// A resource read could not be completed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Error)]
#[serde(rename_all = "camelCase")]
pub enum ArtifactError {
    #[error("artifact unavailable")]
    Unavailable,
    #[error("offset exceeds artifact length")]
    InvalidOffset,
}
