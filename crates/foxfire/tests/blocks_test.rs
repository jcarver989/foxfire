use std::io;
use std::time::Duration;

use foxfire_blocks::{file_tree::FileTree, files::FileSelected, workspace};
use foxfire_runtime::{BlockInfo, FrameTransport, Grants, Lifetime, RpcServer, RuntimeError, StreamError};
use futures::StreamExt;
use serde_json::Value;
use tempfile::tempdir;
use thiserror::Error;
use tokio::{net::TcpListener, process::Command, sync::watch};
use tokio_tungstenite::{accept_async, tungstenite::Error as SocketError};

#[tokio::test]
async fn separate_cli_processes_share_a_tree_with_a_rust_subscriber() -> Result<(), TestError> {
    let root = tempdir()?;
    let runtime = workspace::builder(root.path()).await?.build()?;
    let server = RpcServer::new(&runtime, Duration::ZERO);
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("ws://{}/blocks/v1", listener.local_addr()?);
    let exercise = async {
        let kind = "foxfire.file_tree";
        let descriptor = cli(&url, &["api", "describe", kind]).await?;
        assert_eq!(descriptor["name"], kind);
        assert_eq!(cli(&url, &["api", "describe", "foxfire.file_tree.select"]).await?["name"], "select");
        let ensure = ["block", "ensure", "shared", kind, "{}"];
        let info: BlockInfo = serde_json::from_value(cli(&url, &ensure).await?)?;
        assert_eq!(descriptor["version"], info.version);
        assert_eq!(info.lifetime, Lifetime::Runtime);
        assert_eq!(cli(&url, &ensure).await?["id"], info.id.to_string());
        let tree = runtime.client().attach::<FileTree>(info.id).await?;
        let mut events = tree.events::<FileSelected>().await?;
        let id = info.id.to_string();
        cli(&url, &["block", "call", &id, "select", r#"{"path":"notes"}"#]).await?;
        let event = events.next().await.ok_or(TestError::Closed)??;
        assert_eq!(event.source, info.id);
        assert_eq!(event.data.path.as_str(), "notes");
        cli(&url, &["block", "close", &id]).await?;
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
        server.serve(FrameTransport::from_websocket(socket), "test".into(), grants.clone()).await;
    }
}

async fn cli(url: &str, args: &[&str]) -> Result<Value, TestError> {
    let output = Command::new(env!("CARGO_BIN_EXE_foxfire"))
        .env("FOXFIRE_RUNTIME", url)
        .args(args)
        .arg("--json")
        .output()
        .await?;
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
    #[error("event stream closed early")]
    Closed,
}
