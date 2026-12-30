mod execution;
mod isolation;
mod lifecycle;
mod subscriptions;

use std::sync::Arc;
use std::time::Duration;

use crate::reference::{Controls, Counter, Rejection};
use foxfire_runtime::prelude::*;
use futures::StreamExt;
use thiserror::Error;
use tokio::sync::watch;
use tokio::task::{JoinError, JoinHandle};

pub(crate) type TestResult<T = ()> = Result<T, TestError>;

#[derive(Default)]
pub(crate) struct FixtureBuilder {
    limits: Limits,
}

pub(crate) struct Fixture {
    pub(crate) runtime: Runtime,
    pub(crate) client: Client,
    pub(crate) controls: Arc<Controls>,
}

impl FixtureBuilder {
    pub(crate) fn limits(mut self, configure: impl FnOnce(&mut Limits)) -> Self {
        configure(&mut self.limits);
        self
    }

    pub(crate) fn build(self) -> TestResult<Fixture> {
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

    async fn clients(&self) -> TestResult<[Client; 2]> {
        let server = RpcServer::new(&self.runtime, Duration::ZERO);
        let (peer, _) = link(&server, "parity", watch::channel(Grants::all()).1);
        Ok([self.client.clone(), Remote::connect_once(peer).await?.client()])
    }

    pub(crate) async fn shutdown(self) -> TestResult {
        self.runtime.shutdown().await?;
        Ok(())
    }
}

pub(crate) fn link(
    server: &RpcServer,
    principal: &str,
    grants: watch::Receiver<Grants>,
) -> (FrameTransport, JoinHandle<()>) {
    let (peer, transport) = FrameTransport::pair();
    let server = server.clone();
    let principal = principal.to_owned();
    let task = tokio::spawn(async move { server.serve(transport, principal, grants).await });
    (peer, task)
}

async fn next_event<T: EventType>(events: &mut Events<T>) -> TestResult<Event<T>> {
    Ok(events.next().await.ok_or(TestError::Ended)??)
}

#[derive(Debug, Error)]
pub(crate) enum TestError {
    #[error(transparent)]
    Rpc(#[from] RpcError),
    #[error(transparent)]
    Transport(#[from] TransportError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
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
