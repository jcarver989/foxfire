//! Typed calls and pull-based observation of block instances.
use std::any::TypeId;
use std::future::IntoFuture;
use std::pin::Pin;
use std::sync::{Arc, atomic::Ordering};
use std::task::{Context, Poll};

use futures::{Stream, future::BoxFuture, stream::try_unfold};
use thiserror::Error;
use tokio::sync::{
    broadcast::{Receiver, error::RecvError},
    mpsc::{Sender, error::TrySendError},
    oneshot, watch,
};
use tokio_util::sync::CancellationToken;

use crate::{
    Block, BlockId, BlockInfo, BlockKey, CallError, Catalog, ClientId, Emits, Event, EventType, Lifetime, Method,
    RuntimeError, Snapshot,
};

#[cfg_attr(
    any(not(feature = "host"), target_arch = "wasm32"),
    expect(dead_code, reason = "messages are consumed by the native host")
)]
mod message;
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
pub(crate) use message::Value;
pub(crate) use message::{Command, Contract, Control, Host, Operation, Ready, Reply, Request, SharedValue};

pub(crate) struct Session {
    pub(crate) id: ClientId,
    pub(crate) host: Option<Arc<Host>>,
}
impl Drop for Session {
    fn drop(&mut self) {
        if let Some(host) = &self.host {
            let _ = host.control.send(Control::Release(self.id));
            host.available.fetch_add(1, Ordering::Relaxed);
        }
    }
}
impl Session {
    async fn request<T>(&self, build: impl FnOnce(Reply<T>) -> Request) -> Result<T, RuntimeError> {
        let host = self.host.as_ref().ok_or(RuntimeError::LimitExceeded)?;
        let permit = host.requests.reserve().await.map_err(|_| RuntimeError::Closed)?;
        let (tx, rx) = oneshot::channel();
        permit.send(build(tx));
        rx.await.map_err(|_| RuntimeError::Closed)?
    }
}
/// A local session shared by its handles and client clones.
#[derive(Clone)]
pub struct Client {
    pub(crate) session: Arc<Session>,
}

impl Client {
    pub fn id(&self) -> ClientId {
        self.session.id
    }

    pub fn create<T: Block>(&self, config: T::Config) -> Creation<T> {
        Creation { client: self.clone(), key: None, config, lifetime: Lifetime::Runtime }
    }
    pub fn ensure<T: Block>(&self, key: BlockKey, config: T::Config) -> Creation<T> {
        Creation { key: Some(key), ..self.create::<T>(config) }
    }
    pub async fn attach<T: Block>(&self, id: BlockId) -> Result<BlockHandle<T>, RuntimeError> {
        let ready = self.session.request(|reply| Request::Attach(Contract::of::<T>(), id, reply)).await?;
        self.handle(ready)
    }
    fn handle<T: Block>(&self, ready: Ready) -> Result<BlockHandle<T>, RuntimeError> {
        let endpoint = ready.endpoint.downcast::<Sender<Command<T>>>().map_err(|_| RuntimeError::WrongType)?;
        Ok(BlockHandle { client: self.clone(), id: ready.id, endpoint })
    }
    pub async fn list(&self) -> Result<Vec<BlockInfo>, RuntimeError> {
        self.session.request(Request::List).await
    }
    pub async fn describe(&self) -> Result<Catalog, RuntimeError> {
        self.session.request(Request::Describe).await
    }
}

/// Deferred admission of a new or keyed instance.
#[must_use = "creation only starts when awaited"]
pub struct Creation<T: Block> {
    client: Client,
    key: Option<BlockKey>,
    config: T::Config,
    lifetime: Lifetime,
}
impl<T: Block> Creation<T> {
    pub fn lifetime(mut self, lifetime: Lifetime) -> Self {
        self.lifetime = lifetime;
        self
    }
}
impl<T: Block> IntoFuture for Creation<T> {
    type Output = Result<BlockHandle<T>, RuntimeError>;
    type IntoFuture = BoxFuture<'static, Self::Output>;
    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move {
            let owner = (self.lifetime == Lifetime::Session).then_some(self.client.id());
            let ready = self
                .client
                .session
                .request(|reply| Request::Create(Contract::of::<T>(), self.key, Arc::new(self.config), owner, reply))
                .await?;
            self.client.handle(ready)
        })
    }
}

