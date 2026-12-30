use std::sync::atomic::Ordering;
use std::time::Duration;

use foxfire_runtime::prelude::*;
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::advance;

use crate::reference::{Changed, Counter, Rejection, Set};
use crate::runtime::{Fixture, TestError, TestResult, link};

#[tokio::test]
async fn one_shot_connections_release_capacity_without_waiting_for_grace() -> TestResult {
    let fixture = Fixture::builder().limits(|limits| limits.sessions = 2).build()?;
    for _ in 0..3 {
        let (link, task) = peer(&fixture);
        let remote = Remote::connect_once(link).await?;
        assert!(remote.info().resume_token.is_none());
        assert_eq!(remote.info().grace_ms, 0);
        drop(remote);
        task.await?;
    }
    fixture.shutdown().await
}

#[tokio::test]
async fn a_private_key_does_not_disclose_a_conflict_to_another_session() -> TestResult {
    let fixture = Fixture::builder().build()?;
    let key = BlockKey::parse("private")?;
    let _owner = fixture.client.ensure::<Counter>(key.clone(), 1).lifetime(Lifetime::Session).await?;
    let (other, _) = reader(&fixture).await?;
    let result = other.client().ensure::<Counter>(key, 1).lifetime(Lifetime::Session).await;
    assert!(matches!(result, Err(RuntimeError::NotFound | RuntimeError::Forbidden)));
    fixture.shutdown().await
}

#[tokio::test(start_paused = true)]
async fn resume_is_atomic_rotates_and_expires_only_private_blocks() -> TestResult {
    let fixture = Fixture::builder().build()?;
    let server = RpcServer::new(&fixture.runtime, GRACE);
    let (owner, task) = connect(&server, "owner", None).await?;
    let token = owner.info().resume_token.clone().ok_or(TestError::Ended)?;
    let id = owner.info().session_id;
    let private = *owner.client().create::<Counter>(1).lifetime(Lifetime::Session).await?.id();
    let shared = *owner.client().create::<Counter>(2).await?.id();
    assert!(
        matches!(connect(&server,"owner",Some(token.clone())).await,Err(e) if e.runtime()==RuntimeError::SessionExpired)
    );
    let (other, _) = connect(&server, "other", None).await?;
    assert_eq!(other.client().list().await?.len(), 1);
    assert!(matches!(other.client().attach::<Counter>(private).await, Err(RuntimeError::NotFound)));
    drop(owner);
    task.await?;
    assert!(
        matches!(connect(&server,"other",Some(token.clone())).await,Err(e) if e.runtime()==RuntimeError::SessionExpired)
    );
    let server = RpcServer::new(&fixture.runtime, GRACE);
    let (a, b) =
        tokio::join!(connect(&server, "owner", Some(token.clone())), connect(&server, "owner", Some(token.clone())));
    let (resumed, task) = match (a, b) {
        (Ok(winner), Err(e)) | (Err(e), Ok(winner)) if e.runtime() == RuntimeError::SessionExpired => winner,
        _ => panic!("exactly one claim must succeed"),
    };
    assert_eq!(resumed.info().session_id, id);
    assert_eq!(resumed.client().attach::<Counter>(private).await?.state().await?.state, 1);
    let rotated = resumed.info().resume_token.clone().ok_or(TestError::Ended)?;
    assert_ne!(rotated, token);
    drop(resumed);
    task.await?;
    advance(GRACE).await;
    assert!(matches!(connect(&server,"owner",Some(rotated)).await,Err(e) if e.runtime()==RuntimeError::SessionExpired));
    while fixture.client.list().await?.len() != 1 {
        tokio::task::yield_now().await;
    }
    assert_eq!(fixture.client.list().await?[0].id, shared);
    fixture.shutdown().await
}

