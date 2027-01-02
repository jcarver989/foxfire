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

pub(in crate::agent) struct History {
    /// Embedded views need not fit their transcript into transport frames.
    bounded: bool,
    published: (ConversationId, Revision),
    pin: Option<(ConversationPatch, Vec<ConversationItem>)>,
}

impl History {
    pub(in crate::agent) fn new(conversation: &Conversation, bounded: bool) -> Self {
        Self { bounded, published: (conversation.id(), conversation.revision()), pin: None }
    }

    fn bounded_patch(&self, patch: ConversationPatch) -> ConversationPatch {
        if self.bounded { patch.shorten(PAGE_BYTES, TOOL_BYTES) } else { patch }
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
        let mut delta = TranscriptDelta { patch: self.bounded_patch(patch) };
        if self.bounded && encoded_len(&delta) > PAGE_BYTES {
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
                let mut patch = self.bounded_patch(conversation.patch_since(None));
                if patch.items.len() <= limit {
                    let page = HistoryPage { patch, next: None };
                    if !self.bounded || encoded_len(&page) <= PAGE_BYTES {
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
        if self.bounded {
            // Reserve the widest possible continuation before filling the empty JSON array.
            page.next = Some(cursor(end));
            page = fill_bounded(page, &items[start..end]);
        } else {
            page.patch.items = items[start..end].to_vec();
        }
        let offset = start + page.patch.items.len();
        page.next = (offset < items.len()).then(|| cursor(offset));
        if self.bounded && encoded_len(&page) > PAGE_BYTES {
            return Err(AgentError::InvalidInput);
        }
        Ok(page)
    }
}

fn fill_bounded(mut page: HistoryPage, items: &[ConversationItem]) -> HistoryPage {
    let mut remaining = PAGE_BYTES.saturating_sub(encoded_len(&page));
    for (index, item) in items.iter().enumerate() {
        let bytes = item.encoded_len().saturating_add(usize::from(index != 0));
        if bytes > remaining {
            if index == 0 {
                // A large plan can leave less space than the normal per-item budget.
                page.patch.items.push(item.clone());
                page.patch = page.patch.shorten(remaining, remaining);
            }
            break;
        }
        page.patch.items.push(item.clone());
        remaining -= bytes;
    }
    page
}
