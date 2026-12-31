use super::{AgentFixtureBuilder, TestError, TestResult, agent_test::wait};
use agent_client_protocol::Error;
use agent_client_protocol::v2::schema::{
    Implementation, NewSessionRequest, ResumeSessionRequest, SessionInfo, StopReason,
};
use foxfire_acp::testing::FakeAgent;
use foxfire_blocks::agent::{Activity, AgentExt, AgentHost, Delivery, TurnOutcome};
use foxfire_core::connection::Connection;
use foxfire_core::testing::TestWorkspace;
use foxfire_runtime::RuntimeError;
use std::fs::canonicalize;
use std::os::unix::fs::symlink;
use std::path::Path;

#[tokio::test]
async fn a_restart_restores_the_latest_conversation_and_counts_none_of_its_turns() -> TestResult {
    let builder = AgentFixtureBuilder::default().latest().agent(|agent, root| {
        agent.sessions(vec![
            session("older", root, "2026-01-01T00:00:00Z"),
            session("saved", root, "2026-02-01T00:00:00Z"),
        ])
    });
    let mut fixture = builder.build().await?;
    let agent = fixture.attach().await?;
    let restored = agent.state().await?.state;
    assert_eq!((restored.session_id.as_str(), restored.activity), ("saved", Activity::Idle));
    assert_eq!((restored.completed_turns, restored.last_turn, restored.prompt), (0, None, None));
    let history = agent.history(None, None).await?;
    assert_eq!(history.patch.items[0].text().as_deref(), Some("restored"));
    assert!(fixture.requests.received::<NewSessionRequest>().try_recv().is_err());

    let mut state = agent.watch().await?;
    assert_eq!(agent.submit("continue".into(), Vec::new(), None, None).await?, Delivery::Queued);
    assert_eq!(fixture.prompt().await?.session_id.to_string(), "saved");
    fixture.requests.turns.end(StopReason::EndTurn);
    wait(&mut state, |s| s.completed_turns == 1).await?;
    let turn = state.current().state.last_turn.clone().ok_or(TestError::Ended)?;
    assert_eq!((turn.number, turn.outcome), (1, TurnOutcome::Completed));
    fixture.shutdown().await
}

#[tokio::test]
async fn the_most_recently_updated_session_is_resumed_where_it_was_started() -> TestResult {
    let workspace = TestWorkspace::new();
    let links = TestWorkspace::new();
    let link = links.path("link");
    symlink(workspace.root(), &link)?;
    let resolved = canonicalize(workspace.root())?;
    let root = resolved.as_path();
    let untimed = |id: &str| SessionInfo::new(id.to_owned(), root.to_owned());
    for (sessions, expected) in [
        (vec![], None),
        (vec![SessionInfo::new("elsewhere", root.join("other"))], None),
        (vec![untimed("newest"), untimed("oldest")], Some(("newest", root))),
        (vec![untimed("untimed"), session("timed", root, "2026-01-01T00:00:00Z")], Some(("timed", root))),
        (
            vec![session("east", root, "2026-01-01T09:00:00+09:00"), session("west", root, "2026-01-01T01:00:00Z")],
            Some(("west", root)),
        ),
        (
            vec![session("resolved", root, "2026-01-01T00:00:00Z"), session("linked", &link, "2026-02-01T00:00:00Z")],
            Some(("linked", link.as_path())),
        ),
    ] {
        let (agent, mut requests) = FakeAgent::new("new").sessions(sessions).capture();
        let opened = AgentHost::open_latest(connect(agent).await?, link.clone()).await?;
        let resumed = requests.received::<ResumeSessionRequest>().try_recv().ok();
        assert_eq!(resumed.as_ref().map(|request| (request.session_id.0.as_ref(), request.cwd.0.as_path())), expected);
        assert_eq!(opened.session_id().0.as_ref(), expected.map_or("new", |(id, _)| id));
        assert_eq!(opened.working_dir(), expected.map_or(root, |(_, cwd)| cwd));
    }
    Ok(())
}

#[tokio::test]
async fn a_session_that_cannot_be_resumed_is_never_replaced_with_a_blank_one() -> TestResult {
    let workspace = TestWorkspace::new();
    let sessions = vec![SessionInfo::new("saved", workspace.root().to_owned())];
    let (agent, mut requests) = FakeAgent::new("new").sessions(sessions).hold::<ResumeSessionRequest>().capture();
    let connection = connect(agent).await?;
    let refuse = async {
        let (_, responder) = requests.held::<ResumeSessionRequest>().recv().await.ok_or(TestError::Ended)?;
        Ok::<_, TestError>(responder.respond_with_error(Error::internal_error())?)
    };
    let (opened, refused) = tokio::join!(AgentHost::open_latest(connection, workspace.root().to_owned()), refuse);
    refused?;
    assert!(matches!(opened, Err(RuntimeError::Factory(message)) if message.contains("saved")));
    assert!(requests.received::<NewSessionRequest>().try_recv().is_err());
    Ok(())
}

#[tokio::test]
async fn an_agent_that_cannot_list_sessions_starts_one_and_one_that_needs_signing_in_says_so() -> TestResult {
    let workspace = TestWorkspace::new();
    let open = async |agent: FakeAgent| {
        AgentHost::open_latest(connect(agent).await?, workspace.root().to_owned()).await.map_err(TestError::from)
    };
    assert_eq!(open(FakeAgent::new("new")).await?.session_id().0.as_ref(), "new");
    let refused = open(FakeAgent::new("new").signed_out("google", "Log in with Google")).await;
    assert!(matches!(refused, Err(TestError::Runtime(RuntimeError::Factory(message))) if message.contains("sign in")));
    Ok(())
}

async fn connect(agent: FakeAgent) -> TestResult<Connection> {
    let connection = Connection::connect_to(Implementation::new("test", "1"), agent.agent()).await;
    connection.map_err(|error| RuntimeError::Factory(error.to_string()).into())
}

fn session(id: &str, cwd: &Path, updated_at: &str) -> SessionInfo {
    SessionInfo::new(id.to_owned(), cwd.to_owned()).updated_at(updated_at.to_owned())
}
