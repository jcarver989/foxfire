use std::sync::atomic::Ordering;
use tokio::task::yield_now;

use foxfire_runtime::prelude::*;
use futures::{StreamExt, poll};

use super::{Fixture, TestResult, next_event};
use crate::reference::{Changed, Counter, Read, Rejection, Set};

#[tokio::test]
async fn awaiting_a_read_serializes_only_its_own_instance() -> TestResult {
    let (fixture, first) = Fixture::builder().counter(1).await?;
    let controls = &fixture.controls;
    let second = fixture.client.create::<Counter>(2).await?;
    let read = first.call(Read { gated: true });
    let exercise = async {
        controls.read.entered.notified().await;
        let mut write = Box::pin(first.call(Set::now(3)));
        assert!(poll!(&mut write).is_pending());
        second.call(Set::now(4)).await?;
        assert_eq!(second.call(Read { gated: false }).await?, 4);
        assert!(poll!(&mut write).is_pending());
        controls.read.release.notify_one();
        write.await
    };
    let (before, write) = tokio::join!(read, exercise);
    assert_eq!(before?, 1);
    write?;
    assert_eq!(first.call(Read { gated: false }).await?, 3);
    fixture.shutdown().await
}

#[tokio::test]
async fn cancellation_bypasses_full_mailbox_and_skips_abandoned_writes() -> TestResult {
    let (fixture, counter) = Fixture::builder().limits(|limits| limits.mailbox = 1).counter(7).await?;
    let controls = &fixture.controls;
    let mut active = Box::pin(counter.call(Read { gated: true }));
    tokio::select! {
        () = controls.read.entered.notified() => {}
        _ = &mut active => panic!("gated read completed before release"),
    }
    let mut queued = Box::pin(counter.call(Set::now(99)));
    assert!(poll!(&mut queued).is_pending());
    assert!(matches!(counter.call(Read { gated: false }).await, Err(CallError::Runtime(RuntimeError::Busy))));
    drop(active);
    controls.cancelled.notified().await;
    drop(queued);
    controls.read.release.notify_one();
    loop {
        match counter.call(Set::now(8)).await {
            Err(CallError::Runtime(RuntimeError::Busy)) => yield_now().await,
            result => break result?,
        }
    }
    assert_eq!(counter.state().await?.revision, 1);
    assert_eq!(counter.call(Read { gated: false }).await?, 8);
    fixture.shutdown().await
}

#[tokio::test]
async fn rejected_turn_discards_state_events_and_reserved_work() -> TestResult {
    let (fixture, counter) = Fixture::builder().limits(|limits| limits.tasks = 1).counter(3).await?;
    let controls = &fixture.controls;
    let mut events = counter.events::<Changed>().await?;
    let mut watch = counter.watch().await?;
    let rejected = Set { reject: true, ..Set::later(4) };
    assert!(matches!(counter.call(rejected).await, Err(CallError::Domain(Rejection::Rejected))));
    assert_eq!(counter.call(Read { gated: false }).await?, 3);
    assert_eq!(counter.state().await?.revision, 0);
    assert!(poll!(Box::pin(watch.changed())).is_pending());
    assert!(poll!(events.next()).is_pending());
    counter.call(Set::later(5)).await?;
    controls.task.entered.notified().await;
    assert!(matches!(counter.call(Set::later(6)).await, Err(CallError::Domain(Rejection::Full))));
    let other = fixture.runtime.client();
    other.attach::<Counter>(*counter.id()).await?.call(Set::now(7)).await?;
    assert_eq!(watch.changed().await?.state, 7);
    let immediate = next_event(&mut events).await?;
    assert_eq!((immediate.data.value, immediate.origin), (7, Some(other.id())));
    controls.task.release.notify_one();
    let committed = watch.changed().await?;
    assert_eq!((committed.revision, committed.state), (2, 5));
    let event = next_event(&mut events).await?;
    assert_eq!((event.revision, event.data.value), (2, 5));
    assert_eq!(event.origin, Some(fixture.client.id()));
    fixture.runtime.shutdown().await?;
    assert_eq!(controls.tasks_started.load(Ordering::Relaxed), 1);
    Ok(())
}

#[tokio::test]
async fn close_and_shutdown_join_owned_tasks_before_returning() -> TestResult {
    let (fixture, first) = Fixture::builder().counter(0).await?;
    let controls = &fixture.controls;
    let second = fixture.client.create::<Counter>(0).await?;
    first.call(Set::later(1)).await?;
    controls.task.entered.notified().await;
    first.close().await?;
    assert_eq!(controls.tasks_dropped.load(Ordering::Relaxed), 1);
    second.call(Set::later(2)).await?;
    controls.task.entered.notified().await;
    fixture.runtime.shutdown().await?;
    assert_eq!(controls.tasks_dropped.load(Ordering::Relaxed), 2);
    assert!(second.call(Read { gated: false }).await.is_err());
    Ok(())
}
