use std::sync::atomic::Ordering;

use foxfire_runtime::prelude::*;
use futures::poll;

use super::{Fixture, TestResult};
use crate::reference::{Counter, Read};

#[tokio::test]
async fn live_catalog_matches_the_portable_definition_and_attachment_checks_identity() -> TestResult {
    let (fixture, counter) = Fixture::builder().counter(1).await?;
    for client in fixture.clients().await? {
        assert_eq!(client.describe().await?.blocks, [Counter::descriptor()]);
        assert!(matches!(client.attach::<OtherContract<1>>(*counter.id()).await, Err(RuntimeError::WrongType)));
        assert!(matches!(
            client.attach::<OtherContract<2>>(*counter.id()).await,
            Err(RuntimeError::UnsupportedVersion { expected: 1, actual: 2 })
        ));
    }
    fixture.shutdown().await
}

#[tokio::test]
async fn session_capacity_is_shared_by_clones_and_released_on_final_drop() -> TestResult {
    let Fixture { runtime, client, .. } = Fixture::builder().limits(|limits| limits.sessions = 1).build()?;
    let retained = client.clone();
    drop(client);
    assert!(matches!(runtime.client().list().await, Err(RuntimeError::LimitExceeded)));
    assert_eq!(retained.list().await?, []);
    drop(retained);
    assert_eq!(runtime.client().list().await?, []);
    runtime.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn equivalent_ensures_share_a_starting_factory_without_blocking_the_registry() -> TestResult {
    let Fixture { runtime, client: owner, controls } = Fixture::builder().build()?;
    let observer = runtime.client();
    controls.hold_factory.store(true, Ordering::Relaxed);
    let key = BlockKey::parse("counters/shared")?;
    let first = owner.ensure::<Counter>(key.clone(), 1);
    let concurrent = async {
        controls.opening.entered.notified().await;
        let mut same = Box::pin(observer.ensure::<Counter>(key.clone(), 1).into_future());
        assert!(poll!(&mut same).is_pending());
        assert_eq!(observer.list().await?, []);
        assert!(matches!(observer.ensure::<Counter>(key.clone(), 2).await, Err(RuntimeError::KeyConflict)));
        assert!(matches!(
            observer.ensure::<Counter>(key.clone(), 1).lifetime(Lifetime::Session).await,
            Err(RuntimeError::KeyConflict)
        ));
        controls.opening.release.notify_one();
        same.await
    };
    let (created, joined) = tokio::join!(first.into_future(), concurrent);
    let created = created?;
    assert_eq!(created.id(), joined?.id());
    assert_eq!(controls.factories.load(Ordering::Relaxed), 1);
    let expected = BlockInfo {
        id: *created.id(),
        kind: Counter::NAME.into(),
        version: Counter::VERSION,
        key: Some(key),
        lifetime: Lifetime::Runtime,
    };
    assert_eq!(observer.list().await?, [expected]);
    runtime.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn failure_and_close_release_capacity_and_keys_but_never_reuse_ids() -> TestResult {
    let fixture = Fixture::builder().limits(|limits| limits.instances = 1).build()?;
    let client = &fixture.client;
    let controls = &fixture.controls;
    controls.fail_next.store(true, Ordering::Relaxed);
    let key = BlockKey::parse("counter")?;
    drop(client.ensure::<Counter>(key.clone(), 1));
    assert_eq!(controls.factories.load(Ordering::Relaxed), 0);
    assert!(matches!(client.ensure::<Counter>(key.clone(), 1).await, Err(RuntimeError::Factory(_))));
    assert_eq!(client.list().await?, []);
    controls.panic_next.store(true, Ordering::Relaxed);
    assert!(matches!(client.ensure::<Counter>(key.clone(), 2).await, Err(RuntimeError::Factory(_))));
    let original = client.ensure::<Counter>(key.clone(), 1).await?;
    assert!(matches!(client.create::<Counter>(2).await, Err(RuntimeError::LimitExceeded | RuntimeError::Busy)));
    original.close().await?;
    let replacement = client.ensure::<Counter>(key, 2).await?;
    assert_ne!(original.id(), replacement.id());
    assert!(matches!(
        client.attach::<Counter>(*original.id()).await,
        Err(RuntimeError::NotFound | RuntimeError::Closed)
    ));
    assert!(matches!(original.call(Read { gated: false }).await, Err(CallError::Runtime(RuntimeError::Closed))));
    assert_eq!(replacement.call(Read { gated: false }).await?, 2);
    fixture.shutdown().await
}

#[tokio::test]
async fn only_the_final_owner_reference_releases_a_session_lease() -> TestResult {
    let Fixture { runtime, client: owner, .. } = Fixture::builder().build()?;
    let observer = runtime.client();
    let key = BlockKey::parse("private")?;
    let leased = owner.ensure::<Counter>(key.clone(), 1).lifetime(Lifetime::Session).await?;
    let persistent = owner.create::<Counter>(2).await?;
    let persistent_id = *persistent.id();
    drop(persistent);
    let attached = observer.attach::<Counter>(*leased.id()).await?;
    assert!(matches!(
        observer.ensure::<Counter>(key.clone(), 1).lifetime(Lifetime::Session).await,
        Err(RuntimeError::KeyConflict)
    ));
    assert_eq!(attached.close().await, Err(RuntimeError::Forbidden));
    let mut watch = attached.watch().await?;
    drop(owner);
    assert_eq!(attached.call(Read { gated: false }).await?, 1);
    drop(leased);
    assert!(watch.changed().await.is_err());
    assert!(attached.state().await.is_err());
    let shared = observer.attach::<Counter>(persistent_id).await?;
    assert_eq!(shared.call(Read { gated: false }).await?, 2);
    let fresh = observer.ensure::<Counter>(key, 3).lifetime(Lifetime::Session).await?;
    assert_ne!(fresh.id(), attached.id());
    runtime.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn shutdown_rejects_unfinished_creation_and_queued_calls() -> TestResult {
    let (Fixture { runtime, client, controls }, counter) = Fixture::builder().counter(0).await?;
    controls.hold_factory.store(true, Ordering::Relaxed);
    let creating = client.create::<Counter>(1).into_future();
    let reading = counter.call(Read { gated: true });
    let shutdown = async {
        controls.opening.entered.notified().await;
        controls.read.entered.notified().await;
        let mut queued = Box::pin(counter.state());
        assert!(poll!(&mut queued).is_pending());
        runtime.shutdown().await?;
        assert_eq!(queued.await, Err(RuntimeError::Closed));
        Ok::<_, RuntimeError>(())
    };
    let (created, read, closed) = tokio::join!(creating, reading, shutdown);
    closed?;
    assert!(matches!(created, Err(RuntimeError::Closed)));
    assert!(matches!(read, Err(CallError::Runtime(RuntimeError::Closed))));
    Ok(())
}

struct OtherContract<const VERSION: u32>;

impl<const VERSION: u32> Block for OtherContract<VERSION> {
    const NAME: &'static str = if VERSION == 1 { "test.other" } else { Counter::NAME };
    const VERSION: u32 = VERSION;
    type Config = u32;
    type State = u32;

    fn api() -> Api<Self> {
        Api::new("Incompatible counter contract")
    }
}