/// A session-scoped reference, not ownership of the instance.
pub struct BlockHandle<T: Block> {
    client: Client,
    id: BlockId,
    endpoint: Arc<Sender<Command<T>>>,
}
impl<T: Block> Clone for BlockHandle<T> {
    fn clone(&self) -> Self {
        Self { client: self.client.clone(), id: self.id, endpoint: self.endpoint.clone() }
    }
}
impl<T: Block> BlockHandle<T> {
    pub fn id(&self) -> &BlockId {
        &self.id
    }
    async fn request<U>(&self, build: impl FnOnce(Reply<U>) -> Operation<T>) -> Result<U, RuntimeError> {
        let permit = self.endpoint.try_reserve().map_err(|error| match error {
            TrySendError::Full(()) => RuntimeError::Busy,
            TrySendError::Closed(()) => RuntimeError::Closed,
        })?;
        let (reply, response) = oneshot::channel();
        let cancellation = CancellationToken::new();
        let guard = cancellation.clone().drop_guard();
        permit.send(Command { operation: build(reply), origin: self.client.id(), cancellation });
        let value = response.await.map_err(|_| RuntimeError::Closed)??;
        guard.disarm();
        Ok(value)
    }
    /// Send a request owned by this contract. Dropping the pending call signals
    /// cancellation without interrupting an active turn.
    pub async fn call<U: Method<Block = T>>(&self, request: U) -> Result<U::Output, CallError<U::Error>> {
        let value = self.request(|reply| Operation::Call(Box::new(request), reply)).await?;
        let result = value.downcast::<Result<U::Output, U::Error>>().map_err(|_| RuntimeError::WrongType)?;
        result.map_err(CallError::Domain)
    }
    pub async fn state(&self) -> Result<Snapshot<T::State>, RuntimeError> {
        self.request(Operation::State).await
    }
    pub async fn watch(&self) -> Result<Watch<T::State>, RuntimeError> {
        self.request(Operation::Watch).await
    }
    pub async fn events<U: EventType>(&self) -> Result<Events<U>, RuntimeError>
    where
        T: Emits<U>,
    {
        let source = self.request(|reply| Operation::Subscribe(TypeId::of::<U>(), reply)).await?;
        Ok(Events::new(source))
    }
    pub async fn close(&self) -> Result<(), RuntimeError> {
        self.client.session.request(|reply| Request::Close(self.client.id(), self.id, reply)).await
    }
}

/// A coalescing state subscription with an atomic initial snapshot.
pub struct Watch<T> {
    current: Arc<Snapshot<T>>,
    receiver: watch::Receiver<Arc<Snapshot<T>>>,
}
#[derive(Debug, Error)]
pub enum WatchError {
    #[error("state source closed")]
    Closed,
}
impl<T> Watch<T> {
    #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
    pub(crate) fn new(mut receiver: watch::Receiver<Arc<Snapshot<T>>>) -> Self {
        let current = receiver.borrow_and_update().clone();
        Self { current, receiver }
    }
    pub fn current(&self) -> &Snapshot<T> {
        &self.current
    }
    pub async fn changed(&mut self) -> Result<&Snapshot<T>, WatchError> {
        self.receiver.changed().await.map_err(|_| WatchError::Closed)?;
        self.current = self.receiver.borrow_and_update().clone();
        Ok(self.current())
    }
}

/// A terminal event delivery failure. Resubscribe to observe future events.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum StreamError {
    #[error("event subscriber fell behind")]
    Lagged,
    #[error("event source failed")]
    Failed,
}

pub(crate) struct EventSource {
    pub(crate) receiver: Receiver<Event<SharedValue>>,
    pub(crate) shutdown: CancellationToken,
}

/// A source-scoped stream. Falling behind yields one `Lagged` error and ends the stream.
pub struct Events<T>(Pin<Box<dyn Stream<Item = Result<Event<T>, StreamError>> + Send + Sync>>);

impl<T: EventType> Events<T> {
    fn new(source: EventSource) -> Self {
        let events = try_unfold(source, |mut subscription| async move {
            let Event { source, sequence, revision, origin, data } = match subscription.receiver.recv().await {
                Ok(event) => event,
                Err(RecvError::Lagged(_)) => return Err(StreamError::Lagged),
                Err(RecvError::Closed) if subscription.shutdown.is_cancelled() => return Ok(None),
                Err(RecvError::Closed) => return Err(StreamError::Failed),
            };
            let data = Arc::unwrap_or_clone(data.downcast::<T>().map_err(|_| StreamError::Failed)?);
            Ok(Some((Event { source, sequence, revision, origin, data }, subscription)))
        });
        Self(Box::pin(events))
    }
}

impl<T: EventType> Stream for Events<T> {
    type Item = Result<Event<T>, StreamError>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.0.as_mut().poll_next(cx)
    }
}

#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
mod subscription;
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
pub use subscription::Subscription;
