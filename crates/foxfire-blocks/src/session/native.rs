use super::{AgentUpdates, BlockSession, Outcome, ReviewDriver, Updates};
use crate::agent::{AgentHost, TranscriptSyncError};
use crate::workspace;
use foxfire_core::command::{AgentCommand, Command, RequestId};
use foxfire_core::connection::Session;
use foxfire_core::runtime::ReviewOverride;
use foxfire_core::session_core::{Effect, Input, SessionCore, SessionViewConfig, ViewAction};
use foxfire_core::session_model::WorkspaceAccess;
use foxfire_runtime::{Runtime, RuntimeError};
use futures::future::BoxFuture;
use std::{io, mem};
use thiserror::Error;
use tokio::sync::{mpsc, oneshot};

#[derive(Debug, Error)]
pub enum EmbeddedError {
    #[error("could not open the workspace: {0}")]
    Workspace(#[from] io::Error),
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    #[error(transparent)]
    Transcript(#[from] TranscriptSyncError),
}

/// Keep at most one native metadata update in flight, accumulating effects until the view catches up.
pub(crate) struct Publisher {
    pub commands: mpsc::Receiver<Extension>,
    pub replies: mpsc::UnboundedSender<Input>,
    pub updates: mpsc::Sender<Input>,
    pub effects: Vec<Effect>,
    pub dirty: bool,
    previous: Vec<RequestId>,
}

impl Publisher {
    pub(crate) fn publish(&mut self, core: &SessionCore) {
        if let Ok(permit) = self.updates.try_reserve() {
            permit.send(core.native_update(&mut self.previous, mem::take(&mut self.effects)));
            self.dirty = false;
        } else {
            self.dirty = true;
        }
    }
}

pub(crate) type Extension = (Command, Option<ReviewOverride>, oneshot::Sender<()>);

pub(super) struct Embedded {
    pub runtime: Runtime,
    updates: mpsc::Receiver<Input>,
    replies: mpsc::UnboundedReceiver<Input>,
    extensions: mpsc::Sender<Extension>,
    pub source: Option<ReviewOverride>,
}

impl Embedded {
    pub(super) async fn next(&mut self) -> Option<Input> {
        tokio::select! {
            update = self.updates.recv() => update,
            Some(reply) = self.replies.recv() => Some(reply),
        }
    }

    // Credentials, external endpoints and local file capabilities must never be wire methods.
    pub(super) fn extension(&self, command: &Command) -> bool {
        match command {
            Command::View(ViewAction::Submit(origin, draft)) => {
                origin.is_some()
                    || !draft.links.is_empty()
                    || !draft.media.is_empty()
                    || !draft.mentions.is_empty()
                    || !draft.comments.is_empty()
                    || draft.text.trim().is_empty()
            }
            Command::GitReview(_) => self.source.is_some(),
            Command::View(ViewAction::Suggestion(..) | ViewAction::Notice(..) | ViewAction::CancelWorkspacePick)
            | Command::Agent(
                AgentCommand::AuthenticateMcpServer { .. }
                | AgentCommand::Authenticate { .. }
                | AgentCommand::FetchAuthStatus
                | AgentCommand::SearchPrompts(_)
                | AgentCommand::SessionPreview { .. }
                | AgentCommand::ResumeSession { .. }
                | AgentCommand::ListWorkspaces { .. }
                | AgentCommand::MoveWorkspace { .. },
            ) => true,
            _ => false,
        }
    }

    pub(super) fn execute(&self, command: Command) -> BoxFuture<'static, Outcome> {
        let extensions = self.extensions.clone();
        let source = if matches!(command, Command::GitReview(_)) { self.source.clone() } else { None };
        Box::pin(async move {
            let (done, ack) = oneshot::channel();
            if extensions.send((command, source, done)).await.is_ok() {
                let _ = ack.await;
            }
            Outcome::Inputs(Vec::new())
        })
    }
}

impl BlockSession {
    /// Adopt an authenticated agent and its queued resume history without a loopback connection.
    pub async fn embed(session: Session) -> Result<(SessionViewConfig, Self), EmbeddedError> {
        let cwd = session.working_dir().to_owned();
        let mounted = session.workspace_access() == WorkspaceAccess::Local && tokio::fs::try_exists(&cwd).await?;
        let builder = if mounted { workspace::builder(&cwd).await? } else { workspace::catalog(cwd, None) };
        let (send, updates) = mpsc::channel(1);
        let (replies_tx, replies) = mpsc::unbounded_channel();
        let (extensions, commands) = mpsc::channel(1);
        let publisher = Publisher {
            commands,
            replies: replies_tx,
            updates: send,
            effects: Vec::new(),
            dirty: false,
            previous: Vec::new(),
        };
        let (runtime, agent, mut config) = AgentHost::embed(builder, session, publisher).await?;
        let client = runtime.client();
        let workspace = workspace::ensure(&client).await?;
        let status = workspace.watch().await?;
        config.workspace_status = super::summary(&status.current().state);
        let config = SessionViewConfig::from(config);
        let review = ReviewDriver::new(client.clone());
        let local = Embedded { runtime, updates, replies, extensions, source: None };
        let conversation = AgentUpdates::subscribe(&agent).await?;
        let mut updates = Updates::new(Some(conversation), &config);
        updates.local = Some(local);
        let mut driver = Self::new(client, workspace, status, &config, Some(agent), updates, review);
        if mounted {
            driver.start_file_listing();
        }
        Ok((config, driver))
    }
}
