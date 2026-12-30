use super::summary;
use crate::agent::{
    Agent, AgentState, CommandEntry, PromptSettled, QueuedPrompt, Setting, SuggestedPrompt, TranscriptFeed,
    TranscriptSync, TranscriptSyncError,
};
use crate::workspace::WorkspaceState;
use agent_client_protocol::v2::schema::{IdempotencyKey, SessionInfo};
use foxfire_acp::conversation::ConversationId;
use foxfire_core::command::{Reply, RequestId};
use foxfire_core::composer::submission::Submission;
use foxfire_core::elicitation::{ElicitationId, PendingElicitation};
use foxfire_core::session_core::{Effect, Projection, QueuedPrompt as WaitingPrompt, SessionViewConfig, ViewInput};
use foxfire_core::session_model::{SessionModel, SessionSetting};
use foxfire_runtime::{BlockHandle, BlockId, Client, Events, RuntimeError, Watch};
use futures::{FutureExt, StreamExt};
use std::future::pending;
use std::mem;
use std::path::Path;

pub(super) fn config(state: Option<&AgentState>, workspace: &WorkspaceState) -> SessionViewConfig {
    let (id, name, settings) = match state {
        Some(state) => (state.session_id.as_str(), state.name.as_str(), state.settings.clone()),
        None => ("remote", "Remote agent", Vec::new()),
    };
    SessionViewConfig {
        session_id: id.to_owned().into(),
        model: SessionModel::remote(name.to_owned(), settings, summary(workspace)),
    }
}

pub(super) type Connection = Result<Box<AgentUpdates>, String>;

const BATCH_SIZE: usize = 64;

pub(super) struct AgentUpdates {
    state: Watch<AgentState>,
    pub(super) feed: TranscriptFeed,
    pub(super) listing: Option<u64>,
    pending: Projection,
    previous: Option<ConversationId>,
    settings: Vec<Setting>,
    commands: Vec<CommandEntry>,
    suggestions: Vec<SuggestedPrompt>,
    /// Absent for an embedded view, which reads the whole drafts from its own agent.
    queued: Option<Vec<WaitingPrompt>>,
    settlements: Option<Events<PromptSettled>>,
    pub(super) settled: Vec<PromptSettled>,
    /// The stream fell behind, so some submissions may have settled unseen.
    pub(super) missed_settlements: bool,
    completed_turns: u64,
}

impl AgentUpdates {
    pub(super) async fn attach(client: &Client, id: Option<BlockId>) -> Result<Box<Self>, TranscriptSyncError> {
        let agent = client.attach::<Agent>(id.ok_or(RuntimeError::NotFound)?).await?;
        let mut updates = Self::subscribe(&agent).await?;
        updates.queued = Some(Vec::new());
        Ok(updates)
    }

    pub(super) async fn subscribe(agent: &BlockHandle<Agent>) -> Result<Box<Self>, TranscriptSyncError> {
        let state = agent.watch().await?;
        let settlements = Some(agent.events::<PromptSettled>().await?);
        let (feed, snapshot) = TranscriptSync::attach(agent).await?.into_parts();
        let mut updates = Box::new(Self {
            completed_turns: state.current().state.completed_turns,
            state,
            feed,
            listing: None,
            previous: None,
            settings: Vec::new(),
            commands: Vec::new(),
            suggestions: Vec::new(),
            queued: None,
            settlements,
            settled: Vec::new(),
            missed_settlements: false,
            pending: Projection { snapshot: Some(snapshot), ..Projection::default() },
        });
        while updates.state().transcript != updates.feed.id {
            updates.changed().await?;
        }
        Ok(updates)
    }

    pub(super) fn state(&self) -> &AgentState {
        &self.state.current().state
    }

