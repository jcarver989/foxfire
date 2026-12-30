use std::sync::Arc;

use foxfire_acp::conversation::{
    Conversation, ConversationContent, ConversationId, ConversationItem, NoticeLevel, Revision,
};
use uuid::Uuid;

use super::super::AgentError;
use super::{
    ArtifactReference, ChildTranscript, HistoryPage, Message, MessageContent, PageCursor, TranscriptChange,
    TranscriptDelta, TranscriptId, TranscriptRevision,
};

#[derive(Default)]
pub(in crate::agent) struct History {
    source: Option<(ConversationId, Revision)>,
    transcript: TranscriptId,
    revision: TranscriptRevision,
    messages: Vec<Arc<Message>>,
    // Only a multi-page read pins a snapshot. Newer readers can evict the previous pin.
    pin: Option<(TranscriptRevision, Vec<Arc<Message>>)>,
}

impl History {
    pub(in crate::agent) fn new() -> Self {
        Self { transcript: TranscriptId(Uuid::new_v4().to_string()), ..Self::default() }
    }

    pub(in crate::agent) fn transcript(&self) -> TranscriptId {
        self.transcript.clone()
    }

    pub(in crate::agent) fn revision(&self) -> TranscriptRevision {
        self.revision
    }

    pub(in crate::agent) fn update(&mut self, conversation: &Conversation) -> Option<TranscriptDelta> {
        let source = (conversation.id(), conversation.revision());
        if self.source == Some(source) {
            return None;
        }
        if self.source.is_some_and(|(id, rev)| id != source.0 || rev > source.1) {
            *self = Self::new();
        }
        let switched = self.source.is_none();
        let from = self.revision;
        let mut changes = Vec::new();
        if switched {
            // A generation change requires a snapshot, not a broadcast of the entire session.
            self.messages = conversation.items().iter().map(|item| Arc::new(project(item))).collect();
        } else {
            let (_, after) = self.source?;
            for index in conversation.changed_indices(after) {
                let item = &conversation.items()[index];
                if let Some(old) = self.messages.get_mut(index)
                    && item.is_open()
                    && item.replacement_revision() <= after
                    && let Some(body) = Arc::make_mut(old).content.streamed_text()
                    && let Some(text) = item.text()
                {
                    let suffix = &text[body.len()..];
                    body.push_str(suffix);
                    changes.push(TranscriptChange::Append { index, text: suffix.into() });
                    continue;
                }
                let message = project(item);
                if let Some(old) = self.messages.get_mut(index) {
                    if **old == message {
                        continue;
                    }
                    *old = Arc::new(message.clone());
                } else {
                    self.messages.push(Arc::new(message.clone()));
                }
                changes.push(TranscriptChange::Set { index, message });
            }
        }
        self.source = Some(source);
        if !switched && changes.is_empty() {
            return None;
        }
        self.revision.0 += 1;
        Some(TranscriptDelta { transcript: self.transcript(), from, to: self.revision, changes })
    }

    pub(in crate::agent) fn page(
        &mut self,
        cursor: Option<PageCursor>,
        limit: Option<u32>,
    ) -> Result<HistoryPage, AgentError> {
        let limit = limit.unwrap_or(100) as usize;
        if !(1..=500).contains(&limit) {
            return Err(AgentError::InvalidInput);
        }
        if cursor.is_none()
            && limit < self.messages.len()
            && self.pin.as_ref().is_none_or(|(rev, _)| *rev != self.revision)
        {
            self.pin = Some((self.revision, self.messages.clone()));
        }
        let (messages, revision, start) = match cursor {
            None => (&self.messages, self.revision, 0),
            Some(cursor) => {
                let Some((revision, messages)) = &self.pin else { return Err(AgentError::StaleCursor) };
                if cursor.transcript != self.transcript || cursor.revision != *revision {
                    return Err(AgentError::StaleCursor);
                }
                let offset = usize::try_from(cursor.offset).map_err(|_| AgentError::InvalidInput)?;
                if offset == 0 || offset >= messages.len() {
                    return Err(AgentError::InvalidInput);
                }
                (messages, *revision, offset)
            }
        };
        let end = (start + limit).min(messages.len());
        Ok(HistoryPage {
            transcript: self.transcript(),
            revision,
            next: (end < messages.len()).then(|| PageCursor {
                transcript: self.transcript(),
                revision,
                offset: end as u64,
            }),
            messages: messages[start..end].iter().map(|m| (**m).clone()).collect(),
        })
    }
}

fn project(item: &ConversationItem) -> Message {
    let text = || item.text().unwrap_or_default().into_owned();
    let content = match item.content() {
        ConversationContent::User(_) => MessageContent::User { text: text() },
        ConversationContent::Assistant(_) => MessageContent::Assistant { text: text() },
        ConversationContent::Thought(_) => MessageContent::Thought { text: text() },
        ConversationContent::Notice(notice) => {
            MessageContent::Notice { text: notice.text.clone(), error: notice.level == NoticeLevel::Error }
        }
        ConversationContent::Tool(tool) => MessageContent::Tool {
            title: tool.title().into(),
            status: tool.status,
            agents: tool
                .sub_agents
                .iter()
                .map(|child| ChildTranscript {
                    session: child.session_id().0.to_string(),
                    title: child.title().map(String::from),
                    status: child.status(),
                    messages: child.items().iter().map(project).collect(),
                })
                .collect(),
        },
        ConversationContent::Artifact(set) => MessageContent::Artifacts {
            items: set
                .members()
                .map(|artifact| ArtifactReference {
                    slot: artifact.slot.as_str().into(),
                    version: artifact.version,
                    versions: artifact.versions.iter().map(ToString::to_string).collect(),
                    id: artifact.id.to_string(),
                    title: artifact.title.clone(),
                })
                .collect(),
        },
    };
    Message { protocol_id: item.protocol_id().map(String::from), open: item.is_open(), content }
}
