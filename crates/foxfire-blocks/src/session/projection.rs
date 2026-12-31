use super::summary;
use crate::agent::{Agent, AgentState, ComposerControls, Setting, TranscriptFeed, TranscriptSync, TranscriptSyncError};
use crate::workspace::WorkspaceState;
use agent_client_protocol::v2::schema::SessionInfo;
use foxfire_acp::conversation::ConversationId;
use foxfire_core::command::Reply;
use foxfire_core::elicitation::{ElicitationId, PendingElicitation};
use foxfire_core::session_core::{Effect, Projection, SessionViewConfig, ViewInput};
use foxfire_core::session_model::{SessionModel, SessionSetting};
use foxfire_runtime::{BlockHandle, BlockId, Client, RuntimeError, Watch};
use futures::FutureExt;
use std::future::pending;
use std::mem;
use std::path::Path;
use std::sync::Arc;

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
    pub(super) state: Watch<AgentState>,
    pub(super) feed: TranscriptFeed,
    pub(super) listing: Option<u64>,
    pending: Projection,
    previous: Option<(ConversationId, u64)>,
    settings: Vec<Setting>,
    controls: Arc<ComposerControls>,
    completed_turns: u64,
}

impl AgentUpdates {
    pub(super) async fn attach(client: &Client, id: Option<BlockId>) -> Result<Box<Self>, TranscriptSyncError> {
        let agent = client.attach::<Agent>(id.ok_or(RuntimeError::NotFound)?).await?;
        Self::subscribe(&agent).await
    }

    pub(super) async fn subscribe(agent: &BlockHandle<Agent>) -> Result<Box<Self>, TranscriptSyncError> {
        let state = agent.watch().await?;
        let (feed, snapshot) = TranscriptSync::attach(agent).await?.into_parts();
        let mut updates = Box::new(Self {
            completed_turns: state.current().state.completed_turns,
            state,
            feed,
            listing: None,
            previous: None,
            settings: Vec::new(),
            controls: Arc::default(),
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
        tokio::select! {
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
        let snapshot = self.state.current();
        let state = &snapshot.state;
        let mut update = mem::take(&mut self.pending);
        let previous = self.previous.replace((state.transcript, snapshot.revision));
        let switched = previous.map(|(id, _)| id) != Some(state.transcript);
        let changed = previous != self.previous;
        if switched || changed && self.settings != state.settings {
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
        if switched || changed && *self.controls != state.controls {
            self.controls = Arc::new(state.controls.clone());
            update.controls = Some(self.controls.clone());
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

pub(super) fn unavailable(error: &str) -> ViewInput {
    ViewInput::Projection(Box::new(Projection { unavailable: Some(error.into()), ..Projection::default() }))
}