    async fn changed(&mut self) -> Result<(), TranscriptSyncError> {
        if self.settlements.is_none() {
            self.settlements = Some(self.feed.agent.events().await?);
            self.missed_settlements = true;
        }
        tokio::select! {
            settled = async { self.settlements.as_mut().expect("just subscribed").next().await } => match settled {
                Some(Ok(event)) => self.settled.push(event.data),
                _ => self.settlements = None,
            },
            state = self.state.changed() => { state?; },
            result = self.feed.changed(|patch| {
                self.pending.edits.push(patch);
                true
            }) => if let Some(snapshot) = result? {
                self.pending.edits.clear();
                self.pending.snapshot = Some(snapshot);
            },
        }
        if self.pending.edits.len() >= BATCH_SIZE && self.state().transcript != self.feed.id {
            self.feed.resync();
        }
        Ok(())
    }

    pub(super) async fn next(connection: &mut Connection, cwd: &Path) -> Result<ViewInput, TranscriptSyncError> {
        let Ok(agent) = connection else { return pending().await };
        loop {
            if agent.listing.is_some_and(|revision| agent.state().list_revision >= revision) {
                agent.listing = None;
                let sessions = agent
                    .state()
                    .sessions
                    .iter()
                    .map(|s| SessionInfo::new(s.id.clone(), cwd.to_owned()).title(s.title.clone()))
                    .collect();
                return Ok(ViewInput::Reply(None, Reply::SessionsListed(sessions)));
            }
            agent.changed().await?;
            // Coalesce ready edits without waiting for the state and event streams to advance in lockstep.
            for _ in 1..BATCH_SIZE {
                let Some(result) = agent.changed().now_or_never() else { break };
                result?;
            }
            if agent.state().transcript == agent.feed.id {
                return Ok(agent.project());
            }
        }
    }

    pub(super) fn project(&mut self) -> ViewInput {
        let state = &self.state.current().state;
        let mut update = mem::take(&mut self.pending);
        let switched = self.previous.replace(state.transcript) != Some(state.transcript);
        if switched || self.settings != state.settings {
            update.effects.push(if switched {
                Effect::SessionChanged
            } else {
                Effect::SessionSettingsChanged(SessionSetting::ConfigOptions)
            });
            self.settings.clone_from(&state.settings);
            update.settings = Some(self.settings.clone());
        }
        if state.completed_turns > self.completed_turns {
            update.effects.push(Effect::TurnFinished);
        }
        self.completed_turns = state.completed_turns;
        if self.commands != state.commands {
            self.commands.clone_from(&state.commands);
            update.commands = Some(self.commands.clone());
        }
        if self.suggestions != state.suggestions {
            self.suggestions.clone_from(&state.suggestions);
            update.suggestions = Some(self.suggestions.clone());
        }
        if let Some(queued) = &mut self.queued
            && !state
                .queued
                .iter()
                .map(|prompt| prompt.idempotency_key.as_str())
                .eq(queued.iter().map(|prompt| prompt.idempotency_key.as_ref()))
        {
            *queued = state.queued.iter().filter_map(|prompt| waiting(prompt, queued)).collect();
            update.queued = Some(queued.clone());
        }
        update.activity = state.activity;
        update.questions = state
            .pending
            .iter()
            .map(|request| {
                PendingElicitation::projected(
                    ElicitationId(request.id),
                    request.session_id.clone(),
                    request.question.clone(),
                )
            })
            .collect();
        ViewInput::Projection(Box::new(update))
    }
}

/// Reuse the entry a view already shows, so that it keeps its identity.
fn waiting(prompt: &QueuedPrompt, shown: &[WaitingPrompt]) -> Option<WaitingPrompt> {
    let key = IdempotencyKey::new(prompt.idempotency_key.clone()).ok()?;
    let known = shown.iter().find(|shown| shown.idempotency_key == key).cloned();
    Some(known.unwrap_or_else(|| WaitingPrompt {
        request_id: RequestId::next(),
        origin: None,
        idempotency_key: key,
        submission: Submission { text: prompt.preview.clone(), meta: prompt.meta.clone(), ..Submission::default() },
    }))
}

pub(super) fn unavailable(error: &str) -> ViewInput {
    ViewInput::Projection(Box::new(Projection { unavailable: Some(error.into()), ..Projection::default() }))
}
