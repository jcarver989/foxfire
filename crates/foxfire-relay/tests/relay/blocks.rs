use super::support::TestError;
use foxfire_relay::BlocksRelay;
use foxfire_runtime::{Catalog, MAX_FRAME_BYTES, Remote, connect_websocket};
use futures::{SinkExt, StreamExt};
use serde_json::json;
use tempfile::tempdir;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::tungstenite::http::header::{ORIGIN, SEC_WEBSOCKET_PROTOCOL};
use tokio_tungstenite::tungstenite::http::{HeaderValue, StatusCode};
use tokio_tungstenite::tungstenite::{Error, Message};
use tokio_tungstenite::{accept_hdr_async, connect_async};

#[tokio::test]
async fn local_access_is_native_only_and_path_scoped() -> Result<(), TestError> {
    let url = serve(BlocksRelay::new(None)).await?;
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
    let url = serve(BlocksRelay::new(None)).await?;
    let connection = connect_websocket(&url).await?;
    let remote = Remote::connect(connection, None).await?;
    let catalog: Catalog = serde_json::from_value(remote.request("runtime.describe", json!({})).await?)?;
    assert_eq!(catalog.blocks.len(), 4);
    for name in ["foxfire.workspace", "foxfire.file_tree", "foxfire.diff", "foxfire.review"] {
        assert!(catalog.blocks.iter().any(|block| block.name == name));
    }
    Ok(())
}

#[tokio::test]
async fn oversized_messages_are_rejected_in_both_directions() -> Result<(), TestError> {
    let url = serve(BlocksRelay::new(None)).await?;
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
async fn browser_requires_one_exact_origin_and_no_relay_credentials() -> Result<(), TestError> {
    let url = serve(BlocksRelay::new(Some(ORIGIN_URL.into()))).await?;
    let request = |origin| {
        let mut request = url.as_str().into_client_request()?;
        request.headers_mut().insert(ORIGIN, HeaderValue::from_static(origin));
        Ok::<_, Error>(request)
    };
    let mut duplicate = request(ORIGIN_URL)?;
    duplicate.headers_mut().append(ORIGIN, HeaderValue::from_static(ORIGIN_URL));
    for denied in [request("https://other.example")?, duplicate] {
        assert!(matches!(connect_async(denied).await, Err(Error::Http(r)) if r.status() == StatusCode::FORBIDDEN));
    }
    let (mut socket, response) = connect_async(request(ORIGIN_URL)?).await?;
    assert!(!response.headers().contains_key(SEC_WEBSOCKET_PROTOCOL));
    socket.send(Message::Ping(vec![1].into())).await?;
    assert_eq!(socket.next().await.ok_or(TestError::Closed)??, Message::Pong(vec![1].into()));
    socket.send(Message::binary(b"{}".to_vec())).await?;
    assert!(matches!(socket.next().await, None | Some(Err(_) | Ok(Message::Close(_)))));
    Ok(())
}

const ORIGIN_URL: &str = "https://app.example";

async fn serve(relay: BlocksRelay) -> Result<String, TestError> {
    let root = tempdir()?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("ws://{}/blocks/v1", listener.local_addr()?);
    tokio::spawn(async move { relay.serve(listener, root.path()).await });
    Ok(url)
}
