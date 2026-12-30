#[path = "fixtures/permission_agent.rs"]
mod permission_agent;

use std::env;
use std::io;
use std::process::Stdio;
use std::time::Duration;

use foxfire_acp::conversation::ConversationContent;
use foxfire_blocks::{
    agent::{Activity, AgentState, Answer, HistoryPage},
    file_tree::FileTree,
    files::FileSelected,
    workspace::{self, WorkspaceState},
};
use foxfire_relay::{BlocksError, BlocksRelay};
use foxfire_runtime::{
    BlockInfo, BlockKey, FrameTransport, Grants, Lifetime, RpcServer, RuntimeError, Snapshot, StreamError,
};
use futures::StreamExt;
use libtest_mimic::{Arguments, Trial};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tempfile::tempdir;
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, BufReader, Lines};
use tokio::{
    net::TcpListener,
    process::{ChildStdout, Command},
    sync::{oneshot, watch},
};
use tokio_tungstenite::{accept_async, tungstenite::Error as SocketError};

const AGENT: &str = "--permission-agent";

// A test-only executable keeps libtest output off the ACP stream and out of release builds.
fn main() -> Result<(), TestError> {
    if env::args().nth(1).as_deref() == Some(AGENT) {
        return Ok(permission_agent::serve()?);
    }
    libtest_mimic::run(
        &Arguments::from_args(),
        vec![
            Trial::test("attach", || Ok(attach_opens_a_remote_workspace_view()?)),
            Trial::test("shared_tree", || Ok(separate_cli_processes_share_a_tree_with_a_rust_subscriber()?)),
            Trial::test("shared_agent", || Ok(cli_clients_share_agent_turns_and_keep_the_workspace_after_exit()?)),
        ],
    )
    .exit()
}

#[tokio::main(flavor = "current_thread")]
async fn attach_opens_a_remote_workspace_view() -> Result<(), TestError> {
    let root = tempdir()?;
    let runtime = workspace::builder(root.path()).await?.build()?;
    let server = RpcServer::new(&runtime, Duration::ZERO);
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("ws://{}/blocks/v1", listener.local_addr()?);
    let mut child = Command::new(env!("CARGO_BIN_EXE_foxfire"))
        .env("FOXFIRE_RUNTIME", "not-a-url")
        .args(["--agent", "missing-agent", "attach", "--runtime", &url])
        .kill_on_drop(true)
        .spawn()?;
    let (stream, _) = tokio::select! {
        result = child.wait() => panic!("attach exited before connecting: {}", result?),
        accepted = listener.accept() => accepted?,
    };
    let mut transport = FrameTransport::from_websocket(accept_async(stream).await?);
    let (subscribed, observed) = oneshot::channel();
    let mut subscribed = Some(subscribed);
    transport.incoming = transport
        .incoming
        .inspect(move |frame| {
            let Ok(frame) = frame else { return };
            let Ok(request) = serde_json::from_str::<Value>(frame) else { return };
            if request["method"] == "block.subscribe"
                && let Some(sender) = subscribed.take()
            {
                let _ = sender.send(());
            }
        })
        .boxed();
    let (_, grants) = watch::channel(Grants::all());
    tokio::select! {
        result = child.wait() => panic!("attach exited before subscribing: {}", result?),
        () = server.serve(transport, "test".into(), grants) => return Err(TestError::Closed),
        result = observed => result.map_err(|_| TestError::Closed)?,
    }
    child.kill().await?;
    Ok(runtime.shutdown().await?)
}

