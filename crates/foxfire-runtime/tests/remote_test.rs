#![cfg(all(feature = "client", not(target_arch = "wasm32")))]

#[path = "reference/contract.rs"]
mod contract;
#[path = "reference/error.rs"]
mod error;

use contract::{Changed, Counter, CounterExt};
use foxfire_runtime::{Block, Event, StreamError};
use std::future::pending;
use std::pin::Pin;
use std::task::Poll;
use tokio::sync::mpsc::unbounded_channel;

use foxfire_runtime::{BlockId, FrameTransport, Remote, RpcError, RuntimeError, TransportError};
use futures::{SinkExt, StreamExt, poll};
use serde_json::{Value, json};
use thiserror::Error;

#[test]
fn runtime_errors_are_sanitized_and_bad_versions_are_not_fabricated() {
    let error = RpcError::from(RuntimeError::Factory("secret".into()));
    assert_eq!(error.data, json!({"kind":"unavailable"}));
    let malformed = RpcError { data: json!({"kind":"unsupported_version","actual":2}), ..error };
    assert_eq!(malformed.runtime(), RuntimeError::Unavailable);
}

#[tokio::test]
async fn outbound_budget_includes_requests_waiting_for_the_driver() -> Result<(), TestError> {
    let (remote, _peer) = connect().await?;
    let request = || Box::pin(remote.request("large", json!({"data":"x".repeat(6 * 1024 * 1024)})));
    let (mut a, mut b) = (request(), request());
    assert!(poll!(&mut a).is_pending());
    assert!(poll!(&mut b).is_pending());
    let result = poll!(request()).map_err(|error| error.runtime());
    assert_eq!(result, Poll::Ready(Err(RuntimeError::Busy)));
    Ok(())
}

#[tokio::test]
async fn flush_orders_cancellation_before_exit_and_late_replies_are_isolated() -> Result<(), TestError> {
    let (remote, mut peer) = connect().await?;
    let (call, original) = start(&mut peer, remote.request("block.call", json!({}))).await?;
    drop(call);
    remote.flush().await?;
    assert_eq!(
        receive(&mut peer).await?,
        json!({"jsonrpc":"2.0","method":"$/cancel_request","params":{"requestId":original["id"]}})
    );

    let (mut first, a) = start(&mut peer, remote.request("first", json!({}))).await?;
    let (second, b) = start(&mut peer, remote.request("second", json!({}))).await?;
    reply(&mut peer, &original, json!(false)).await?;
    reply(&mut peer, &b, json!(u64::MAX)).await?;
    assert_eq!(second.await?, u64::MAX);
    assert!(poll!(&mut first).is_pending());
    reply(&mut peer, &a, Value::Null).await?;
    assert_eq!(first.await?, Value::Null);
    Ok(())
}

#[tokio::test]
async fn routes_before_waking_subscriber_and_drains_before_terminal_error() -> Result<(), TestError> {
    let (remote, mut peer) = connect().await?;
    let id: BlockId = BLOCK.parse()?;
    let (opening, request) = start(&mut peer, remote.subscribe(id, Some("changed"))).await?;
    reply(&mut peer, &request, json!({"subscriptionId":"s", "sequence":7})).await?;
    for (method, params) in [
        (
            "block.event",
            json!({"subscriptionId":"s","event":"changed","source":id,"sequence":8,"revision":1,"origin":null,"data":true}),
        ),
        ("block.ended", json!({"subscriptionId":"s","reason":"lagged"})),
    ] {
        peer.outgoing.send(json!({"jsonrpc":"2.0","method":method,"params":params}).to_string()).await?;
    }
    let mut sub = opening.await?;
    assert_eq!(sub.initial, 7);
    assert_eq!(sub.next().await?.ok_or(TransportError)?["sequence"], 8);
    assert!(matches!(sub.next().await, Err(error) if error.data["kind"] == "lagged"));
    assert_eq!(sub.next().await?, None);
    Ok(())
}

#[tokio::test]
async fn abandoned_subscribe_reply_removes_the_server_route() -> Result<(), TestError> {
    let (remote, mut peer) = connect().await?;
    let (opening, request) = start(&mut peer, remote.subscribe(BLOCK.parse()?, None)).await?;
    drop(opening);
    assert_eq!(receive(&mut peer).await?["method"], "$/cancel_request");
    reply(&mut peer, &request, json!({"subscriptionId":"s", "snapshot":{"revision":0,"state":null}})).await?;
    let cleanup = receive(&mut peer).await?;
    assert_eq!(cleanup["method"], "block.unsubscribe");
    assert_eq!(cleanup["params"]["subscriptionId"], "s");
    Ok(())
}

#[tokio::test]
async fn watch_coalesces_and_unsubscribe_waits_for_acknowledgement() -> Result<(), TestError> {
    let (remote, mut peer) = connect().await?;
    let (opening, request) = start(&mut peer, remote.subscribe(BLOCK.parse()?, None)).await?;
    reply(&mut peer, &request, json!({"subscriptionId":"s", "snapshot":{"revision":0,"state":0}})).await?;
    let mut sub = opening.await?;
    assert_eq!(sub.initial["revision"], 0);
    for revision in 1..=2 {
        let params = json!({"subscriptionId":"s","snapshot":{"revision":revision,"state":revision}});
        peer.outgoing.send(json!({"jsonrpc":"2.0","method":"block.changed","params":params}).to_string()).await?;
    }
    let client = remote.client();
    let (barrier, request) = start(&mut peer, client.list()).await?;
    reply(&mut peer, &request, json!([])).await?;
    barrier.await?;
    assert_eq!(sub.next().await?.ok_or(TransportError)?["revision"], 2);
    let (mut removal, cleanup) = start(&mut peer, sub.unsubscribe()).await?;
    assert_eq!(cleanup["method"], "block.unsubscribe");
    assert!(poll!(&mut removal).is_pending());
    reply(&mut peer, &cleanup, Value::Null).await?;
    removal.await?;
    remote.flush().await?;
    assert!(poll!(peer.incoming.next()).is_pending());
    Ok(())
}

