use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use foxfire_runtime::prelude::*;
use futures::{StreamExt, poll};
use tokio::sync::mpsc;
use tokio::task::LocalSet;

use super::{Fixture, TestError, TestResult, next_event};
use crate::reference::{Changed, Counter, Gate, Read, Rejection, Set};

#[tokio::test]
async fn watches_coalesce_while_events_preserve_repeated_assignments() -> TestResult {
    let fixture = Fixture::builder().build()?;
    for client in fixture.clients().await? {
        let source = client.create::<Counter>(5).await?;
        let mut watch = source.watch().await?;
        assert_eq!((watch.current().revision, watch.current().state), (0, 5));
        source.call(Set::now(6)).await?;
        let mut events = source.events::<Changed>().await?;
        assert!(poll!(events.next()).is_pending());
        source.call(Set::now(6)).await?;
        source.call(Set::now(7)).await?;
        let latest = watch.changed().await?;
        assert_eq!((latest.revision, latest.state), (2, 7));
        let repeated = next_event(&mut events).await?;
        let changed = next_event(&mut events).await?;
        assert_eq!(&repeated.source, source.id());
        assert_eq!(repeated.origin, Some(client.id()));
        assert_eq!((repeated.revision, repeated.data.value), (1, 6));
        assert_eq!((changed.revision, changed.data.value), (2, 7));
        assert!(changed.sequence > repeated.sequence);
        assert!(poll!(Box::pin(watch.changed())).is_pending());
        source.close().await?;
        assert!(events.next().await.is_none());
        assert!(watch.changed().await.is_err());
    }
    fixture.shutdown().await
}

#[tokio::test]
async fn concurrent_watch_installation_cannot_miss_a_commit() -> TestResult {
    let fixture = Fixture::builder().build()?;
    for client in fixture.clients().await? {
        let source = client.create::<Counter>(0).await?;
        let (watch, write) = tokio::join!(source.watch(), source.call(Set::now(1)));
        write?;
        let mut watch = watch?;
        let observed = if watch.current().revision == 0 { watch.changed().await? } else { watch.current() };
        assert_eq!((observed.revision, observed.state), (1, 1));
    }
    fixture.shutdown().await
}

#[tokio::test]
async fn caller_owned_local_task_can_cancel_next_and_receive_only_its_source() -> TestResult {
    let (fixture, source) = Fixture::builder().counter(0).await?;
    let other = fixture.client.create::<Counter>(0).await?;
    let mut events = source.events::<Changed>().await?;
    let local = LocalSet::new();
    let displayed = Rc::new(Cell::new(0));
    let view = displayed.clone();
    assert!(poll!(events.next()).is_pending());
    let consumer = local.spawn_local(async move {
        let event = next_event(&mut events).await?;
        view.set(event.data.value);
        Ok::<_, TestError>(event.source)
    });
    other.call(Set::now(9)).await?;
    source.call(Set::now(4)).await?;
    assert_eq!(&local.run_until(consumer).await??, source.id());
    assert_eq!(displayed.get(), 4);
    fixture.shutdown().await
}

#[tokio::test]
async fn lag_is_terminal_and_does_not_block_a_fast_subscriber() -> TestResult {
    let (fixture, source) = Fixture::builder()
        .limits(|limits| {
            limits.event_buffer = 1;
            limits.subscriptions = 2;
        })
        .counter(0)
        .await?;
    let mut slow = source.events::<Changed>().await?;
    let mut fast = source.events::<Changed>().await?;
    for value in 1..=3 {
        source.call(Set::now(value)).await?;
        assert_eq!(next_event(&mut fast).await?.data.value, value);
    }
    assert!(matches!(source.watch().await, Err(RuntimeError::LimitExceeded)));
    assert!(matches!(slow.next().await, Some(Err(StreamError::Lagged))));
    assert!(slow.next().await.is_none());
    let mut replacement = source.events::<Changed>().await?;
    assert!(poll!(replacement.next()).is_pending());
    source.call(Set::now(4)).await?;
    source.close().await?;
    assert_eq!(next_event(&mut fast).await?.data.value, 4);
    assert_eq!(next_event(&mut replacement).await?.data.value, 4);
    assert!(fast.next().await.is_none());
    fixture.shutdown().await
}

