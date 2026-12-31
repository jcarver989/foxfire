use super::commands::{self, CommandError};
use super::{BlockSession, Outcome};
use crate::agent::{Agent, AgentError, AgentExt, Delivery};
use agent_client_protocol::v2::schema::IdempotencyKey;
use foxfire_core::command::{Reply, RequestId};
use foxfire_core::composer::submission::Submission;
use foxfire_core::session_core::{SubmissionSource as Source, ViewInput};
use foxfire_runtime::{BlockHandle, BlockId, CallError, RuntimeError};
use std::mem;

/// A submission this view sent and has not seen the agent take or reject.
#[derive(Clone, Debug)]
pub(super) struct Unsettled {
    key: IdempotencyKey,
    origin: Option<RequestId>,
    draft: Submission,
    source: Source,
    stage: Stage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Unsent,
    InFlight,
    // A lookup can race the watch. Never check twice against the same revision.
    Queued(Option<u64>),
}

/// The view's answer to one attempt at sending a submission.
pub(super) struct Sent {
    key: IdempotencyKey,
    checked: Option<u64>,
    result: Result<Delivery, CommandError>,
}

impl Unsettled {
    pub(super) fn new(origin: Option<RequestId>, mut draft: Submission, source: Source) -> Self {
        let key = draft.idempotency_key.take().unwrap_or_else(IdempotencyKey::generate);
        Self { key, origin, draft, source, stage: Stage::Unsent }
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
        Outcome::Sent(Sent { key: self.key, result, checked: None })
    }

    fn restore(self) -> ViewInput {
        ViewInput::Reply(self.origin, Reply::SubmissionRestored(self.draft))
    }
}

impl BlockSession {
    pub(super) fn submit(&mut self, submission: Unsettled) {
        if self.unsettled.iter().any(|pending| pending.key == submission.key) {
            return;
        }
        self.queue.push_back(Box::pin(async { Outcome::Begin }));
        self.unsettled.push(submission);
    }

    // Only a command that never reached the front of the queue is safe to send after detach.
    pub(super) fn begin(&mut self) {
        let Some(draft) = self.unsettled.iter_mut().find(|s| s.stage == Stage::Unsent) else { return };
        draft.stage = Stage::InFlight;
        let agent = self.agent.as_ref().ok().map(|agent| agent.feed.agent.clone());
        self.queue.push_front(Box::pin(draft.clone().send(agent)));
    }

    pub(super) fn sent(&mut self, Sent { key, checked, result }: Sent) {
        let Some(index) = self.unsettled.iter().position(|s| s.key == key) else { return };
        let embedded = self.embedded();
        let pending = &mut self.unsettled[index];
        if pending.source == Source::Review
            && (result.is_ok() || matches!(result, Err(CommandError::Agent(CallError::Domain(AgentError::Rejected)))))
        {
            self.ready.push_back(ViewInput::Reply(pending.origin, Reply::ReviewSubmitted));
            pending.source = Source::Composer;
        }
        match result {
            Err(CommandError::Agent(CallError::Runtime(RuntimeError::TransportLost))) if !embedded => return,
            Ok(Delivery::Queued) if !embedded => {
                pending.stage = Stage::Queued(checked);
                self.settle();
                return;
            }
            _ => {}
        }
        let submission = self.unsettled.remove(index);
        if let Err(error) = result {
            if submission.source != Source::Review || checked.is_some() {
                self.ready.push_back(submission.restore());
            }
            if !matches!(error, CommandError::Agent(CallError::Domain(AgentError::Rejected))) {
                self.ready.push_back(ViewInput::Failed(error.to_string()));
            }
        }
    }

    pub(super) fn settle(&mut self) {
        let Ok(agent) = &self.agent else { return };
        let snapshot = agent.state.current();
        for pending in &mut self.unsettled {
            let Stage::Queued(last) = pending.stage else { continue };
            let checked = Some(snapshot.revision);
            if last == checked
                || (pending.source != Source::Review
                    && snapshot.state.queued.iter().any(|q| q.idempotency_key == pending.key.as_ref()))
            {
                continue;
            }
            pending.stage = Stage::InFlight;
            let key = pending.key.clone();
            let handle = agent.feed.agent.clone();
            self.queue.push_back(Box::pin(async move {
                let result = handle
                    .delivery(key.to_string())
                    .await
                    .map_err(CommandError::from)
                    .and_then(|delivery| delivery.ok_or(CommandError::UnknownDelivery));
                Outcome::Sent(Sent { key, checked, result })
            }));
        }
    }

    pub(super) fn recover(&mut self, agent: Option<BlockId>, unsettled: Vec<Unsettled>) {
        if unsettled.is_empty() {
            return;
        }
        if self.agent_id.is_some() && self.agent_id == agent {
            for mut draft in unsettled {
                if draft.stage == Stage::Unsent {
                    self.submit(draft);
                } else {
                    draft.stage = Stage::Queued(None);
                    self.unsettled.push(draft);
                }
            }
            self.settle();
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
