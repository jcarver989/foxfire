use foxfire_acp::conversation::{Conversation, ConversationId, ConversationPatch, Revision};
#[cfg(feature = "session")]
use foxfire_runtime::StreamError;
use foxfire_runtime::{BlockHandle, CallError, Events, RuntimeError, WatchError};
#[cfg(not(target_arch = "wasm32"))]
use futures::future::BoxFuture;
#[cfg(target_arch = "wasm32")]
use futures::future::LocalBoxFuture as BoxFuture;
use futures::{FutureExt, StreamExt};
use thiserror::Error;

use super::super::{Agent, AgentError, AgentExt};
use super::{HistoryPage, TranscriptDelta};

/// Failure to establish a consistent local transcript.
#[derive(Debug, Error)]
pub enum TranscriptSyncError {
    #[error(transparent)]
    Subscribe(#[from] RuntimeError),
    #[error(transparent)]
    History(#[from] CallError<AgentError>),
    #[error(transparent)]
    Watch(#[from] WatchError),
    #[error("could not catch up with the transcript after repeated snapshots")]
    Behind,
}

impl TranscriptSyncError {
    /// Whether the connection failed rather than the agent, which may still be running.
    #[cfg(feature = "session")]
    pub(crate) fn is_transport_lost(&self) -> bool {
        matches!(
            self,
            Self::Subscribe(RuntimeError::TransportLost)
                | Self::History(CallError::Runtime(RuntimeError::TransportLost))
                | Self::Watch(WatchError::Stream(StreamError::TransportLost))
        )
    }
}

/// A live replica. Dropping it releases its subscription.
pub struct TranscriptSync {
    feed: TranscriptFeed,
    view: Conversation,
}

pub(crate) struct TranscriptFeed {
    pub(crate) agent: BlockHandle<Agent>,
    pub(crate) id: ConversationId,
    revision: Revision,
    events: Option<Events<TranscriptDelta>>,
    recovery: Option<BoxFuture<'static, Result<TranscriptSync, TranscriptSyncError>>>,
    reads: usize,
}

impl TranscriptSync {
    /// Subscribe before reading the first page, then replay concurrent edits.
    pub async fn attach(agent: &BlockHandle<Agent>) -> Result<Self, TranscriptSyncError> {
        let mut reads = 0;
        'retry: for _ in 0..4 {
            let mut events = agent.events::<TranscriptDelta>().await?;
            reads += 1;
            let HistoryPage { mut patch, mut next } = match agent.history(None, None).await {
                Err(CallError::Domain(AgentError::StaleCursor)) => continue 'retry,
                result => result?,
            };
            while let Some(cursor) = next {
                if cursor.offset == 0
                    || cursor.transcript != patch.id()
                    || cursor.revision != patch.revision()
                    || cursor.offset != patch.items.len()
                {
                    continue 'retry;
                }
                reads += 1;
                let page = match agent.history(Some(cursor), None).await {
                    Err(CallError::Domain(AgentError::StaleCursor)) => continue 'retry,
                    result => result?,
                };
                if page.patch.from.is_some()
                    || page.patch.append.is_some()
                    || page.patch.id() != patch.id()
                    || page.patch.revision() != patch.revision()
                    || page.patch.items.is_empty()
                {
                    continue 'retry;
                }
                patch.items.extend(page.patch.items);
                next = page.next;
            }
            let Ok(mut view) = Conversation::try_from(patch) else { continue 'retry };
            for _ in 0..=256 {
                match events.next().now_or_never() {
                    None => {
                        let feed = TranscriptFeed {
                            agent: agent.clone(),
                            id: view.id(),
                            revision: view.revision(),
                            events: Some(events),
                            recovery: None,
                            reads,
                        };
                        return Ok(Self { feed, view });
                    }
                    Some(Some(Ok(event))) => {
                        if !event.data.apply(&mut view) {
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
        self.feed.reads
    }

    /// The current snapshot, including all live edits applied so far.
    pub fn conversation(&self) -> &Conversation {
        &self.view
    }

    #[cfg(feature = "session")]
    pub(crate) fn into_parts(self) -> (TranscriptFeed, Conversation) {
        (self.feed, self.view)
    }

    /// Wait for an edit or replace the replica after loss or a session switch.
    pub async fn changed(&mut self) -> Result<(), TranscriptSyncError> {
        if let Some(snapshot) = self.feed.changed(|patch| self.view.apply_patch(patch)).await? {
            self.view = snapshot;
        }
        Ok(())
    }
}

impl TranscriptFeed {
    #[cfg(feature = "session")]
    pub(crate) fn resync(&mut self) {
        self.events = None;
    }

    /// Pass edits to the owner of the replica. Only recovery constructs a new snapshot.
    pub(crate) async fn changed(
        &mut self,
        apply: impl FnOnce(ConversationPatch) -> bool,
    ) -> Result<Option<Conversation>, TranscriptSyncError> {
        if let Some(events) = &mut self.events {
            while let Some(Ok(event)) = events.next().await {
                let patch = event.data.patch;
                if patch.id() != self.id || patch.from.is_none() {
                    break;
                }
                let revision = patch.revision();
                if revision <= self.revision {
                    continue;
                }
                if patch.from != Some(self.revision) || !apply(patch) {
                    break;
                }
                self.revision = revision;
                return Ok(None);
            }
        }
        // Keep recovery pending even if cancelled while fetching.
        self.events = None;
        let recovery = self.recovery.get_or_insert_with(|| {
            let agent = self.agent.clone();
            Box::pin(async move { TranscriptSync::attach(&agent).await })
        });
        let result = recovery.await;
        self.recovery = None;
        let mut fresh = result?;
        fresh.feed.reads += self.reads;
        *self = fresh.feed;
        Ok(Some(fresh.view))
    }
}

impl TranscriptDelta {
    fn apply(self, view: &mut Conversation) -> bool {
        self.patch.id() == view.id()
            && self.patch.from.is_some()
            && (self.patch.revision() <= view.revision() || view.apply_patch(self.patch))
    }
}
