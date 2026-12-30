use crate::support::{TestError, run_local};
use agent_client_protocol::v2::schema::{AbsolutePath, CancelSessionNotification, SessionInfo};
use foxfire_acp::client::{AcpClientError, AcpEvent, connect_acp_client};
use foxfire_acp::testing::{FakeAgent, initialize_request};
use foxfire_core::command::{AgentCommand, CommandResult};
use foxfire_core::runtime::SessionRuntime;
use foxfire_core::session_core::AgentInput;
use foxfire_core::session_model::initial_workspace_status;
use tempfile::TempDir;

#[test]
fn a_closed_agent_connection_fails_commands_and_is_reported_once() -> Result<(), TestError> {
    run_local(async {
        let mut runtime = disconnected_runtime().await?;

        runtime.dispatch(AgentCommand::Cancel(CancelSessionNotification::new("session")));

        assert!(matches!(runtime.next().await, AgentInput::Result(CommandResult::Notified(Err(_)))));
        assert!(matches!(runtime.next().await, AgentInput::Event(AcpEvent::ConnectionClosed)));
        runtime.shutdown().await;
        Ok(())
    })
}

#[test]
fn workspace_status_is_read_without_an_agent() -> Result<(), TestError> {
    run_local(async {
        let mut runtime = disconnected_runtime().await?;
        let first = TempDir::new()?;
        let second = TempDir::new()?;

        for cwd in [first.path(), second.path()] {
            runtime.dispatch(AgentCommand::ReadWorkspaceStatus { cwd: cwd.to_path_buf() });
        }

        let mut resolved = Vec::new();
        while resolved.len() < 2 {
            if let AgentInput::Result(CommandResult::WorkspaceResolved { cwd, status }) = runtime.next().await {
                assert_eq!(status, initial_workspace_status(&cwd));
                resolved.push(cwd);
            }
        }
        assert!(resolved.contains(&second.path().to_path_buf()));
        Ok(())
    })
}

#[test]
fn listing_sessions_follows_every_page_across_every_directory() -> Result<(), TestError> {
    run_local(async {
        let all = vec![saved("one", "/alpha"), saved("two", "/beta"), saved("three", "/alpha")];
        let agent = FakeAgent::default().sessions(all.clone()).session_page_size(2);
        let client = connect_acp_client(agent.serve(), initialize_request()).await?;
        let mut runtime = SessionRuntime::new(client.handle, client.event_rx);

        runtime.dispatch(AgentCommand::ListSessions);

        let AgentInput::Result(CommandResult::SessionsListed(listed)) = runtime.next().await else {
            panic!("expected the listed sessions");
        };
        assert_eq!(listed?, all);
        runtime.shutdown().await;
        Ok(())
    })
}

fn saved(id: &str, cwd: &str) -> SessionInfo {
    SessionInfo::new(id, AbsolutePath::new(cwd))
}

async fn disconnected_runtime() -> Result<SessionRuntime, AcpClientError> {
    let client = FakeAgent::default().build().await?;
    client.handle.disconnect().await;
    Ok(SessionRuntime::new(client.handle, client.event_rx))
}
