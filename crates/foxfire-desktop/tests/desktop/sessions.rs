use agent_client_protocol::v2::schema::{AbsolutePath, SessionInfo};
use foxfire_acp::testing::FakeAgent;
use foxfire_desktop::agents::{AgentConfig, AgentProfile, AgentTransport, Agents, CommandLine};
use foxfire_desktop::sessions::{AcpSessions, SessionSource};
use foxfire_desktop::target::{AgentConnector, ConnectError};
use foxfire_desktop::testing::FakeConnector;
use std::path::Path;
use std::sync::Arc;
use tokio::task::yield_now;

#[tokio::test]
async fn an_agent_lists_only_the_sessions_it_saved_in_its_project() -> Result<(), ConnectError> {
    let connector = FakeConnector::default();
    connector.script("/alpha", FakeAgent::default().sessions(vec![saved("here", "/alpha"), saved("there", "/beta")]));

    let listed = sessions(&connector).list(&default_agent("/alpha")).await?;

    assert_eq!(listed, [saved("here", "/alpha")]);
    Ok(())
}

#[tokio::test]
async fn every_page_of_an_agents_sessions_is_listed() -> Result<(), ConnectError> {
    let connector = FakeConnector::default();
    let all = vec![saved("one", "/alpha"), saved("two", "/alpha"), saved("three", "/alpha")];
    connector.script("/alpha", FakeAgent::default().sessions(all.clone()).session_page_size(2));

    let listed = sessions(&connector).list(&default_agent("/alpha")).await?;

    assert_eq!(listed, all);
    Ok(())
}

#[tokio::test]
async fn listing_again_reuses_the_agents_connection() -> Result<(), ConnectError> {
    let connector = FakeConnector::default();
    connector.script("/alpha", FakeAgent::default().sessions(vec![saved("here", "/alpha")]));
    let (sessions, alpha) = (sessions(&connector), default_agent("/alpha"));
    sessions.list(&alpha).await?;

    let again = sessions.list(&alpha).await?;

    assert_eq!(again, [saved("here", "/alpha")], "no second agent was scripted, so the first answered");
    assert_eq!(connector.live_agents("/alpha"), 1);
    Ok(())
}

#[tokio::test]
async fn an_agent_whose_connection_died_is_started_again() -> Result<(), ConnectError> {
    let connector = FakeConnector::default();
    connector.script("/alpha", FakeAgent::default().sessions(vec![saved("before", "/alpha")]));
    connector.script("/alpha", FakeAgent::default().sessions(vec![saved("after", "/alpha")]));
    let (sessions, alpha) = (sessions(&connector), default_agent("/alpha"));
    sessions.list(&alpha).await?;
    connector.kill_agents("/alpha");

    let listed = sessions.list(&alpha).await?;

    assert_eq!(listed, [saved("after", "/alpha")]);
    Ok(())
}

#[tokio::test]
async fn listing_an_agent_whose_config_changed_replaces_its_old_connection() -> Result<(), ConnectError> {
    let connector = FakeConnector::default();
    connector.script("/alpha", FakeAgent::default().sessions(vec![saved("before", "/alpha")]));
    connector.script("/alpha", FakeAgent::default().sessions(vec![saved("after", "/alpha")]));
    let (sessions, alpha) = (sessions(&connector), default_agent("/alpha"));
    sessions.list(&alpha).await?;
    let line = CommandLine::new("agent").args(["--new"]);
    let config = AgentConfig { transport: AgentTransport::Stdio(line), diff: None };

    let listed = sessions.list(&AgentProfile { config, ..alpha }).await?;

    assert_eq!(listed, [saved("after", "/alpha")]);
    while connector.live_agents("/alpha") > 1 {
        yield_now().await;
    }
    Ok(())
}

#[tokio::test]
async fn an_agent_that_cannot_be_reached_fails_to_list() {
    let connector = FakeConnector::default();

    assert!(sessions(&connector).list(&default_agent("/alpha")).await.is_err());
}

fn sessions(connector: &FakeConnector) -> AcpSessions {
    let remotes = Arc::new(connector.remotes().clone());
    AcpSessions::new(Arc::new(AgentConnector::new(remotes, Arc::new(connector.clone()))))
}

fn default_agent(project: &str) -> AgentProfile {
    Agents::new(Some(CommandLine::new("agent")), None)
        .catalog(Path::new(project))
        .default_agent()
        .cloned()
        .expect("the agent passed on the command line")
}

fn saved(session_id: &str, cwd: &str) -> SessionInfo {
    SessionInfo::new(session_id, AbsolutePath::new(cwd))
}
