//! Revision-pinned transcript reads and ordered, transcript-local edits.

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

/// Opaque generation, replaced even when reloading the same session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct TranscriptId(pub String);

/// Ordered only within a single transcript.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
pub struct TranscriptRevision(pub u64);

/// Opaque continuation; pass back unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PageCursor {
    transcript: TranscriptId,
    revision: TranscriptRevision,
    offset: u64,
}

/// Messages in conversation order at one revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HistoryPage {
    pub transcript: TranscriptId,
    pub revision: TranscriptRevision,
    pub messages: Vec<Message>,
    pub next: Option<PageCursor>,
}

/// A message's zero-based position is stable within its transcript.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub protocol_id: Option<String>,
    pub open: bool,
    pub content: MessageContent,
}

/// Display content independent of the upstream protocol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MessageContent {
    User { text: String },
    Assistant { text: String },
    Thought { text: String },
    Notice { text: String, error: bool },
    Tool { title: String, status: ToolState, agents: Vec<ChildTranscript> },
    Artifacts { items: Vec<ArtifactReference> },
}

pub use foxfire_acp::ToolStatus as ToolState;

#[cfg(feature = "client")]
impl MessageContent {
    fn streamed_text(&mut self) -> Option<&mut String> {
        match self {
            Self::Assistant { text } | Self::Thought { text } => Some(text),
            _ => None,
        }
    }
}

/// Child work owned by a tool call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ChildTranscript {
    pub session: String,
    pub title: Option<String>,
    pub status: Option<ToolState>,
    pub messages: Vec<Message>,
}

/// Metadata only; fetch artifact bytes separately.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactReference {
    pub slot: String,
    pub version: u32,
    /// Digests in publication order, including previous versions.
    pub versions: Vec<String>,
    pub id: String,
    pub title: String,
}

/// Edits are strictly increasing by index. Apply only at the indicated base revision.
/// A new transcript requires a snapshot, even when the change list is empty.
#[derive(BlockEvent, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[event(name = "foxfire.agent.transcript_delta")]
pub struct TranscriptDelta {
    pub transcript: TranscriptId,
    pub from: TranscriptRevision,
    pub to: TranscriptRevision,
    pub changes: Vec<TranscriptChange>,
}

/// Set replaces an existing position or adds the next message. Append extends text only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TranscriptChange {
    Set { index: usize, message: Message },
    Append { index: usize, text: String },
}