#[tokio::main(flavor = "current_thread")]
async fn separate_cli_processes_share_a_tree_with_a_rust_subscriber() -> Result<(), TestError> {
    let root = tempdir()?;
    let runtime = workspace::builder(root.path()).await?.build()?;
    let server = RpcServer::new(&runtime, Duration::ZERO);
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("ws://{}/blocks/v1", listener.local_addr()?);
    let exercise = async {
        let kind = "foxfire.file_tree";
        let descriptor: Value = cli(&url, &["api", "describe", kind]).await?;
        assert_eq!(descriptor["name"], kind);
        assert_eq!(cli::<Value>(&url, &["api", "describe", "foxfire.file_tree.select"]).await?["name"], "select");
        let created: BlockInfo = cli(&url, &["block", "create", kind, "{}"]).await?;
        assert_eq!(created.version, descriptor["version"]);
        cli::<Value>(&url, &["block", "close", &created.id.to_string()]).await?;
        let ensure = ["block", "ensure", "shared", kind, "{}"];
        let info: BlockInfo = cli(&url, &ensure).await?;
        assert_eq!(descriptor["version"], info.version);
        assert_eq!(info.lifetime, Lifetime::Runtime);
        assert_eq!(cli::<BlockInfo>(&url, &ensure).await?.id, info.id);
        let tree = runtime.client().attach::<FileTree>(info.id).await?;
        let mut events = tree.events::<FileSelected>().await?;
        let id = info.id.to_string();
        cli::<Value>(&url, &["block", "call", &id, "select", r#"{"path":"notes"}"#]).await?;
        let event = events.next().await.ok_or(TestError::Closed)??;
        assert_eq!(event.source, info.id);
        assert_eq!(event.data.path.as_str(), "notes");
        cli::<Value>(&url, &["block", "close", &id]).await?;
        assert!(events.next().await.is_none());
        Ok::<_, TestError>(runtime.shutdown().await?)
    };
    tokio::pin!(exercise);
    let (_, grants) = watch::channel(Grants::all());
    loop {
        let (stream, _) = tokio::select! {
            result = &mut exercise => return result,
            accepted = listener.accept() => accepted?,
        };
        let socket = accept_async(stream).await?;
        let mut transport = FrameTransport::from_websocket(socket);
        let mut described = None;
        transport.incoming = transport
            .incoming
            .inspect(move |frame| {
                let Ok(frame) = frame else { return };
                let Ok(request) = serde_json::from_str::<Value>(frame) else { return };
                match request["method"].as_str() {
                    Some("runtime.describe") => described = request["params"]["type"].as_str().map(str::to_owned),
                    Some("block.create" | "block.ensure") => {
                        assert_eq!(described.as_deref(), request["params"]["type"].as_str());
                    }
                    _ => {}
                }
            })
            .boxed();
        server.serve(transport, "test".into(), grants.clone()).await;
    }
}

#[tokio::main(flavor = "current_thread")]
async fn cli_clients_share_agent_turns_and_keep_the_workspace_after_exit() -> Result<(), TestError> {
    let root = tempdir()?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("ws://{}/blocks/v1", listener.local_addr()?);
    let relay = BlocksRelay::new(None).with_agent(vec![env::current_exe()?.display().to_string(), AGENT.into()]);
    let exercise = async {
        let blocks: Vec<BlockInfo> = cli(&url, &["block", "list"]).await?;
        let agent = blocks.iter().find(|b| b.kind == "foxfire.agent").ok_or(TestError::MissingAgent)?;
        assert_eq!(agent.key.as_ref().map(BlockKey::as_str), Some("agent/default"));
        assert_eq!(agent.lifetime, Lifetime::Runtime);
        let id = agent.id.to_string();
        for args in [&["block", "create", "foxfire.agent", "{}"][..], &["block", "close", &id]] {
            let output = cli_command(&url, args).output().await?;
            assert!(!output.status.success(), "only the host controls the agent process");
        }
        let workspace: BlockInfo = cli(&url, &["block", "ensure", "workspace", "foxfire.workspace", "{}"]).await?;
        let mut watcher =
            cli_command(&url, &["block", "watch", &id]).stdout(Stdio::piped()).kill_on_drop(true).spawn()?;
        let mut states = BufReader::new(watcher.stdout.take().ok_or(TestError::Closed)?).lines();
        wait_for(&mut states, Activity::Idle).await?;
        let call = async |method: &str, params: Value| {
            cli::<Value>(&url, &["block", "call", &id, method, &params.to_string()]).await
        };
        call("prompt", json!({"text":"first"})).await?;
        let pending = wait_for(&mut states, Activity::RequiresAction).await?;
        let snapshot: Snapshot<AgentState> = cli(&url, &["block", "state", &id]).await?;
        assert_eq!(snapshot.state.pending, pending.pending);
        let request_id = pending.pending[0].id;
        call("answer", json!({"requestId": request_id, "answer": Answer::Choose("allow".into())})).await?;
        wait_for(&mut states, Activity::Idle).await?;
        let history: HistoryPage = cli(&url, &["block", "call", &id, "history", "{}"]).await?;
        let messages: Vec<_> = history.patch.items.iter().map(|item| item.content().clone()).collect();
        assert!(messages.contains(&ConversationContent::User(vec!["first".into()])));
        assert!(messages.contains(&ConversationContent::Assistant(vec!["allowed".into()])));

        call("prompt", json!({"text":"second"})).await?;
        let pending = wait_for(&mut states, Activity::RequiresAction).await?;
        assert_ne!(pending.pending[0].id, request_id);
        call("cancel", json!({})).await?;
        wait_for(&mut states, Activity::Idle).await?;
        call("prompt", json!({"text":"exit"})).await?;
        while states.next_line().await?.is_some() {}
        assert!(watcher.wait().await?.success());
        let blocks: Vec<BlockInfo> = cli(&url, &["block", "list"]).await?;
        assert!(!blocks.iter().any(|b| b.id == agent.id));
        let state: Snapshot<WorkspaceState> = cli(&url, &["block", "state", &workspace.id.to_string()]).await?;
        assert_ne!(state.state.workspace_id, "");
        Ok::<_, TestError>(())
    };
    tokio::select! {
        result = exercise => result,
        result = relay.serve(listener, root.path()) => {
            result?;
            Err(TestError::Closed)
        }
    }
}

async fn wait_for(lines: &mut Lines<BufReader<ChildStdout>>, activity: Activity) -> Result<AgentState, TestError> {
    while let Some(line) = lines.next_line().await? {
        let snapshot: Snapshot<AgentState> = serde_json::from_str(&line)?;
        if snapshot.state.activity == activity {
            assert_eq!(snapshot.state.pending.len(), usize::from(activity == Activity::RequiresAction));
            return Ok(snapshot.state);
        }
    }
    Err(TestError::Closed)
}

fn cli_command(url: &str, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_foxfire"));
    command.env("FOXFIRE_RUNTIME", url).args(args).arg("--json");
    command
}

async fn cli<T: DeserializeOwned>(url: &str, args: &[&str]) -> Result<T, TestError> {
    let output = cli_command(url, args).output().await?;
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    Ok(serde_json::from_slice(&output.stdout)?)
}

#[derive(Debug, Error)]
enum TestError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Socket(#[from] SocketError),
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    #[error(transparent)]
    Stream(#[from] StreamError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Relay(#[from] BlocksError),
    #[error(transparent)]
    Acp(#[from] agent_client_protocol::Error),
    #[error("agent/default was not listed")]
    MissingAgent,
    #[error("stream closed early")]
    Closed,
}