#[tokio::test]
async fn grants_filter_discovery_recheck_calls_and_end_live_subscriptions() -> TestResult {
    let (fixture, counter) = Fixture::builder().counter(1).await?;
    let (remote, policy) = reader(&fixture).await?;
    let handle = remote.client().attach::<Counter>(*counter.id()).await?;
    let mut events = remote.subscribe(*counter.id(), Some(Changed::NAME)).await?;
    policy.send_replace(Grants::new(|access| !matches!(access, Access::Inspect(_))));
    assert!(matches!(events.next().await,Err(e) if e.runtime()==RuntimeError::Forbidden));
    assert!(matches!(handle.call(Set::now(2)).await, Err(CallError::Runtime(RuntimeError::Forbidden))));
    policy.send_replace(Grants::all());
    let mut events = remote.subscribe(*counter.id(), Some(Changed::NAME)).await?;
    policy.send_replace(Grants::new(|access| matches!(access, Access::Inspect(_) | Access::State(_))));
    assert!(matches!(events.next().await,Err(e) if e.runtime()==RuntimeError::Forbidden));
    assert_eq!(remote.client().describe().await?.blocks, []);
    assert_eq!(handle.state().await?.state, 1);
    assert!(matches!(handle.call(Set::now(2)).await, Err(CallError::Runtime(RuntimeError::Forbidden))));
    assert_eq!(handle.close().await, Err(RuntimeError::Forbidden));
    assert!(matches!(remote.client().create::<Counter>(2).await, Err(RuntimeError::Forbidden)));
    assert_eq!(counter.state().await?.state, 1);
    policy.send_replace(Grants::all());
    assert!(matches!(
        handle.call(Set { reject: true, ..Set::now(3) }).await,
        Err(CallError::Domain(Rejection::Rejected))
    ));
    fixture.shutdown().await
}

#[tokio::test]
async fn cancellation_interrupts_only_the_matching_request_and_late_results_are_isolated() -> TestResult {
    let (fixture, counter) = Fixture::builder().counter(1).await?;
    let (remote, _) = reader(&fixture).await?;
    let mut read =
        Box::pin(remote.request("block.call", json!({"blockId":counter.id(),"method":"read","args":{"gated":true}})));
    tokio::select! {
        ()=fixture.controls.read.entered.notified()=>{},
        _=&mut read=>panic!("read returned before release"),
    }
    let sibling = remote.client().create::<Counter>(4).await?;
    drop(read);
    fixture.controls.cancelled.notified().await;
    assert_eq!(sibling.state().await?.state, 4);
    fixture.controls.read.release.notify_one();
    assert_eq!(counter.state().await?.state, 1);
    fixture.shutdown().await
}

#[tokio::test(start_paused = true)]
async fn disconnect_during_creation_releases_the_reservation_at_expiry() -> TestResult {
    let fixture = Fixture::builder().limits(|limits| limits.instances = 1).build()?;
    fixture.controls.hold_factory.store(true, Ordering::Relaxed);
    let (mut peer, task) = peer(&fixture);
    request(&mut peer, "runtime.info", json!({})).await?;
    let params = json!({"key":"pending","type":Counter::NAME,"version":1,"config":1,"lifetime":"session"});
    send(&mut peer, "block.ensure", params).await?;
    fixture.controls.opening.entered.notified().await;
    drop(peer);
    task.await?;
    advance(GRACE).await;
    loop {
        match fixture.client.ensure::<Counter>(BlockKey::parse("pending")?, 2).await {
            Err(RuntimeError::KeyConflict | RuntimeError::Closed) => tokio::task::yield_now().await,
            result => {
                assert_eq!(result?.state().await?.state, 2);
                break;
            }
        }
    }
    fixture.shutdown().await
}

#[tokio::test]
async fn a_stalled_writer_reports_event_lag_without_stalling_the_actor() -> TestResult {
    let (fixture, counter) = Fixture::builder().limits(|limits| limits.event_buffer = 1).counter(1).await?;
    let (mut peer, _) = peer(&fixture);
    request(&mut peer, "runtime.info", json!({})).await?;
    let reply =
        request(&mut peer, "block.subscribe", json!({"blockId":counter.id(),"kind":"event","event":Changed::NAME}))
            .await?;
    assert_eq!(reply["result"]["sequence"], 0);
    for i in 0..32 {
        counter.call(Set::now(i)).await?;
    }
    loop {
        let frame = receive(&mut peer).await?;
        if frame["method"] == "block.ended" {
            assert_eq!(frame["params"]["reason"], "lagged");
            break;
        }
        assert_eq!(frame["method"], "block.event");
    }
    fixture.shutdown().await
}

