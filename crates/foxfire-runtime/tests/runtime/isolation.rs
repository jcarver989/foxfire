use super::{Fixture, TestResult};
use crate::reference::{Changed, Counter, CounterExt, Set, alternative_definition};
use foxfire_runtime::prelude::*;
use futures::StreamExt;

#[tokio::test]
async fn one_contract_can_bind_different_actors_and_isolate_panics() -> TestResult {
    let (normal, normal_counter) = Fixture::builder().counter(1).await?;
    let alternative = Runtime::builder().register(alternative_definition()).build()?;
    let client = alternative.client();
    assert_eq!(normal.client.describe().await?, client.describe().await?);
    let source = client.create::<Counter>(1).await?;
    let sibling = client.create::<Counter>(3).await?;
    let mut events = source.events::<Changed>().await?;
    assert_eq!(normal_counter.read(false).await?, source.read(false).await?);
    assert!(matches!(client.attach::<Counter>(*normal_counter.id()).await, Err(RuntimeError::NotFound)));
    assert!(matches!(source.call(Set::now(2)).await, Err(CallError::Runtime(RuntimeError::Closed))));
    assert!(matches!(events.next().await, Some(Err(StreamError::Failed))));
    assert!(events.next().await.is_none());
    assert_eq!(sibling.read(false).await?, 3);
    alternative.shutdown().await?;
    normal.shutdown().await
}
