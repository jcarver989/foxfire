#[path = "relay/support.rs"]
mod support;

use agent_client_protocol::Stdio;
use agent_client_protocol::v2::schema::{PermissionOption, PermissionOptionKind, PromptRequest};
use foxfire_acp::testing::{FakeAgent, Question};
use foxfire_blocks::agent::{Agent, AgentExt, Answer};
use foxfire_runtime::{BlockKey, Lifetime, Remote, connect_websocket};
use libtest_mimic::{Arguments, Trial};
use serde_json::{Value, json};
use std::{env, process::Stdio as Pipe};
use support::TestError;
use tempfile::tempdir;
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
            Trial::test("events_with_allowlist", || Ok(exercise(true)?)),
            Trial::test("events_without_allowlist", || Ok(exercise(false)?)),
        ],
    )
    .exit()
}

#[tokio::main(flavor = "current_thread")]
async fn exercise(selected: bool) -> Result<(), TestError> {
    let root = tempdir()?;
    let mut command = Command::new(RELAY);
    command.args(["serve", "--listen", "127.0.0.1:0", "--events"]);
    if selected {
        for key in ["contextbridge/prompt", "tag", "missing"] {
            command.args(["--events-message-meta", key]);
        }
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
    assert_eq!(first, json!({"seq":1,"activity":"idle","pendingRequests":0}));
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
    agent.submit("private prompt".into(), Vec::new(), meta.as_object().cloned(), None).await?;
    drop((client, agent));
    let mut seq = 1;
    let mut until = async |pointer: &str| {
        loop {
            let line = events.next_line().await?.ok_or(TestError::Closed)?;
            assert!(!line.contains("private prompt") && !line.contains("secret"));
            let event: Value = serde_json::from_str(&line)?;
            seq += 1;
            assert_eq!(event["seq"], seq);
            if event.get("prompt").is_some() {
                assert_eq!(event["prompt"]["meta"], event_meta);
            }
            if event.pointer(pointer).and_then(Value::as_u64) == Some(1) {
                return Ok::<_, TestError>(event);
            }
        }
    };
    assert_eq!(until("/pendingRequests").await?["activity"], "requires_action");
    let other = Remote::connect_once(connect_websocket(&url).await?).await?.client();
    let agent = other.attach::<Agent>(info.id).await?;
    let request = agent.state().await?.state.pending[0].id;
    agent.answer(request, Answer::Choose("allow".into())).await?;
    let completed = until("/lastTurn/number").await?;
    let prompt = json!({"messageId":"user-message-1","meta":event_meta});
    assert_eq!(completed["activity"], "idle");
    assert_eq!(completed["pendingRequests"], 0);
    assert_eq!(completed["prompt"], prompt);
    assert_eq!(completed["lastTurn"], json!({"number":1,"outcome":"completed","prompt":prompt}));

    let state = agent.state().await?.state;
    assert_eq!(state.prompt.as_ref().and_then(|p| p.meta.as_ref()), meta.as_object());
    assert_eq!(state.last_turn.and_then(|turn| turn.prompt), state.prompt);

    drop(events);
    agent.prompt("after stdout closes".into()).await?;
    while !logs.next_line().await?.ok_or(TestError::Closed)?.contains("stopped reporting agent activity") {}
    let mut watch = agent.watch().await?;
    while watch.current().state.pending.is_empty() {
        watch.changed().await.map_err(|_| TestError::Closed)?;
    }
    agent.answer(watch.current().state.pending[0].id, Answer::Choose("allow".into())).await?;
    while watch.current().state.last_turn.as_ref().map(|turn| turn.number) != Some(2) {
        watch.changed().await.map_err(|_| TestError::Closed)?;
    }
    // The relay can exit before it answers.
    let _ = agent.prompt("exit".into()).await;
    assert!(!relay.wait().await?.success(), "a supervisor restarts a relay whose agent exited");
    assert!(connect_websocket(&url).await.is_err());
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn serve_agent() -> Result<(), TestError> {
    let allow = PermissionOption::new("allow", "Allow", PermissionOptionKind::AllowOnce);
    let (agent, mut requests) =
        FakeAgent::new("shared").prompt_asks("Continue?", Question::Permission(vec![allow])).capture();
    let exit_on_third_prompt = async {
        for _ in 0..3 {
            requests.received::<PromptRequest>().recv().await.ok_or(TestError::Closed)?;
        }
        Ok(())
    };
    tokio::select! {
        result = agent.agent().connect_to(Stdio::new()) => Ok(result?),
        result = exit_on_third_prompt => result,
    }
}
