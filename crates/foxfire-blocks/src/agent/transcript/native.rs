use foxfire_acp::conversation::{Conversation, ConversationId, ConversationItem, ConversationPatch, Revision};
use foxfire_runtime::MAX_FRAME_BYTES;
use std::mem;

use super::super::AgentError;
use super::{HistoryPage, PageCursor, TranscriptDelta};

/// Leave room in a transport frame for everything around the items.
const PAGE_BYTES: usize = MAX_FRAME_BYTES / 2;
const MESSAGE_BYTES: usize = MAX_FRAME_BYTES / 8 * 7;
const TOOL_BYTES: usize = MAX_FRAME_BYTES / 4;

/// How much of the conversation a shared host shows its clients.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TranscriptDetail {
    /// Omit tool inputs and outputs, embedded files and media, and private ACP metadata.
    #[default]
    Redacted,
    /// Include everything the agent sent, for clients trusted with the whole session.
    Full,
}

pub(in crate::agent) struct History {
    /// The in-process, single-view runtime has none: it retains even what a frame could not carry.
    detail: Option<TranscriptDetail>,
    published: (ConversationId, Revision),
    pin: Option<(ConversationPatch, Vec<ConversationItem>)>,
}

impl History {
    pub(in crate::agent) fn new(conversation: &Conversation, detail: Option<TranscriptDetail>) -> Self {
        Self { detail, published: (conversation.id(), conversation.revision()), pin: None }
    }

    /// Whether clients see the metadata that came with a prompt.
    pub(in crate::agent) fn shows_metadata(&self) -> bool {
        self.detail != Some(TranscriptDetail::Redacted)
    }

    fn visible(&self, patch: ConversationPatch) -> ConversationPatch {
        match self.detail {
            None => patch,
            Some(TranscriptDetail::Redacted) => patch.for_sharing().shorten(MESSAGE_BYTES, TOOL_BYTES),
            Some(TranscriptDetail::Full) => patch.shorten(MESSAGE_BYTES, TOOL_BYTES),
        }
    }

    /// How many of these items one page takes: always the first, so that readers make progress.
    fn page_len(&self, items: &[ConversationItem], limit: usize) -> usize {
        let items = &items[..limit.min(items.len())];
        if self.detail.is_none() {
            return items.len();
        }
        let mut bytes = 0;
        let fits = |item: &&ConversationItem| {
            bytes += item.encoded_len();
            bytes <= PAGE_BYTES
        };
        items.iter().take_while(fits).count().max(1).min(items.len())
    }

    pub(in crate::agent) fn update(&mut self, conversation: &Conversation) -> Option<TranscriptDelta> {
        let current = (conversation.id(), conversation.revision());
        let previous = mem::replace(&mut self.published, current);
        if previous == current {
            return None;
        }
        // A generation change invalidates cursors; don't broadcast the entire new history.
        let base = if previous.0 == conversation.id() {
            previous
        } else {
            self.pin = None;
            current
        };
        Some(TranscriptDelta { patch: self.visible(conversation.patch_since(Some(base))) })
    }

    pub(in crate::agent) fn page(
        &mut self,
        conversation: &Conversation,
        cursor: Option<PageCursor>,
        limit: Option<u32>,
    ) -> Result<HistoryPage, AgentError> {
        let limit = limit.unwrap_or(100) as usize;
        if !(1..=500).contains(&limit) {
            return Err(AgentError::InvalidInput);
        }
        let start = if let Some(cursor) = cursor {
            let Some((pin, items)) = &self.pin else { return Err(AgentError::StaleCursor) };
            if cursor.transcript != pin.id() || cursor.revision != pin.revision() {
                return Err(AgentError::StaleCursor);
            }
            if cursor.offset == 0 || cursor.offset >= items.len() {
                return Err(AgentError::InvalidInput);
            }
            cursor.offset
        } else {
            if self.pin.as_ref().is_none_or(|(pin, _)| pin.revision() != conversation.revision()) {
                let mut patch = self.visible(conversation.patch_since(None));
                if self.page_len(&patch.items, limit) == patch.items.len() {
                    return Ok(HistoryPage { patch, next: None });
                }
                let items = mem::take(&mut patch.items);
                self.pin = Some((patch, items));
            }
            0
        };
        let (pin, items) = self.pin.as_ref().ok_or(AgentError::StaleCursor)?;
        let end = start + self.page_len(&items[start..], limit);
        let next =
            (end < items.len()).then(|| PageCursor { transcript: pin.id(), revision: pin.revision(), offset: end });
        let mut patch = pin.clone();
        patch.items = items[start..end].to_vec();
        Ok(HistoryPage { patch, next })
    }
}
