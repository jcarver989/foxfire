use crate::support::{define_agent, serve_websocket, serve_websocket_refusing, serve_websocket_stalling};
use agent_client_protocol::v2::schema::{Implementation, McpServer, SessionId};
use foxfire_acp::aether::RemoteServerInfo;
use foxfire_acp::testing::FakeAgent;
use foxfire_acp::websocket::{self, Endpoint};
use foxfire_core::connection::Connection;
use foxfire_core::runtime::ReviewOverride;
use foxfire_core::session_model::WorkspaceAccess;
use foxfire_desktop::agents::AgentProfile;
use foxfire_desktop::remotes::{Acp, Channel, InstanceState, RemoteSpec};
use foxfire_desktop::target::{AgentConnector, ConnectError, ProcessTransport, SessionTarget, Transport};
use foxfire_desktop::testing::{FAKE_AGENT_LOCK_FILE, FakeConnector, launching_remote};
use foxfire_remote::Invocation;
use foxfire_remote::testing::FakeRemotes;
use foxfire_ui::backend::Opening;
use futures::FutureExt;
use serde_json::json;
use std::fs::{File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::mpsc::error::TryRecvError;
use tokio::task::{spawn_blocking, yield_now};
use tokio_tungstenite::tungstenite::http::StatusCode;

#[tokio::test]
async fn a_stdio_agent_runs_in_the_threads_directory_and_dies_with_its_connection() {
    let cwd = tempfile::tempdir().unwrap();
    let agent =
        define_agent(cwd.path(), "fake", &json!({ "type": "stdio", "command": env!("CARGO_BIN_EXE_fake-acp-agent") }));

    let (session, runtime) =
        connector().connect(&target(cwd.path(), agent), Opening::default()).await.unwrap().into_core();

    assert_eq!(session.session_response.session_id, SessionId::new("local-session"));
    let lock = File::open(cwd.path().join(FAKE_AGENT_LOCK_FILE)).expect("the agent started in the thread's directory");
    assert!(matches!(lock.try_lock(), Err(TryLockError::WouldBlock)), "the agent is running");

    drop(runtime);
    spawn_blocking(move || lock.lock()).await.unwrap().unwrap();
}

#[tokio::test]
async fn only_an_agent_on_this_machine_is_given_the_artifact_tool() -> Result<(), TestError> {
    let workspace = tempfile::tempdir()?;
    let cwd = workspace.path();
    let (local, mut asked_locally) = FakeAgent::new("local-session").mcp_http().capture();
    let (elsewhere, mut asked_elsewhere) = FakeAgent::new("remote-session").mcp_http().capture();
    let transport = FakeConnector::default();
    transport.script(cwd, local);
    let server = serve_websocket(elsewhere).await;
    let connector = AgentConnector::new(Arc::new(FakeRemotes::default()), Arc::new(transport));
    let stdio = define_agent(cwd, "aether", &json!({ "type": "stdio", "command": "aether" }));
    let websocket = define_agent(cwd, "remote", &json!({ "type": "websocket", "url": server.url }));

    let _local = connector.connect(&target(cwd, stdio), Opening::default()).await?;
    let _elsewhere = self::connector().connect(&target(cwd, websocket), Opening::default()).await?;

    let opened = asked_locally.new_session.try_recv()?;
    assert!(matches!(&opened.mcp_servers[..], [McpServer::Http(server)] if server.name == "foxfire"));
    assert_eq!(asked_elsewhere.new_session.try_recv()?.mcp_servers, []);
    Ok(())
}

#[tokio::test]
async fn a_websocket_agent_is_reached_at_its_url_with_its_headers_expanded() {
    let workspace = tempfile::tempdir().unwrap();
    let server = serve_websocket(FakeAgent::new("remote-session")).await;
    let agent = define_agent(
        workspace.path(),
        "remote",
        &json!({ "type": "websocket", "url": server.url, "headers": { "X-Workspace": "${WORKSPACE}" } }),
    );

    let (session, _) =
        connector().connect(&target(workspace.path(), agent), Opening::default()).await.unwrap().into_core();

    assert_eq!(session.session_response.session_id, SessionId::new("remote-session"));
    let headers = server.headers.await.unwrap();
    assert_eq!(headers["x-workspace"], workspace.path().to_str().unwrap());
}

#[tokio::test(start_paused = true)]
async fn a_stalled_websocket_cannot_outlast_the_remote_startup_window() -> Result<(), TestError> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let endpoint = Endpoint::new(format!("ws://{}", listener.local_addr()?));
    let startup = Duration::from_secs(1);
    let mut connect = ProcessTransport.websocket(&endpoint, startup);
    let (_stalled, _) = tokio::select! {
        result = &mut connect => panic!("finished before the server accepted the connection: {:?}", result.err()),
        accepted = listener.accept() => accepted?,
        () = hold_the_clock() => unreachable!(),
    };

    tokio::time::advance(startup).await;

    assert!(matches!(connect.now_or_never(), Some(Err(ConnectError::WebSocketHandshakeTimeout))));
    Ok(())
}

