use foxfire_runtime::{BlockHandle, CallError, Events, RuntimeError};
use futures::{FutureExt, StreamExt};
use std::collections::BTreeSet;
use thiserror::Error;

use super::super::{Agent, AgentError, AgentExt};
use super::{HistoryPage, Message, TranscriptChange, TranscriptDelta, TranscriptId, TranscriptRevision};

/// Failure to establish a consistent local transcript.
#[derive(Debug, Error)]
pub enum TranscriptSyncError {
    #[error(transparent)]
    Subscribe(#[from] RuntimeError),
    #[error(transparent)]
    History(#[from] CallError<AgentError>),
    #[error("could not catch up with the transcript after repeated snapshots")]
    Behind,
}

/// A live projection. Dropping it releases its subscription.
pub struct TranscriptSync {
    agent: BlockHandle<Agent>,
    view: HistoryPage,
    events: Option<Events<TranscriptDelta>>,
    reads: usize,
    dirty: Option<BTreeSet<usize>>,
}

impl TranscriptSync {
    /// Subscribe before reading the first page, then replay concurrent edits.
    pub async fn attach(agent: &BlockHandle<Agent>) -> Result<Self, TranscriptSyncError> {
        let mut reads = 0;
        'retry: for _ in 0..4 {
            // Events already buffers arrivals and reports overflow as terminal lag.
            let mut events = agent.events::<TranscriptDelta>().await?;
            let mut messages = Vec::new();
            let mut cursor = None;
            let mut view = loop {
                reads += 1;
                let mut page = match agent.history(cursor.clone(), None).await {
                    Err(CallError::Domain(AgentError::StaleCursor)) => continue 'retry,
                    result => result?,
                };
                if cursor.is_some_and(|c| c.transcript != page.transcript || c.revision != page.revision) {
                    continue 'retry;
                }
                let start = messages.len();
                messages.append(&mut page.messages);
                let Some(next) = page.next.take() else {
                    break HistoryPage { messages, ..page };
                };
                if next.transcript != page.transcript
                    || next.revision != page.revision
                    || next.offset != messages.len() as u64
                    || messages.len() == start
                {
                    continue 'retry;
                }
                cursor = Some(next);
            };
            for _ in 0..=256 {
                match events.next().now_or_never() {
                    None => return Ok(Self { agent: agent.clone(), view, events: Some(events), reads, dirty: None }),
                    Some(Some(Ok(event))) => {
                        if view.apply(event.data, None).is_none() {
                            continue 'retry;
                        }
                    }
                    _ => continue 'retry,
                }
            }
        }
        Err(TranscriptSyncError::Behind)
    }

    /// History page requests across initial synchronization and recovery.
    pub fn history_reads(&self) -> usize {
        self.reads
    }

    pub fn transcript(&self) -> &TranscriptId {
        &self.view.transcript
    }
    pub fn revision(&self) -> TranscriptRevision {
        self.view.revision
    }
    pub fn messages(&self) -> &[Message] {
        &self.view.messages
    }

    // A fresh snapshot invalidates every slot. Coalesce repeated edits until state catches up.
    pub(crate) fn take_changes(&mut self) -> impl Iterator<Item = (usize, &Message)> {
        let messages = &self.view.messages;
        let changes = self.dirty.replace(BTreeSet::new());
        let initial = if changes.is_none() { messages.len() } else { 0 };
        (0..initial).chain(changes.into_iter().flatten()).map(|i| (i, &messages[i]))
    }

    /// Wait for an edit or replace the projection after loss or a session switch.
    pub async fn changed(&mut self) -> Result<(), TranscriptSyncError> {
        if let Some(events) = &mut self.events {
            while let Some(Ok(event)) = events.next().await {
                match self.view.apply(event.data, self.dirty.as_mut()) {
                    Some(true) => return Ok(()),
                    Some(false) => {}
                    None => break,
                }
            }
        }
        // Keep recovery pending even if cancelled while fetching.
        self.events = None;
        let mut fresh = Self::attach(&self.agent).await?;
        fresh.reads += self.reads;
        *self = fresh;
        Ok(())
    }
}

impl HistoryPage {
    // None requires a fresh snapshot; duplicates don't wake the consumer.
    fn apply(&mut self, delta: TranscriptDelta, mut dirty: Option<&mut BTreeSet<usize>>) -> Option<bool> {
        if delta.transcript != self.transcript {
            return None;
        }
        if delta.to <= self.revision {
            return Some(false);
        }
        if delta.from != self.revision {
            return None;
        }
        let mut length = self.messages.len();
        let mut minimum = 0;
        for change in &delta.changes {
            let index = match *change {
                TranscriptChange::Set { index, .. } if index <= length => {
                    length = length.max(index + 1);
                    index
                }
                TranscriptChange::Append { index, .. } => {
                    self.messages.get_mut(index)?.content.streamed_text()?;
                    index
                }
                TranscriptChange::Set { .. } => return None,
            };
            if index < minimum {
                return None;
            }
            minimum = index + 1;
            if let Some(changed) = &mut dirty {
                changed.insert(index);
            }
        }
        for change in delta.changes {
            match change {
                TranscriptChange::Set { index, message } if index == self.messages.len() => self.messages.push(message),
                TranscriptChange::Set { index, message } => self.messages[index] = message,
                TranscriptChange::Append { index, text } => {
                    self.messages[index].content.streamed_text()?.push_str(&text);
                }
            }
        }
        self.revision = delta.to;
        Some(true)
    }
}
