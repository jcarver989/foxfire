mod execution;
mod isolation;
mod lifecycle;
mod subscriptions;

use std::sync::Arc;

use crate::reference::{Controls, Counter, Rejection};
use foxfire_runtime::prelude::*;
use futures::StreamExt;
use thiserror::Error;
use tokio::task::JoinError;

pub(crate) type TestResult<T = ()> = Result<T, TestError>;

#[derive(Default)]
pub(crate) struct FixtureBuilder {
    limits: Limits,
}

pub(crate) struct Fixture {
    runtime: Runtime,
    client: Client,
    controls: Arc<Controls>,
}

impl FixtureBuilder {
    fn limits(mut self, configure: impl FnOnce(&mut Limits)) -> Self {
        configure(&mut self.limits);
        self
    }

    fn build(self) -> TestResult<Fixture> {
        let controls = Arc::new(Controls::default());
        let runtime = Runtime::builder().limits(self.limits).register(controls.definition()).build()?;
        let client = runtime.client();
        Ok(Fixture { runtime, client, controls })
    }

    pub(crate) async fn counter(self, initial: u32) -> TestResult<(Fixture, BlockHandle<Counter>)> {
        let fixture = self.build()?;
        let counter = fixture.client.create::<Counter>(initial).await?;
        Ok((fixture, counter))
    }
}

impl Fixture {
    pub(crate) fn builder() -> FixtureBuilder {
        FixtureBuilder::default()
    }

    pub(crate) async fn shutdown(self) -> TestResult {
        self.runtime.shutdown().await?;
        Ok(())
    }
}

async fn next_event<T: EventType>(events: &mut Events<T>) -> TestResult<Event<T>> {
    Ok(events.next().await.ok_or(TestError::Ended)??)
}

#[derive(Debug, Error)]
pub(crate) enum TestError {
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    #[error(transparent)]
    Call(#[from] CallError<Rejection>),
    #[error(transparent)]
    Stream(#[from] StreamError),
    #[error(transparent)]
    Watch(#[from] WatchError),
    #[error("unexpected end of delivery")]
    Ended,
    #[error(transparent)]
    Join(#[from] JoinError),
}