#[tokio::test]
async fn a_stalled_websocket_is_retried_on_a_fresh_connection() -> Result<(), TestError> {
    let server = serve_websocket_stalling(FakeAgent::new("vm-session")).await;
    let endpoint = Endpoint::new(server.url);

    let transport = ProcessTransport.websocket(&endpoint, Duration::from_secs(30)).await?;
    let connection = Connection::connect_to(Implementation::new("foxfire-test", "1"), transport)
        .await
        .map_err(ConnectError::from)?;
    let (session, _) = connection.open(None, "/vm/workspace".into()).await.map_err(ConnectError::from)?.into_core();

    assert_eq!(session.session_response.session_id, SessionId::new("vm-session"));
    Ok(())
}

#[tokio::test]
async fn an_aether_remote_server_opens_its_live_session_in_its_own_workspace() {
    let workspace = tempfile::tempdir().unwrap();
    let remote = RemoteServerInfo { cwd: "/vm/workspace".into(), session_id: Some("live".into()) };
    let server = serve_websocket(FakeAgent::default().remote_server(&remote)).await;
    let agent = define_agent(workspace.path(), "vm", &json!({ "type": "websocket", "url": server.url }));

    let (session, _) =
        connector().connect(&target(workspace.path(), agent), Opening::default()).await.unwrap().into_core();

    assert_eq!(session.session_response.session_id, SessionId::new("live"));
    assert_eq!(session.working_dir, PathBuf::from("/vm/workspace"));
    assert_eq!(session.workspace_access, WorkspaceAccess::Remote);
}

#[tokio::test]
async fn a_thread_on_a_remote_launches_an_instance_and_reaches_its_agent_where_the_command_says() {
    let remotes = FakeRemotes::default();
    let url = serve_websocket_refusing(FakeAgent::new("vm-session"), 1, StatusCode::BAD_GATEWAY).await.url;
    let endpoint = json!({ "url": url, "headers": { "X-aws-proxy-auth": "token" } }).to_string();
    let script = "test \"$1\" = instance-0 && printf '%s' \"$2\"";
    let acp = ["sh", "-c", script, "sh", "${ID}", &endpoint].map(str::to_owned).to_vec();
    let remote = RemoteSpec {
        dir: None,
        acp: Some(Acp { cwd: Some("/vm/patchwave".to_owned()), ..Acp::websocket(acp) }),
        ..launching_remote("patchwave", "/patchwave")
    };
    let connector = AgentConnector::new(Arc::new(remotes.clone()), Arc::new(ProcessTransport));
    let mut target = SessionTarget::remote(&remote, None);

    let launched = connector.launch(&target).await.unwrap();
    target = SessionTarget::Remote { remote, instance: launched.clone() };
    let (session, _) = connector.connect(&target, Opening::default()).await.unwrap().into_core();

    assert_eq!(launched.as_deref(), Some("instance-0"));
    assert_eq!(remotes.state_of("patchwave", "instance-0"), Some(InstanceState::Running));
    assert_eq!(session.session_response.session_id, SessionId::new("vm-session"));
    assert_eq!(session.working_dir, PathBuf::from("/vm/patchwave"), "the agent works in the remote's `acp.cwd`");
    assert_eq!(session.workspace_access, WorkspaceAccess::Remote, "`acp.cwd` is not a path on this machine");
    assert_eq!(connector.launch(&target).await.unwrap(), None, "a launched instance is reused");
    assert!(connector.review_override(&target).await.unwrap().is_none(), "the agent diffs its own working tree");
}

