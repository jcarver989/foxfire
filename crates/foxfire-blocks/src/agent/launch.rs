use agent_client_protocol::v2::schema::Implementation;
use foxfire_acp::process::AgentProcess;
use foxfire_artifacts::ArtifactHost;
use foxfire_artifacts::store::TmpDir;
use foxfire_core::connection::{Connection, Session};
use foxfire_runtime::RuntimeError;
use std::path::PathBuf;
use tokio::process::Command;

pub(super) async fn launch(root: PathBuf, command: Vec<String>) -> Result<Session, RuntimeError> {
    let (program, args) = command.split_first().ok_or_else(|| RuntimeError::Factory("empty agent command".into()))?;
    let root =
        tokio::fs::canonicalize(root).await.map_err(|_| RuntimeError::Factory("invalid workspace root".into()))?;
    let store = TmpDir::new().map_err(|error| RuntimeError::Factory(error.to_string()))?;
    let agent = AgentProcess::spawn(Command::new(program).args(args).current_dir(&root))
        .map_err(|error| RuntimeError::Factory(format!("failed to start `{program}`: {error}")))?;

    let info = Implementation::new("foxfire-blocks", env!("CARGO_PKG_VERSION"));
    let agent = ArtifactHost::new(agent, store);
    let connection =
        Connection::connect_to(info, agent).await.map_err(|error| RuntimeError::Factory(error.to_string()))?;
    connection.open(None, root).await.map_err(|error| RuntimeError::Factory(error.to_string()))
}
