use agent_client_protocol::v2::schema::PromptRequest;
use agent_client_protocol::{
    Stdio,
    v2::schema::{PermissionOption, PermissionOptionKind},
};
use foxfire_acp::testing::{FakeAgent, Question};
use foxfire_blocks::agent::{Agent, AgentError, AgentExt, Answer};
use foxfire_runtime::{
    BlockKey, CallError, Lifetime, Remote, RpcError, RuntimeError, TransportError, WebSocketError, connect_websocket,
};
use libtest_mimic::{Arguments, Trial};
use serde_json::{Value, json};
use std::{env, io, process::Stdio as Pipe};
use tempfile::tempdir;
use thiserror::Error;
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
};

const AGENT: &str = "--test-agent";
const RELAY: &str = env!("CARGO_BIN_EXE_foxfire-relay");

// Run without libtest so this executable can also speak ACP over stdio.
fn main() -> Result<(), TestError> {
    if env::args().nth(1).as_deref() == Some(AGENT) {
        return serve_agent();
    }
    libtest_mimic::run(
        &Arguments::from_args(),
        vec![
            Trial::test("redacted_without_allowlist", || Ok(exercise("redacted", false)?)),
            Trial::test("redacted_with_allowlist", || Ok(exercise("redacted", true)?)),
            Trial::test("full_with_allowlist", || Ok(exercise("full", true)?)),
            Trial::test("full_without_allowlist", || Ok(exercise("full", false)?)),
        ],
    )
    .exit()
}

#[tokio::main(flavor = "current_thread")]
async fn serve_agent() -> Result<(), TestError> {
    let allow = PermissionOption::new("allow", "Allow", PermissionOptionKind::AllowOnce);
    let (agent, mut requests) =
        FakeAgent::new("shared").prompt_asks("Continue?", Question::Permission(vec![allow])).capture();
    let exit_on_second_prompt = async {
        requests.received::<PromptRequest>().recv().await.ok_or(TestError::Closed)?;
        requests.received::<PromptRequest>().recv().await.ok_or(TestError::Closed)?;
        Ok(())
    };
    tokio::select! {
        result = agent.agent().connect_to(Stdio::new()) => Ok(result?),
        result = exit_on_second_prompt => result,
    }
}

#[tokio::main(flavor = "current_thread")]
async fn exercise(transcripts: &str, selected: bool) -> Result<(), TestError> {
    let root = tempdir()?;
    let mut command = Command::new(RELAY);
    command.args(["serve", "--listen", "127.0.0.1:0", "--events", "-", "--transcripts", transcripts]);
    if selected {
        command.args([
            "--events-message-meta",
            "contextbridge/prompt",
            "--events-message-meta",
            "tag",
            "--events-message-meta",
            "missing",
        ]);
    }
    let mut relay = command
        .arg("--")
        .arg(env::current_exe()?)
        .arg(AGENT)
        .current_dir(root.path())
        .env("RUST_LOG", "foxfire_relay=info")
        .stdout(Pipe::piped())
        .stderr(Pipe::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut logs = BufReader::new(relay.stderr.take().ok_or(TestError::Closed)?).lines();
    let url = loop {
        let line = logs.next_line().await?.ok_or(TestError::Closed)?;
        if let Some((_, url)) = line.split_once("serving workspace blocks at ") {
            break url.to_owned();
        }
        eprintln!("{line}");
    };
    let mut events = BufReader::new(relay.stdout.take().ok_or(TestError::Closed)?).lines();
    let first: Value = serde_json::from_str(&events.next_line().await?.ok_or(TestError::Closed)?)?;
    assert_eq!(
        first,
        json!({"seq":1,"sessionId":"shared","activity":"idle","queued":0,"pendingRequests":0,"completedTurns":0})
    );
    assert!(Command::new(RELAY).args(["validate", &url, "--require-agent"]).status().await?.success());
    let client = Remote::connect_once(connect_websocket(&url).await?).await?.client();
    let blocks = client.list().await?;
    let info = blocks
        .iter()
        .find(|b| b.key.as_ref().map(BlockKey::as_str) == Some("agent/default"))
        .ok_or(TestError::Closed)?;
    assert_eq!(info.lifetime, Lifetime::Runtime);
    let agent = client.attach::<Agent>(info.id).await?;
    let allowed = json!({"contextbridge/prompt":{"authorId":"ada"},"tag":false});
    let meta = json!({"contextbridge/prompt":{"authorId":"ada"},"tag":false,"private":"secret"});
    let event_meta = if selected { allowed } else { Value::Null };
    let client_meta = if transcripts == "full" { meta.clone() } else { Value::Null };
    agent.submit("private prompt".into(), Vec::new(), meta.as_object().cloned(), None).await?;
    drop((client, agent));
    let mut seq = 1;
    let mut answered = false;
    loop {
        let line = events.next_line().await?.ok_or(TestError::Closed)?;
        assert!(!line.contains("private prompt"));
        assert!(!line.contains("secret"));
        let event: Value = serde_json::from_str(&line)?;
        seq += 1;
        assert_eq!(event["seq"], seq);
        if event.get("prompt").is_some() {
            assert_eq!(event["prompt"]["meta"], event_meta);
        }
        if !answered && event["pendingRequests"] == 1 {
            assert_eq!(event["activity"], "requires_action");
            let other = Remote::connect_once(connect_websocket(&url).await?).await?.client();
            let agent = other.attach::<Agent>(info.id).await?;
            let state = agent.state().await?.state;
            agent.answer(state.pending[0].id, Answer::Choose("allow".into())).await?;
            answered = true;
        } else if answered && event["completedTurns"] == 1 {
            assert_eq!(event["activity"], "idle");
            assert_eq!(event["pendingRequests"], 0);
            let client = Remote::connect_once(connect_websocket(&url).await?).await?.client();
            let agent = client.attach::<Agent>(info.id).await?;
            let state = serde_json::to_value(agent.state().await?.state)?;
            assert_eq!(state["prompt"]["meta"], client_meta);
            assert_eq!(state["lastTurn"]["prompt"]["meta"], client_meta);
            let history = serde_json::to_string(&agent.history(None, None).await?)?;
            assert_eq!(history.contains("secret"), transcripts == "full");
            assert_eq!(history.contains("ada"), transcripts == "full");
            let prompt = json!({"messageId":"user-message-1","meta":event_meta});
            assert_eq!(event["prompt"], prompt);
            assert_eq!(event["lastTurn"], json!({"number":1,"outcome":"completed","prompt":prompt}));
            break;
        }
    }
    let client = Remote::connect_once(connect_websocket(&url).await?).await?.client();
    // The relay can exit before it answers.
    let _ = client.attach::<Agent>(info.id).await?.prompt("exit".into()).await;
    while events.next_line().await?.is_some() {}
    assert!(!relay.wait().await?.success(), "a supervisor restarts a relay whose agent exited");
    assert!(connect_websocket(&url).await.is_err());
    Ok(())
}

#[derive(Debug, Error)]
enum TestError {
    #[error("relay stopped reporting")]
    Closed,
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Acp(#[from] agent_client_protocol::Error),
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    #[error(transparent)]
    Transport(#[from] TransportError),
    #[error(transparent)]
    Connect(#[from] WebSocketError),
    #[error(transparent)]
    Rpc(#[from] RpcError),
    #[error(transparent)]
    Agent(#[from] CallError<AgentError>),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}
