use super::commands::{self, CommandError};
use super::{BlockSession, Outcome, SessionLease};
use crate::agent::{Agent, AgentError, AgentExt, Delivery, PromptSettled};
use agent_client_protocol::v2::schema::IdempotencyKey;
use foxfire_core::command::{Reply, RequestId};
use foxfire_core::composer::submission::Submission;
use foxfire_core::session_core::ViewInput;
use foxfire_runtime::{BlockHandle, BlockId, CallError, RuntimeError};
use std::mem;

/// A submission this view sent and has not seen the agent take or reject.
#[derive(Clone, Debug)]
pub(super) struct Unsettled {
    key: IdempotencyKey,
    origin: Option<RequestId>,
    /// Without its key, which the host never sends to the agent twice.
    draft: Submission,
    source: Source,
    acknowledged: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Source {
    Composer,
    Suggestion(u64),
    Review,
}

/// The view's answer to one attempt at sending a submission.
pub(super) struct Sent {
    key: IdempotencyKey,
    result: Result<Delivery, CommandError>,
}

impl Unsettled {
    pub(super) fn new(origin: Option<RequestId>, mut draft: Submission, source: Source) -> Self {
        let key = draft.idempotency_key.take().unwrap_or_else(IdempotencyKey::generate);
        Self { key, origin, draft, source, acknowledged: false }
    }

    async fn send(self, agent: Option<BlockHandle<Agent>>) -> Outcome {
        let key = self.key.to_string();
        let result = match (agent, self.source) {
            (None, _) => Err(CommandError::Unavailable),
            (Some(agent), Source::Suggestion(id)) => {
                agent.suggest(id, self.draft.meta, Some(key)).await.map_err(CommandError::from)
            }
            (Some(agent), Source::Composer | Source::Review) => commands::submit(&agent, self.draft, key).await,
        };
        Outcome::Sent(Sent { key: self.key, result })
    }

    /// Tell a review that its feedback was handed over, once.
    fn acknowledge(&mut self) -> Option<ViewInput> {
        let first = !mem::replace(&mut self.acknowledged, true);
        (first && self.source == Source::Review).then(|| ViewInput::Reply(self.origin, Reply::ReviewSubmitted))
    }

    fn restore(self) -> ViewInput {
        ViewInput::Reply(self.origin, Reply::SubmissionRestored(self.draft))
    }

    /// Give back what was never sent. A review still open keeps its own draft.
    fn fail(self, error: &str) -> Vec<ViewInput> {
        let failed = ViewInput::Failed(error.to_owned());
        if self.source == Source::Review && !self.acknowledged { vec![failed] } else { vec![self.restore(), failed] }
    }
}

impl BlockSession {
    pub(super) fn submit(&mut self, submission: Unsettled) {
        let agent = self.agent.as_ref().ok().map(|agent| agent.feed.agent.clone());
        self.queue.push_back(Box::pin(submission.clone().send(agent)));
        self.unsettled.push(submission);
    }

    pub(super) fn sent(&mut self, Sent { key, result }: Sent) {
        let Some(index) = self.unsettled.iter().position(|submission| submission.key == key) else { return };
        match result {
            Ok(delivery) => {
                self.ready.extend(self.unsettled[index].acknowledge());
                if delivery == Delivery::Accepted || self.embedded() {
                    self.unsettled.remove(index);
                }
            }
            // The host may have it. The next connection to the same agent finds out.
            Err(CommandError::Agent(CallError::Runtime(RuntimeError::TransportLost))) if !self.embedded() => {}
            Err(CommandError::Agent(CallError::Domain(AgentError::Rejected))) => {
                let submission = self.unsettled.remove(index);
                self.ready.push_back(submission.restore());
            }
            Err(error) => {
                let submission = self.unsettled.remove(index);
                self.ready.extend(submission.fail(&error.to_string()));
            }
        }
    }

    /// Act on what the agent did with this view's submissions since the last update.
    /// An embedded agent gives back what it rejects by itself.
    pub(super) fn settle(&mut self) {
        let embedded = self.embedded();
        let Ok(agent) = &mut self.agent else { return };
        let missed = mem::take(&mut agent.missed_settlements);
        for PromptSettled { idempotency_key, accepted } in mem::take(&mut agent.settled) {
            let Some(index) = self.unsettled.iter().position(|sent| *sent.key.to_string() == idempotency_key) else {
                continue;
            };
            let mut submission = self.unsettled.remove(index);
            self.ready.extend(submission.acknowledge());
            if !accepted && !embedded {
                self.ready.push_back(submission.restore());
            }
        }
        if missed {
            self.resubmit();
        }
    }

    /// Repeating a submission under its key tells what became of it, and sends it only if it never arrived.
    fn resubmit(&mut self) {
        for submission in mem::take(&mut self.unsettled) {
            self.submit(submission);
        }
    }

    /// Pick up the submissions of the connection before this one.
    pub(super) fn recover(&mut self, agent: Option<BlockId>, unsettled: Vec<Unsettled>) {
        if unsettled.is_empty() {
            return;
        }
        if self.agent_id.is_some() && self.agent_id == agent {
            self.unsettled = unsettled;
            self.resubmit();
        } else {
            self.ready.extend(unsettled.into_iter().map(Unsettled::restore));
            let message = "The agent restarted before confirming your last prompt. Check the conversation before sending it again.";
            self.ready.push_back(ViewInput::Failed(message.into()));
        }
    }

    /// Give back everything the agent held when it went away.
    pub(super) fn restore_unsettled(&mut self) {
        self.ready.extend(mem::take(&mut self.unsettled).into_iter().map(Unsettled::restore));
    }
}

impl SessionLease {
    /// Keep only what a view of any endpoint can use: the submissions to recover.
    #[cfg(feature = "websocket")]
    pub(super) fn into_unsettled(self) -> Self {
        Self { agent: self.agent, unsettled: self.unsettled, ..Self::default() }
    }

    #[cfg(feature = "websocket")]
    pub(super) fn forget_unsettled(&mut self) {
        self.unsettled.clear();
    }
}