#[tokio::test]
async fn a_static_remotes_agent_runs_over_stdio_in_the_remotes_directory_without_launching() {
    let dir = tempfile::tempdir().unwrap();
    let remotes = FakeRemotes::default();
    let remote = RemoteSpec {
        dir: Some(dir.path().to_owned()),
        acp: Some(Acp {
            cwd: Some("/home/me/code".to_owned()),
            ..Acp::stdio(vec![env!("CARGO_BIN_EXE_fake-acp-agent").to_owned()])
        }),
        ..RemoteSpec::named("devbox")
    };
    let connector = AgentConnector::new(Arc::new(remotes.clone()), Arc::new(ProcessTransport));
    let target = SessionTarget::remote(&remote, None);

    let launched = connector.launch(&target).await.unwrap();
    let (session, _runtime) = connector.connect(&target, Opening::default()).await.unwrap().into_core();

    assert_eq!(launched, None, "a static remote's one instance is always running");
    assert_eq!(target.instance(), Some("devbox"));
    assert_eq!(remotes.launches(), 0);
    assert_eq!(session.session_response.session_id, SessionId::new("local-session"));
    assert_eq!(session.workspace_access, WorkspaceAccess::Remote, "`acp.cwd` is not a path on this machine");
    assert!(dir.path().join(FAKE_AGENT_LOCK_FILE).exists(), "the agent started in the remote's directory");
}

#[test]
fn a_thread_on_a_remote_has_no_local_directory_to_mention_files_from() {
    let remote = launching_remote("patchwave", "/patchwave");

    let target = SessionTarget::remote(&remote, Some("instance-0".to_owned()));

    assert_eq!(target.cwd(), None);
}

#[tokio::test]
async fn a_remotes_agent_without_a_cwd_must_pick_its_own() {
    let server = serve_websocket(FakeAgent::new("vm-session")).await;
    let endpoint = json!({ "url": server.url }).to_string();
    let remote = RemoteSpec {
        acp: Some(Acp::websocket(["printf", "%s", &endpoint].map(str::to_owned).to_vec())),
        ..RemoteSpec::named("devbox")
    };

    let error = connector().connect(&SessionTarget::remote(&remote, None), Opening::default()).await.err();

    assert!(matches!(error, Some(ConnectError::NoCwd { ref remote }) if remote == "devbox"), "{error:?}");
}

#[tokio::test]
async fn an_aether_server_on_a_remote_without_a_cwd_works_in_its_own_workspace() {
    let info = RemoteServerInfo { cwd: "/vm/workspace".into(), session_id: Some("live".into()) };
    let server = serve_websocket(FakeAgent::default().remote_server(&info)).await;
    let endpoint = json!({ "url": server.url }).to_string();
    let remote = RemoteSpec {
        acp: Some(Acp::websocket(["printf", "%s", &endpoint].map(str::to_owned).to_vec())),
        ..RemoteSpec::named("devbox")
    };

    let (session, _) =
        connector().connect(&SessionTarget::remote(&remote, None), Opening::default()).await.unwrap().into_core();

    assert_eq!(session.working_dir, PathBuf::from("/vm/workspace"));
    assert_eq!(session.workspace_access, WorkspaceAccess::Remote);
}

#[tokio::test]
async fn a_thread_on_a_remote_cannot_connect_before_its_instance_is_launched() {
    let remote = launching_remote("patchwave", "/patchwave");

    let error = AgentConnector::new(Arc::new(FakeRemotes::default()), Arc::new(ProcessTransport))
        .connect(&SessionTarget::remote(&remote, None), Opening::default())
        .await
        .err()
        .unwrap();

    assert!(matches!(error, ConnectError::NotLaunched), "{error}");
}

#[tokio::test]
async fn an_agents_diff_is_reviewed_wherever_its_endpoint_command_says() {
    let workspace = tempfile::tempdir().unwrap();
    let printed = json!({ "url": "ws://vm:7331/ws", "headers": { "Authorization": "Bearer minted" } }).to_string();
    let agent = define_agent(
        workspace.path(),
        "claude",
        &json!({
            "type": "stdio",
            "command": "claude-code-acp",
            "diff": { "endpoint": { "command": "printf", "args": ["%s", printed] } },
        }),
    );

    let source = connector().review_override(&target(workspace.path(), agent)).await.unwrap();

    assert_websocket(source, "ws://vm:7331/ws", &[("authorization", "Bearer minted")]);
}

#[tokio::test]
async fn an_agent_without_a_diff_endpoint_has_no_review_source_of_its_own() {
    let workspace = tempfile::tempdir().unwrap();
    let agent = define_agent(workspace.path(), "claude", &json!({ "type": "stdio", "command": "claude-code-acp" }));

    assert!(connector().review_override(&target(workspace.path(), agent)).await.unwrap().is_none());
}

