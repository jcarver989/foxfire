use foxfire_acp::conversation::{Conversation, ConversationId, ConversationItem, ConversationPatch, Revision};
use std::mem;

use super::super::AgentError;
use super::{HistoryPage, PageCursor, TranscriptDelta};

pub(in crate::agent) struct History {
    private: bool,
    published: (ConversationId, Revision),
    pin: Option<(ConversationPatch, Vec<ConversationItem>)>,
}

impl History {
    pub(in crate::agent) fn new(conversation: &Conversation) -> Self {
        Self { private: false, published: (conversation.id(), conversation.revision()), pin: None }
    }

    /// Only the in-process, single-view runtime retains host tool details and local media.
    pub(in crate::agent) fn private(conversation: &Conversation) -> Self {
        Self { private: true, ..Self::new(conversation) }
    }

    fn visible(&self, patch: ConversationPatch) -> ConversationPatch {
        if self.private { patch } else { patch.for_sharing() }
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
            if conversation.items().len() <= limit {
                return Ok(HistoryPage { patch: self.visible(conversation.patch_since(None)), next: None });
            }
            if self.pin.as_ref().is_none_or(|(pin, _)| pin.revision() != conversation.revision()) {
                let mut patch = self.visible(conversation.patch_since(None));
                let items = mem::take(&mut patch.items);
                self.pin = Some((patch, items));
            }
            0
        };
        let (pin, items) = self.pin.as_ref().ok_or(AgentError::StaleCursor)?;
        let end = (start + limit).min(items.len());
        let next =
            (end < items.len()).then(|| PageCursor { transcript: pin.id(), revision: pin.revision(), offset: end });
        let mut patch = pin.clone();
        patch.items = items[start..end].to_vec();
        Ok(HistoryPage { patch, next })
    }
}