#[tokio::test]
async fn callbacks_can_reenter_and_continue_after_domain_errors() -> TestResult {
    let fixture = Fixture::builder().build()?;
    for client in fixture.clients().await? {
        let source = client.create::<Counter>(0).await?;
        let other = client.create::<Counter>(0).await?;
        let reader = source.clone();
        let (tx, mut received) = mpsc::unbounded_channel();
        let mut guard = client
            .on(&source, move |event: Event<Changed>| {
                let reader = reader.clone();
                let tx = tx.clone();
                async move {
                    let current = reader.call(Read { gated: false }).await?;
                    let _ = tx.send((event.data.value, current));
                    if current == 1 {
                        return Err(CallError::Domain(Rejection::Rejected));
                    }
                    Ok(())
                }
            })
            .await?;
        let (sibling_guard, mut sibling) = record_values(&client, &source).await?;
        other.call(Set::now(99)).await?;
        for value in 1..=2 {
            source.call(Set::now(value)).await?;
            assert_eq!(received.recv().await, Some((value, value)));
            assert_eq!(sibling.recv().await, Some(value));
        }
        drop(sibling_guard);
        assert_eq!(sibling.recv().await, None);
        source.close().await?;
        guard.finished().await?;
        guard.cancel().await;
    }
    fixture.shutdown().await
}

#[tokio::test]
async fn explicit_cancel_joins_the_callback_and_restores_capacity() -> TestResult {
    let fixture = Fixture::builder().limits(|limits| limits.subscriptions = 1).build()?;
    for client in fixture.clients().await? {
        let source = client.create::<Counter>(0).await?;
        let (guard, mut received) = record_values(&client, &source).await?;
        assert!(matches!(source.events::<Changed>().await, Err(RuntimeError::Busy | RuntimeError::LimitExceeded)));
        source.call(Set::now(1)).await?;
        assert_eq!(received.recv().await, Some(1));
        guard.cancel().await;
        assert!(received.is_closed());
        let mut replacement = source.events::<Changed>().await?;
        source.call(Set::now(2)).await?;
        assert_eq!(next_event(&mut replacement).await?.data.value, 2);
        drop(replacement);
        source.close().await?;
    }
    fixture.shutdown().await
}

#[tokio::test]
async fn finished_reports_lag_when_a_callback_falls_behind() -> TestResult {
    let (fixture, source) = Fixture::builder().limits(|limits| limits.event_buffer = 1).counter(0).await?;
    let gate = Arc::new(Gate::default());
    let callback = gate.clone();
    let mut guard = fixture
        .client
        .on(&source, move |event: Event<Changed>| {
            let callback = callback.clone();
            async move {
                if event.data.value == 1 {
                    callback.pause().await;
                }
                Ok::<_, Rejection>(())
            }
        })
        .await?;
    source.call(Set::now(1)).await?;
    gate.entered.notified().await;
    source.call(Set::now(2)).await?;
    source.call(Set::now(3)).await?;
    gate.release.notify_one();
    assert!(matches!(guard.finished().await, Err(StreamError::Lagged)));
    fixture.shutdown().await
}

async fn record_values(
    client: &Client,
    source: &BlockHandle<Counter>,
) -> TestResult<(Subscription, mpsc::UnboundedReceiver<u32>)> {
    let (tx, received) = mpsc::unbounded_channel();
    let guard = client
        .on(source, move |event: Event<Changed>| {
            let _ = tx.send(event.data.value);
            async { Ok::<_, Rejection>(()) }
        })
        .await?;
    Ok((guard, received))
}
