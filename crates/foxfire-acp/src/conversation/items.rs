use crate::artifact::ArtifactSet;
use crate::content::{block_text, display_block, display_content_blocks, map_content_blocks_to_text};
use agent_client_protocol::v2::schema as acp;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::io::{self, Write};
use std::sync::atomic::{AtomicU64, Ordering};

use super::tool_calls::ToolCall;

/// Id for one generation of a [`super::Conversation`]'s items.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, JsonSchema)]
pub struct ConversationId(u64);

/// Id for an item within one [`ConversationId`].
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, JsonSchema)]
pub struct ConversationItemId(pub(super) u64);

#[derive(Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, JsonSchema)]
pub struct Revision(pub(super) u64);

impl Revision {
    pub fn value(self) -> u64 {
        self.0
    }
}

/// Whether an item can still change. Items are sealed once their turn ends or,
/// for a tool call, once it and its sub-agents reach a terminal status.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ItemState {
    Open,
    Sealed,
}

/// Content an item holds
#[derive(Deserialize, Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(tag = "kind", content = "content", rename_all = "snake_case")]
pub enum ConversationContent {
    User(Vec<acp::ContentBlock>),
    Assistant(Vec<acp::ContentBlock>),
    Thought(Vec<acp::ContentBlock>),
    Tool(ToolCall),
    /// Information from the host rather than the agent.
    Notice(Notice),
    Artifact(ArtifactSet),
}

#[derive(Deserialize, Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(rename = "ConversationNotice")]
pub struct Notice {
    pub level: NoticeLevel,
    pub text: String,
}

#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NoticeLevel {
    Info,
    Error,
}

/// An item keeps its `id` for the life of the conversation; `revision` advances whenever it changes.
#[derive(Deserialize, Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConversationItem {
    pub(super) id: ConversationItemId,
    pub(super) message_id: Option<acp::MessageId>,
    revision: Revision,
    #[serde(default)]
    replacement_revision: Revision,
    pub(super) state: ItemState,
    #[serde(flatten)]
    pub(super) content: ConversationContent,
}

impl ConversationItem {
    pub(super) fn text_suffix(&self, start: usize) -> Option<acp::ContentChunk> {
        let (ConversationContent::Assistant(blocks) | ConversationContent::Thought(blocks)) = &self.content else {
            return None;
        };
        let acp::ContentBlock::Text(last) = blocks.last()? else { return None };
        Some(acp::ContentChunk::new(last.text.get(start..)?.into(), self.message_id.clone()?))
    }

    pub(super) fn redact(&mut self) {
        match &mut self.content {
            ConversationContent::Tool(tool) => tool.redact(),
            ConversationContent::User(blocks)
            | ConversationContent::Assistant(blocks)
            | ConversationContent::Thought(blocks) => {
                for block in blocks {
                    match block {
                        acp::ContentBlock::Text(text) => {
                            text.meta = None;
                            if let Some(annotations) = &mut text.annotations {
                                annotations.meta = None;
                            }
                        }
                        acp::ContentBlock::Resource(_) => *block = display_block(block),
                        acp::ContentBlock::ResourceLink(link) if link.uri.starts_with("file:") => {
                            *block = format!("[Resource: {}]", link.name).into();
                        }
                        _ => *block = block_text(block).into_owned().into(),
                    }
                }
            }
            ConversationContent::Notice(_) | ConversationContent::Artifact(_) => {}
        }
    }

    /// The bytes this item takes as JSON.
    pub fn encoded_len(&self) -> usize {
        encoded_len(self)
    }

    pub(super) fn shorten(&mut self, limit: usize) {
        if self.encoded_len() <= limit {
            return;
        }
        // Leave space for JSON escaping and the rest of the item. If a typed preview
        // still cannot fit, omit its body rather than repeatedly re-encoding it.
        let longest = (limit / 3).min(64 * 1024);
        match &mut self.content {
            ConversationContent::Tool(tool) => tool.shorten(longest),
            ConversationContent::User(blocks)
            | ConversationContent::Assistant(blocks)
            | ConversationContent::Thought(blocks) => {
                for block in blocks {
                    match block {
                        acp::ContentBlock::Text(text) => {
                            shorten_text(&mut text.text, longest);
                            if (text.meta.is_some() || text.annotations.is_some()) && encoded_len(text) > longest {
                                text.meta = None;
                                text.annotations = None;
                            }
                        }
                        _ if encoded_len(block) > longest => *block = SHORTENED.into(),
                        _ => {}
                    }
                }
            }
            ConversationContent::Notice(notice) => shorten_text(&mut notice.text, longest),
            ConversationContent::Artifact(set) => {
                for artifact in set.members_mut() {
                    shorten_text(&mut artifact.title, longest);
                }
            }
        }
        if self.encoded_len() <= limit {
            return;
        }
        match &mut self.content {
            ConversationContent::Tool(tool) => {
                tool.sub_agents.clear();
                tool.redact();
            }
            ConversationContent::User(blocks)
            | ConversationContent::Assistant(blocks)
            | ConversationContent::Thought(blocks) => *blocks = vec![SHORTENED.into()],
            ConversationContent::Notice(notice) => notice.text = SHORTENED.into(),
            ConversationContent::Artifact(set) => {
                for artifact in set.members_mut() {
                    artifact.comments.clear();
                }
            }
        }
    }

