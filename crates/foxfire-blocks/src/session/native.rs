use super::{AgentUpdates, BlockSession, Outcome, ReviewDriver};
use crate::agent::{AgentHost, TranscriptSyncError};
use crate::workspace;
use foxfire_core::command::RequestId;
use foxfire_core::connection::Session;
use foxfire_core::runtime::LiveSession;
use foxfire_core::session_core::{AgentSession, Effect, Intent, SessionViewConfig, SubmissionSource, ViewInput};
use foxfire_core::session_model::WorkspaceAccess;
use foxfire_runtime::{Runtime, RuntimeError};
use std::{io, mem};
use thiserror::Error;
use tokio::fs::try_exists;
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
    pub replies: mpsc::UnboundedSender<ViewInput>,
    pub updates: mpsc::Sender<ViewInput>,
    pub effects: Vec<Effect>,
    pub dirty: bool,
    previous: Vec<RequestId>,
}

impl Publisher {
    pub(crate) fn publish(&mut self, core: &mut AgentSession) {
        if let Ok(permit) = self.updates.try_reserve() {
            permit.send(core.native_update(&mut self.previous, mem::take(&mut self.effects)));
            self.dirty = false;
        } else {
            self.dirty = true;
        }
    }
}

type NativeAction = Box<dyn FnOnce(&mut LiveSession) + Send>;
pub(crate) type Extension = (NativeAction, oneshot::Sender<()>);

pub(super) struct Embedded {
    pub runtime: Runtime,
    updates: mpsc::Receiver<ViewInput>,
    replies: mpsc::UnboundedReceiver<ViewInput>,
    extensions: mpsc::Sender<Extension>,
}

impl Embedded {
    pub(super) async fn next(&mut self) -> Option<ViewInput> {
        tokio::select! {
            update = self.updates.recv() => update,
            Some(reply) = self.replies.recv() => Some(reply),
        }
    }
}

impl BlockSession {
    // Credentials, external endpoints and local file capabilities must never be wire methods.
    pub(super) fn route(&mut self, intent: Intent) -> Option<Intent> {
        let Some(local) = &self.local else { return Some(intent) };
        let action: NativeAction = match intent {
            Intent::Submit(origin, draft, SubmissionSource::Composer)
                if origin.is_some()
                    || !draft.links.is_empty()
                    || !draft.media.is_empty()
                    || !draft.mentions.is_empty()
                    || !draft.comments.is_empty()
                    || draft.text.trim().is_empty() =>
            {
                Box::new(move |s| s.core.submit(origin, draft))
            }
            Intent::Submit(origin, draft, SubmissionSource::Suggestion(id)) => Box::new(move |s| {
                s.core.send_suggestion(origin, id, draft);
            }),
            Intent::ResumeSession { session_id, cwd } => Box::new(move |s| s.core.resume_session(&session_id, &cwd)),
            Intent::PreviewSession(session_id) => Box::new(move |s| s.core.preview_session(session_id)),
            Intent::ListWorkspaces => Box::new(|s| s.core.begin_workspace_move()),
            Intent::MoveWorkspace(target) => Box::new(move |s| s.core.move_workspace(target)),
            Intent::CancelWorkspacePick => Box::new(|s| s.core.cancel_workspace_pick()),
            // A session that moved no longer works in the directory its workspace block reads.
            Intent::RefreshWorkspace { cwd } if cwd != self.cwd => Box::new(|s| s.core.refresh_workspace_status()),
            Intent::Authenticate(method_id) => Box::new(move |s| s.core.authenticate(method_id)),
            Intent::AuthenticateMcpServer(server) => Box::new(move |s| s.core.authenticate_mcp_server(server)),
            Intent::FetchAuthStatus => Box::new(|s| s.core.fetch_auth_status()),
            Intent::SearchPrompts(params) => Box::new(move |s| s.core.search_prompts(params)),
            intent => return Some(intent),
        };
        let extensions = local.extensions.clone();
        self.queue.push_back(Box::pin(async move {
            let (done, ack) = oneshot::channel();
            if extensions.send((action, done)).await.is_ok() {
                let _ = ack.await;
            }
            Outcome::Done
        }));
        None
    }

    /// Adopt an authenticated agent and its queued resume history without a loopback connection.
    pub async fn embed(session: Session) -> Result<(SessionViewConfig, Self), EmbeddedError> {
        let cwd = session.working_dir().to_owned();
        let mounted = session.workspace_access() == WorkspaceAccess::Local && try_exists(&cwd).await?;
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
        let local = Embedded { runtime, updates, replies, extensions };
        let updates = AgentUpdates::subscribe(&agent).await?;
        let mut driver = Self::new(client, workspace, status, &config, Ok(updates), review);
        driver.local = Some(local);
        if mounted {
            driver.start_file_listing();
        }
        Ok((config, driver))
    }
}
