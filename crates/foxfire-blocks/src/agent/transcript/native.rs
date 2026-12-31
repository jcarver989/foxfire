use foxfire_acp::conversation::{
    Conversation, ConversationId, ConversationItem, ConversationPatch, Revision, encoded_len,
};
use foxfire_runtime::MAX_FRAME_BYTES;
use std::mem;

use super::super::AgentError;
use super::{HistoryPage, PageCursor, TranscriptDelta};

/// Reserve the other half for the RPC or event envelope.
const PAGE_BYTES: usize = MAX_FRAME_BYTES / 2;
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
            Some(TranscriptDetail::Redacted) => patch.for_sharing().shorten(PAGE_BYTES, TOOL_BYTES),
            Some(TranscriptDetail::Full) => patch.shorten(PAGE_BYTES, TOOL_BYTES),
        }
    }

    pub(in crate::agent) fn update(&mut self, conversation: &Conversation) -> Option<ConversationPatch> {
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
        Some(conversation.patch_since(Some(base)))
    }

    pub(in crate::agent) fn delta(&self, patch: ConversationPatch) -> TranscriptDelta {
        let mut delta = TranscriptDelta { patch: self.visible(patch) };
        if self.detail.is_some() && encoded_len(&delta) > PAGE_BYTES {
            delta.patch = delta.patch.into_resync();
        }
        delta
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
                if patch.items.len() <= limit {
                    let page = HistoryPage { patch, next: None };
                    if self.detail.is_none() || encoded_len(&page) <= PAGE_BYTES {
                        return Ok(page);
                    }
                    patch = page.patch;
                }
                let items = mem::take(&mut patch.items);
                self.pin = Some((patch, items));
            }
            0
        };
        let (pin, items) = self.pin.as_ref().ok_or(AgentError::StaleCursor)?;
        let mut page = HistoryPage { patch: pin.clone(), next: None };
        let end = items.len().min(start + limit);
        let cursor = |offset| PageCursor { transcript: pin.id(), revision: pin.revision(), offset };
        if self.detail.is_none() {
            page.patch.items = items[start..end].to_vec();
        } else {
            // Reserve the widest possible continuation before filling the empty JSON array.
            page.next = Some(cursor(end));
            let mut remaining = PAGE_BYTES.saturating_sub(encoded_len(&page));
            for item in &items[start..end] {
                let first = page.patch.items.is_empty();
                let bytes = item.encoded_len().saturating_add(usize::from(!first));
                if bytes > remaining {
                    if first {
                        // A large plan can leave less space than the normal per-item budget.
                        page.patch.items.push(item.clone());
                        page.patch = page.patch.shorten(remaining, remaining);
                    }
                    break;
                }
                page.patch.items.push(item.clone());
                remaining -= bytes;
            }
        }
        let offset = start + page.patch.items.len();
        page.next = (offset < items.len()).then(|| cursor(offset));
        if self.detail.is_some() && encoded_len(&page) > PAGE_BYTES {
            return Err(AgentError::InvalidInput);
        }
        Ok(page)
    }
}