    pub fn id(&self) -> ConversationItemId {
        self.id
    }

    pub fn message_id(&self) -> Option<&acp::MessageId> {
        self.message_id.as_ref()
    }

    /// The id every client of the session knows this item by, which a host's own notices lack.
    pub fn protocol_id(&self) -> Option<&str> {
        match &self.content {
            ConversationContent::Tool(tool) => Some(tool.id()),
            _ => self.message_id.as_ref().map(|id| id.0.as_ref()),
        }
    }

    pub fn revision(&self) -> Revision {
        self.revision
    }

    pub fn replacement_revision(&self) -> Revision {
        self.replacement_revision
    }

    pub fn state(&self) -> ItemState {
        self.state
    }

    pub fn content(&self) -> &ConversationContent {
        &self.content
    }

    pub fn text(&self) -> Option<Cow<'_, str>> {
        match &self.content {
            ConversationContent::User(blocks) => Some(match blocks.as_slice() {
                [] | [acp::ContentBlock::Text(_)] => plain_text(blocks),
                blocks => Cow::Owned(map_content_blocks_to_text(&display_content_blocks(blocks))),
            }),
            ConversationContent::Assistant(blocks) | ConversationContent::Thought(blocks) => Some(plain_text(blocks)),
            ConversationContent::Notice(notice) => Some(Cow::Borrowed(&notice.text)),
            ConversationContent::Tool(_) | ConversationContent::Artifact(_) => None,
        }
    }

    pub fn is_open(&self) -> bool {
        self.state == ItemState::Open
    }

    pub(super) fn new(
        id: ConversationItemId,
        revision: Revision,
        state: ItemState,
        content: ConversationContent,
    ) -> Self {
        Self { id, message_id: None, revision, replacement_revision: revision, state, content }
    }

    pub(super) fn touch(&mut self, revision: Revision, rewrites: bool) {
        if rewrites {
            self.replacement_revision = revision;
        }
        self.revision = revision;
    }
}

impl Default for ConversationId {
    fn default() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MessageRole {
    User,
    Assistant,
    Thought,
}

impl MessageRole {
    pub(super) fn content(self, blocks: Vec<acp::ContentBlock>) -> ConversationContent {
        match self {
            Self::User => ConversationContent::User(blocks),
            Self::Assistant => ConversationContent::Assistant(blocks),
            Self::Thought => ConversationContent::Thought(blocks),
        }
    }

    pub(super) fn blocks_mut(self, content: &mut ConversationContent) -> Option<&mut Vec<acp::ContentBlock>> {
        match (self, content) {
            (Self::User, ConversationContent::User(blocks))
            | (Self::Assistant, ConversationContent::Assistant(blocks))
            | (Self::Thought, ConversationContent::Thought(blocks)) => Some(blocks),
            _ => None,
        }
    }
}

pub(super) fn append_block(blocks: &mut Vec<acp::ContentBlock>, block: &acp::ContentBlock) -> bool {
    match (blocks.last_mut(), block) {
        (_, acp::ContentBlock::Text(text)) if text.text.is_empty() => false,
        (Some(acp::ContentBlock::Text(last)), acp::ContentBlock::Text(text)) => {
            last.text.push_str(&text.text);
            true
        }
        _ => {
            blocks.push(block.clone());
            true
        }
    }
}

impl Revision {
    pub(super) fn advance(&mut self) -> Self {
        self.0 = self.0.saturating_add(1);
        *self
    }
}

const SHORTENED: &str = "… [shortened]";

struct ByteCount(usize);

impl Write for ByteCount {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self.0.saturating_add(bytes.len());
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Compact JSON byte count, treating an encoding failure as unbounded.
pub fn encoded_len<T: Serialize>(value: &T) -> usize {
    let mut length = ByteCount(0);
    serde_json::to_writer(&mut length, value).map_or(usize::MAX, |()| length.0)
}

pub(super) fn shorten_text(text: &mut String, longest: usize) {
    if text.len() > longest {
        text.truncate(text.floor_char_boundary(longest.saturating_sub(SHORTENED.len())));
        text.push_str(SHORTENED);
    }
}

fn plain_text(blocks: &[acp::ContentBlock]) -> Cow<'_, str> {
    match blocks {
        [] => Cow::Borrowed(""),
        [acp::ContentBlock::Text(text)] => Cow::Borrowed(&text.text),
        blocks => Cow::Owned(map_content_blocks_to_text(blocks)),
    }
}
