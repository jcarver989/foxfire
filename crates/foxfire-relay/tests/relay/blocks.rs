use super::support::TestError;
use foxfire_blocks::diff::{Diff, DiffConfig, DiffExt};
use foxfire_blocks::workspace;
use foxfire_relay::{BlocksError, Serve};
use foxfire_runtime::{CallError, Catalog, MAX_FRAME_BYTES, Remote, RpcError, RuntimeError, connect_websocket};
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tempfile::tempdir;
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Command;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::tungstenite::http::header::{ORIGIN, SEC_WEBSOCKET_PROTOCOL};
use tokio_tungstenite::tungstenite::http::{HeaderValue, StatusCode};
use tokio_tungstenite::tungstenite::{Error, Message};
use tokio_tungstenite::{accept_async, accept_hdr_async, connect_async};

#[tokio::test]
async fn local_access_is_native_only_and_path_scoped() -> Result<(), TestError> {
    let url = serve(Vec::new()).await?;
    connect_websocket(&url).await?;
    assert!(connect_websocket(&url.replace("/blocks/v1", "/")).await.is_err());
    assert!(connect_websocket(&format!("{url}?query=test")).await.is_err());
    let mut request = url.into_client_request()?;
    request.headers_mut().insert(ORIGIN, HeaderValue::from_static("http://localhost"));
    assert!(matches!(connect_async(request).await, Err(Error::Http(r)) if r.status() == StatusCode::FORBIDDEN));
    Ok(())
}

#[tokio::test]
async fn client_forwards_deployment_headers_and_protocols_to_a_proxy() -> Result<(), TestError> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let mut request = format!("ws://{}/blocks/v1", listener.local_addr()?).into_client_request()?;
    request.headers_mut().insert("x-proxy-workspace", HeaderValue::from_static("example"));
    request.headers_mut().insert(SEC_WEBSOCKET_PROTOCOL, HeaderValue::from_static("proxy-protocol"));
    let proxy = async {
        let (stream, _) = listener.accept().await?;
        accept_hdr_async(stream, |request: &Request, mut response: Response| {
            assert_eq!(request.headers()["x-proxy-workspace"], "example");
            assert_eq!(request.headers()[SEC_WEBSOCKET_PROTOCOL], "proxy-protocol");
            response.headers_mut().insert(SEC_WEBSOCKET_PROTOCOL, HeaderValue::from_static("proxy-protocol"));
            Ok(response)
        })
        .await?;
        Ok::<_, TestError>(())
    };
    let (served, connected) = tokio::join!(proxy, connect_websocket(request));
    served?;
    connected?;
    Ok(())
}

#[tokio::test]
async fn native_connection_opens_a_workspace_runtime() -> Result<(), TestError> {
    let url = serve(Vec::new()).await?;
    let validate = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_foxfire-relay"));
        cmd.args(["validate", &url]);
        cmd
    };
    assert!(validate().status().await?.success());
    assert!(!validate().arg("--require-agent").output().await?.status.success());
    let connection = connect_websocket(&url).await?;
    let remote = Remote::connect(connection, None).await?;
    let client = remote.client();
    let original = client.list().await?;
    assert_eq!(original.len(), 1);
    let shared = workspace::ensure(&client).await?;
    assert_eq!(shared.id(), &original[0].id);
    assert!(shared.close().await.is_err());
    assert_ne!(shared.state().await?.state.workspace_id, "");
    let catalog: Catalog = serde_json::from_value(remote.request("runtime.describe", json!({})).await?)?;
    assert_eq!(catalog.blocks.len(), 4);
    for name in ["foxfire.workspace", "foxfire.file_tree", "foxfire.diff", "foxfire.review"] {
        assert!(catalog.blocks.iter().any(|block| block.name == name));
    }
    Ok(())
}

#[tokio::test]
async fn diff_writes_are_forbidden_before_argument_decoding() -> Result<(), TestError> {
    let url = serve(Vec::new()).await?;
    let remote = Remote::connect(connect_websocket(&url).await?, None).await?;
    let diff = remote.client().create::<Diff>(DiffConfig::default()).await?;
    assert!(matches!(diff.refresh().await, Err(CallError::Domain(_))));
    let args = json!({"blockId":diff.id(), "method":"repository_action", "args":{}});
    assert!(
        matches!(remote.request("block.call", args).await, Err(error) if error.runtime() == RuntimeError::Forbidden)
    );
    Ok(())
}