#[tokio::test]
async fn handshake_precedes_dispatch_and_wire_errors_are_structured() -> TestResult {
    let fixture = Fixture::builder().build()?;
    let (mut peer, _) = peer(&fixture);
    for (frame, code) in [("{", -32700), ("[]", -32600)] {
        peer.outgoing.send(frame.into()).await?;
        assert_eq!(receive(&mut peer).await?["error"]["code"], code);
    }
    assert_eq!(request(&mut peer, "block.list", json!({})).await?["error"]["data"]["kind"], "forbidden");
    let invalid = request(&mut peer, "runtime.info", json!({"resumeToken":null})).await?;
    assert_eq!(invalid["error"]["code"], -32602);
    let error = request(&mut peer, "runtime.info", json!({"protocol":2})).await?;
    assert_eq!(error["error"]["data"], json!({"kind":"unsupported_version","expected":1,"actual":2}));
    request(&mut peer, "runtime.info", json!({})).await?;
    assert_eq!(request(&mut peer, "agent.call", json!({})).await?["error"]["code"], -32601);
    assert_eq!(request(&mut peer, "block.list", json!({"extra":true})).await?["error"]["code"], -32602);
    let error = request(&mut peer, "block.create", json!({"type":Counter::NAME,"version":2,"config":1})).await?;
    assert_eq!(error["error"]["data"]["kind"], "unsupported_version");
    assert_eq!(fixture.controls.factories.load(Ordering::Relaxed), 0);
    fixture.shutdown().await
}

#[tokio::test]
async fn revocation_interrupts_an_outstanding_call() -> TestResult {
    let (fixture, counter) = Fixture::builder().counter(1).await?;
    let (remote, policy) = reader(&fixture).await?;
    let read = remote.request("block.call", json!({"blockId":counter.id(),"method":"read","args":{"gated":true}}));
    let revoke = async {
        fixture.controls.read.entered.notified().await;
        policy.send_replace(Grants::new(|_| false));
        fixture.controls.read.release.notify_one();
    };
    let (result, ()) = tokio::join!(read, revoke);
    assert!(matches!(result, Err(error) if error.runtime() == RuntimeError::Forbidden));
    fixture.shutdown().await
}

#[tokio::test]
async fn transport_loss_is_not_a_runtime_rejection() -> TestResult {
    let (fixture, counter) = Fixture::builder().counter(1).await?;
    let server = RpcServer::new(&fixture.runtime, GRACE);
    let (remote, task) = connect(&server, "reader", None).await?;
    let handle = remote.client().attach::<Counter>(*counter.id()).await?;
    task.abort();
    assert!(task.await.is_err());
    let error = handle.state().await.expect_err("connection lost");
    assert_eq!(error, RuntimeError::TransportLost);
    fixture.shutdown().await
}

#[tokio::test]
async fn event_cursor_and_origin_match_typed_local_dispatch() -> TestResult {
    let (fixture, counter) = Fixture::builder().counter(1).await?;
    counter.call(Set::now(2)).await?;
    let (remote, _) = reader(&fixture).await?;
    let mut events = remote.subscribe(*counter.id(), Some(Changed::NAME)).await?;
    assert_eq!(events.initial, 1);
    let handle = remote.client().attach::<Counter>(*counter.id()).await?;
    handle.call(Set::now(3)).await?;
    let event = events.next().await?.ok_or(TestError::Ended)?;
    assert_eq!(event["origin"], json!(remote.info().session_id));
    assert_eq!(event["sequence"], 2);
    assert_eq!(event["revision"], counter.state().await?.revision);
    assert_eq!(event["data"], json!({"value":3}));
    handle.close().await?;
    assert_eq!(events.next().await?, None);
    fixture.shutdown().await
}

const GRACE: Duration = Duration::from_secs(10);

fn peer(fixture: &Fixture) -> (FrameTransport, JoinHandle<()>) {
    link(&RpcServer::new(&fixture.runtime, GRACE), "reader", watch::channel(Grants::all()).1)
}

async fn reader(fixture: &Fixture) -> TestResult<(Remote, watch::Sender<Grants>)> {
    let (policy, grants) = watch::channel(Grants::all());
    let (peer, _) = link(&RpcServer::new(&fixture.runtime, GRACE), "reader", grants);
    Ok((Remote::connect(peer, None).await?, policy))
}

async fn connect(
    server: &RpcServer,
    principal: &str,
    token: Option<String>,
) -> Result<(Remote, JoinHandle<()>), RpcError> {
    let (peer, task) = link(server, principal, watch::channel(Grants::all()).1);
    Ok((Remote::connect(peer, token).await?, task))
}
async fn send(peer: &mut FrameTransport, method: &str, params: Value) -> TestResult {
    Ok(peer.outgoing.send(json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}).to_string()).await?)
}

async fn request(peer: &mut FrameTransport, method: &str, params: Value) -> TestResult<Value> {
    send(peer, method, params).await?;
    receive(peer).await
}

async fn receive(peer: &mut FrameTransport) -> TestResult<Value> {
    Ok(serde_json::from_str(&peer.incoming.next().await.ok_or(TestError::Ended)??)?)
}
