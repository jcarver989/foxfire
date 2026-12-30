//! Revision-pinned reads and live updates of the agent's ACP conversation.

use foxfire_acp::conversation::{ConversationId, ConversationPatch, Revision};
use foxfire_runtime::BlockEvent;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[cfg(feature = "client")]
mod client;
#[cfg(feature = "client")]
pub use client::*;

#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
mod native;
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
pub(super) use native::History;
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
pub use native::TranscriptDetail;

/// Opaque continuation; pass back unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PageCursor {
    transcript: ConversationId,
    revision: Revision,
    offset: usize,
}

/// Concatenate the items from all pages before applying live changes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HistoryPage {
    pub patch: ConversationPatch,
    pub next: Option<PageCursor>,
}

/// Apply only to the indicated revision. A generation change requires a fresh snapshot.
#[derive(BlockEvent, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[event(name = "foxfire.agent.transcript_delta")]
pub struct TranscriptDelta {
    pub patch: ConversationPatch,
}