#[tokio::test]
async fn oversized_messages_are_rejected_in_both_directions() -> Result<(), TestError> {
    let url = serve(Vec::new()).await?;
    let mut connection = connect_websocket(&url).await?;
    assert!(connection.outgoing.send("x".repeat(MAX_FRAME_BYTES + 1)).await.is_err());
    let (mut socket, _) = connect_async(url).await?;
    // The peer can close as soon as it sees the frame length, before send finishes.
    match socket.send(Message::text("x".repeat(MAX_FRAME_BYTES + 1))).await {
        Ok(()) => assert!(matches!(socket.next().await, None | Some(Err(_) | Ok(Message::Close(_))))),
        Err(Error::Io(_)) => (),
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

#[tokio::test]
async fn browser_requires_an_exact_allowed_origin_and_no_relay_credentials() -> Result<(), TestError> {
    let url = serve(vec!["https://first.example".into(), ORIGIN_URL.into()]).await?;
    let request = |origin| {
        let mut request = url.as_str().into_client_request()?;
        request.headers_mut().insert(ORIGIN, HeaderValue::from_static(origin));
        Ok::<_, Error>(request)
    };
    let mut duplicate = request(ORIGIN_URL)?;
    duplicate.headers_mut().append(ORIGIN, HeaderValue::from_static(ORIGIN_URL));
    for denied in [request("https://other.example")?, request("https://app.example.evil")?, duplicate] {
        assert!(matches!(connect_async(denied).await, Err(Error::Http(r)) if r.status() == StatusCode::FORBIDDEN));
    }
    connect_async(request("https://first.example")?).await?;
    let (mut socket, response) = connect_async(request(ORIGIN_URL)?).await?;
    assert!(!response.headers().contains_key(SEC_WEBSOCKET_PROTOCOL));
    socket.send(Message::Ping(vec![1].into())).await?;
    assert_eq!(socket.next().await.ok_or(TestError::Closed)??, Message::Pong(vec![1].into()));
    socket.send(Message::binary(b"{}".to_vec())).await?;
    assert!(matches!(socket.next().await, None | Some(Err(_) | Ok(Message::Close(_)))));
    Ok(())
}

#[tokio::test]
async fn an_agent_that_cannot_start_leaves_nothing_listening() -> Result<(), TestError> {
    let root = tempdir()?;
    let address = TcpListener::bind("127.0.0.1:0").await?.local_addr()?;
    let relay = Serve {
        listen: address,
        cwd: Some(root.path().into()),
        agent: vec!["missing-agent".into()],
        ..Serve::default()
    };
    assert!(matches!(relay.serve(None).await, Err(BlocksError::Runtime(RuntimeError::Factory(_)))));
    assert!(TcpStream::connect(address).await.is_err());
    Ok(())
}

#[tokio::test]
async fn validator_reports_protocol_mismatch() -> Result<(), TestError> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("ws://{}/blocks/v1", listener.local_addr()?);
    let peer = async {
        let (stream, _) = listener.accept().await?;
        let mut socket = accept_async(stream).await?;
        let frame = socket.next().await.ok_or(TestError::Closed)??;
        let request: Value = serde_json::from_str(frame.to_text()?)?;
        let error = RpcError::from(RuntimeError::UnsupportedVersion { expected: 2, actual: 1 });
        let reply = json!({"jsonrpc":"2.0", "id":request["id"], "error":error});
        socket.send(Message::text(reply.to_string())).await?;
        Ok::<_, TestError>(())
    };
    let mut command = Command::new(env!("CARGO_BIN_EXE_foxfire-relay"));
    let (served, output) = tokio::join!(peer, command.args(["validate", &url]).output());
    served?;
    let output = output?;
    assert!(!output.status.success());
    let diagnostic = String::from_utf8_lossy(&output.stderr);
    assert!(diagnostic.contains("unsupported version: expected 2, got 1"), "{diagnostic}");
    Ok(())
}

const ORIGIN_URL: &str = "https://app.example";

async fn serve(allow_origin: Vec<String>) -> Result<String, TestError> {
    let root = tempdir()?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("ws://{}/blocks/v1", listener.local_addr()?);
    tokio::spawn(async move {
        Serve { allow_origin, cwd: Some(root.path().into()), ..Serve::default() }.serve(Some(listener)).await
    });
    Ok(url)
}