#[tokio::test]
async fn a_remotes_diff_is_reviewed_over_the_stdio_of_its_diff_command_on_the_threads_instance() {
    let remote = RemoteSpec {
        diff: Some(Channel::Stdio(words(&["remote", "exec", "${ID}", "clankerdiff", "serve", "--stdio"]))),
        ..launching_remote("docker", "/docker")
    };

    let source = connector().review_override(&SessionTarget::remote(&remote, Some("c1".to_owned()))).await.unwrap();

    let Some(ReviewOverride::Stdio(Invocation { program, args, dir, .. })) = source else {
        panic!("a stdio review: {source:?}")
    };
    assert_eq!(program, "remote");
    assert_eq!(args, ["exec", "c1", "clankerdiff", "serve", "--stdio"]);
    assert_eq!(dir, PathBuf::from("/docker"), "the command runs in the remote's directory");
}

#[tokio::test]
async fn a_remotes_diff_is_reviewed_wherever_its_websocket_command_says() {
    let dir = tempfile::tempdir().unwrap();
    let printed = json!({ "url": "ws://vm:7331/ws" }).to_string();
    let remote = RemoteSpec {
        diff: Some(Channel::Websocket(words(&["printf", "%s", &printed]))),
        ..launching_remote("patchwave", dir.path())
    };

    let source = connector().review_override(&SessionTarget::remote(&remote, Some("vm-1".to_owned()))).await.unwrap();

    assert_websocket(source, "ws://vm:7331/ws", &[]);
}

#[tokio::test]
async fn an_agent_that_cannot_be_reached_says_why() {
    let refusing = |status| serve_websocket_refusing(FakeAgent::default(), usize::MAX, status);
    let (down, occupied) = (refusing(StatusCode::BAD_GATEWAY).await.url, refusing(StatusCode::CONFLICT).await.url);
    let failing_endpoint =
        json!({ "command": "sh", "args": ["-c", "echo starting >&2; echo 'no credentials' >&2; exit 3"] });
    let cases: [(serde_json::Value, IsExpected); 6] = [
        (json!({ "type": "stdio", "command": "no-such-agent-binary" }), |error| {
            matches!(error, ConnectError::Spawn { .. })
        }),
        (json!({ "type": "websocket", "url": down }), |error| {
            matches!(error, ConnectError::WebSocket(websocket::ConnectError::Handshake(_)))
        }),
        (json!({ "type": "websocket", "url": occupied }), |error| {
            matches!(error, ConnectError::WebSocket(websocket::ConnectError::Occupied))
        }),
        (json!({ "type": "websocket", "url": "ws://${FOXFIRE_DESKTOP_TEST_UNSET_HOST}:8765" }), |error| {
            matches!(error, ConnectError::Variable(_))
        }),
        (
            json!({ "type": "websocket", "endpoint": failing_endpoint }),
            |error| matches!(error, ConnectError::CommandFailed { stderr, .. } if stderr == "no credentials"),
        ),
        (json!({ "type": "websocket", "endpoint": { "command": "echo", "args": ["booting"] } }), |error| {
            matches!(error, ConnectError::CommandOutput { .. })
        }),
    ];

    for (config, expected) in cases {
        let workspace = tempfile::tempdir().unwrap();
        let target = target(workspace.path(), define_agent(workspace.path(), "agent", &config));
        let error = connector().connect(&target, Opening::default()).await.err().unwrap();
        assert!(expected(&error), "{config}: {error}");
    }
}

type IsExpected = fn(&ConnectError) -> bool;

#[derive(Debug, thiserror::Error)]
enum TestError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Connect(#[from] ConnectError),
    #[error(transparent)]
    MissingRequest(#[from] TryRecvError),
}

fn target(cwd: &Path, agent: AgentProfile) -> SessionTarget {
    SessionTarget::agent(cwd.into(), agent)
}

fn assert_websocket(source: Option<ReviewOverride>, expected: &str, expected_headers: &[(&str, &str)]) {
    let Some(ReviewOverride::WebSocket { url, headers }) = source else { panic!("a WebSocket review: {source:?}") };
    let headers: Vec<_> =
        headers.iter().map(|header| (header.name().as_str(), header.value().to_str().unwrap())).collect();
    assert_eq!(url, expected);
    assert_eq!(headers, expected_headers);
}

fn words(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

/// Paused time jumps to the next timer whenever the runtime is idle, even if it is waiting on a socket.
async fn hold_the_clock() {
    loop {
        yield_now().await;
    }
}

fn connector() -> AgentConnector {
    AgentConnector::new(Arc::new(FakeRemotes::default()), Arc::new(ProcessTransport))
}