#[tokio::test]
async fn callback_is_connection_owned_and_cancel_waits_for_unsubscribe() -> Result<(), TestError> {
    let (remote, mut peer) = connect().await?;
    let client = remote.client();
    let (opening, request) = start(&mut peer, client.attach::<Counter>(BLOCK.parse()?)).await?;
    reply(
        &mut peer,
        &request,
        json!({"id":BLOCK,"kind":Counter::NAME,"version":Counter::VERSION,"lifetime":"runtime"}),
    )
    .await?;
    let source = opening.await?;
    let (read, request) = start(&mut peer, source.read(false)).await?;
    reply(&mut peer, &request, json!(0)).await?;
    assert_eq!(read.await.ok(), Some(0));
    let (other, _peer) = connect().await?;
    let handler = |_: Event<Changed>| async { Ok::<_, RuntimeError>(()) };
    assert!(matches!(other.client().on(&source, handler).await, Err(RuntimeError::Forbidden)));
    for cancel in [true, false] {
        let (tx, mut rx) = unbounded_channel();
        let (opening, request) = start(
            &mut peer,
            client.on(&source, move |event: Event<Changed>| {
                let _ = tx.send(event.data.value);
                pending::<Result<(), RuntimeError>>()
            }),
        )
        .await?;
        reply(&mut peer, &request, json!({"subscriptionId":"s","sequence":0})).await?;
        let guard = opening.await?;
        let params =
            json!({"subscriptionId":"s","source":BLOCK,"sequence":1,"revision":1,"origin":null,"data":{"value":42}});
        peer.outgoing.send(json!({"jsonrpc":"2.0","method":"block.event","params":params}).to_string()).await?;
        assert_eq!(rx.recv().await, Some(42));
        if cancel {
            let (mut stopping, request) = start(&mut peer, guard.cancel()).await?;
            assert_eq!(request["method"], "block.unsubscribe");
            assert!(poll!(&mut stopping).is_pending());
            reply(&mut peer, &request, Value::Null).await?;
            stopping.await;
        } else {
            drop(guard);
            assert_eq!(receive(&mut peer).await?["method"], "block.unsubscribe");
        }
        assert_eq!(rx.recv().await, None);
    }
    Ok(())
}

#[tokio::test]
async fn terminal_reasons_preserve_protocol_and_stream_semantics() -> Result<(), TestError> {
    let (remote, mut peer) = connect().await?;
    for (reason, kind, expected) in [
        ("closed", "", None),
        ("access_revoked", "forbidden", Some(StreamError::Revoked)),
        ("lagged", "lagged", Some(StreamError::Lagged)),
        ("failed", "failed", Some(StreamError::Failed)),
        ("future_reason", "future_reason", Some(StreamError::Failed)),
    ] {
        let (opening, request) = start(&mut peer, remote.subscribe(BLOCK.parse()?, None)).await?;
        reply(&mut peer, &request, json!({"subscriptionId":"s","snapshot":{}})).await?;
        let mut sub = opening.await?;
        let params = json!({"subscriptionId":"s","reason":reason});
        peer.outgoing.send(json!({"jsonrpc":"2.0","method":"block.ended","params":params}).to_string()).await?;
        let result = sub.next().await;
        if let Err(error) = &result {
            assert_eq!(error.data, json!({"kind":kind}));
            assert_eq!(error.message, kind);
        }
        assert_eq!(result.map_err(StreamError::from), expected.map_or(Ok(None), Err));
        assert_eq!(sub.next().await?, None);
    }
    Ok(())
}

const BLOCK: &str = "11111111111111111111111111111111:22222222222222222222222222222222";

#[derive(Debug, Error)]
enum TestError {
    #[error(transparent)]
    Transport(#[from] TransportError),
    #[error(transparent)]
    Rpc(#[from] RpcError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
}

async fn connect() -> Result<(Remote, FrameTransport), TestError> {
    let (link, mut peer) = FrameTransport::pair();
    let (opening, hello) = start(&mut peer, Remote::connect(link, Some("resume".into()))).await?;
    assert_eq!(hello["method"], "runtime.info");
    assert_eq!(hello["params"], json!({"resumeToken":"resume"}));
    reply(&mut peer, &hello, json!({"protocol":1,"runtimeId":"11111111111111111111111111111111","sessionId":"33333333333333333333333333333333","graceMs":0,"limits":{}})).await?;
    Ok((opening.await?, peer))
}

async fn start<T: Future>(peer: &mut FrameTransport, call: T) -> Result<(Pin<Box<T>>, Value), TestError> {
    let mut call = Box::pin(call);
    assert!(poll!(&mut call).is_pending());
    Ok((call, receive(peer).await?))
}

async fn receive(peer: &mut FrameTransport) -> Result<Value, TestError> {
    Ok(serde_json::from_str(&peer.incoming.next().await.ok_or(TransportError)??)?)
}

async fn reply(peer: &mut FrameTransport, request: &Value, result: Value) -> Result<(), TestError> {
    peer.outgoing.send(json!({"jsonrpc":"2.0","id":request["id"],"result":result}).to_string()).await?;
    Ok(())
}
