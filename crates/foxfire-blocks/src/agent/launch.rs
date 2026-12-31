use super::AgentHost;
use agent_client_protocol::ErrorCode;
use agent_client_protocol::v2::schema::{Implementation, SessionInfo};
use chrono::DateTime;
use foxfire_acp::client::AcpClientError;
use foxfire_acp::process::AgentProcess;
use foxfire_artifacts::ArtifactHost;
use foxfire_core::connection::{Connection, ConnectionError, Session};
use foxfire_runtime::RuntimeError;
use std::path::{Path, PathBuf};
use tokio::fs::canonicalize;
use tokio::process::Command;

impl AgentHost {
    /// Resume the workspace's most recently updated session, or start its first one.
    ///
    /// Fails if the agent has a session it cannot resume, rather than hiding it behind a blank one.
    pub async fn open_latest(connection: Connection, root: PathBuf) -> Result<Session, RuntimeError> {
        let resolved = resolve(&root).await?;
        open_latest(connection, root, resolved).await
    }
}

async fn open_latest(connection: Connection, root: PathBuf, resolved: PathBuf) -> Result<Session, RuntimeError> {
    let mut sessions = connection.list_sessions(&resolved).await;
    if root != resolved
        && let Ok(sessions) = &mut sessions
    {
        sessions.extend(connection.list_sessions(&root).await.map_err(|error| factory(&error))?);
    }
    let latest = match sessions {
        Ok(sessions) => latest(sessions),
        Err(error) if is_unsupported(&error) => {
            tracing::warn!("the agent cannot list its sessions; starting a new one");
            None
        }
        Err(error) => return Err(factory(&error)),
    };
    let Some(SessionInfo { session_id, cwd, .. }) = latest else {
        return connection.open(None, resolved).await.map_err(|error| factory(&error));
    };
    tracing::info!(%session_id, "resuming the workspace's latest session");
    connection.open(Some(session_id.clone()), cwd.0).await.map_err(|error| {
        RuntimeError::Factory(format!("could not resume session `{session_id}`, so none was started: {error}"))
    })
}

pub(super) async fn launch(root: PathBuf, command: Vec<String>) -> Result<Session, RuntimeError> {
    let (program, args) = command.split_first().ok_or_else(|| RuntimeError::Factory("empty agent command".into()))?;
    let resolved = resolve(&root).await?;
    let agent = AgentProcess::spawn(Command::new(program).args(args).current_dir(&resolved))
        .map_err(|error| RuntimeError::Factory(format!("failed to start `{program}`: {error}")))?;

    let info = Implementation::new("foxfire-blocks", env!("CARGO_PKG_VERSION"));
    let agent = ArtifactHost::temporary(agent).map_err(|error| RuntimeError::Factory(error.to_string()))?;
    let connection = Connection::connect_to(info, agent).await.map_err(|error| factory(&error))?;
    open_latest(connection, root, resolved).await
}

async fn resolve(root: &Path) -> Result<PathBuf, RuntimeError> {
    canonicalize(root).await.map_err(|_| RuntimeError::Factory("invalid workspace root".into()))
}

/// Agents list their newest session first, which decides between equal or missing times.
fn latest(sessions: Vec<SessionInfo>) -> Option<SessionInfo> {
    sessions
        .into_iter()
        .rev()
        .max_by_key(|session| session.updated_at.as_deref().and_then(|at| DateTime::parse_from_rfc3339(at).ok()))
}

fn is_unsupported(error: &ConnectionError) -> bool {
    matches!(error, ConnectionError::Acp(AcpClientError::Protocol(error)) if error.code == ErrorCode::METHOD_NOT_FOUND)
}

fn factory(error: &ConnectionError) -> RuntimeError {
    RuntimeError::Factory(error.to_string())
}
