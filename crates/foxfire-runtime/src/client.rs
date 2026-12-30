//! Typed calls and pull-based observation of block instances.
use std::any::TypeId;
use std::future::IntoFuture;
use std::pin::Pin;
use std::sync::Arc;
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
use std::sync::atomic::Ordering;
use std::task::{Context, Poll};

#[cfg(not(target_arch = "wasm32"))]
use crate::{Remote, RemoteSubscription, RpcError, RpcRequest};
use futures::{Stream, StreamExt, TryStreamExt, future::BoxFuture, stream};
#[cfg(not(target_arch = "wasm32"))]
use serde::de::DeserializeOwned;
#[cfg(not(target_arch = "wasm32"))]
use serde_json::Value as Json;
use thiserror::Error;
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
use tokio::sync::watch;
use tokio::sync::{
    broadcast::{Receiver, error::RecvError},
    mpsc::{Sender, error::TrySendError},
    oneshot,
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
pub(crate) use message::{Command, Contract, Host, Operation, Ready, Reply, Request, SharedValue};
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
pub(crate) use message::{Control, Value};

pub(crate) struct Session {
    pub(crate) id: ClientId,
    pub(crate) host: Option<Arc<Host>>,
}
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
impl Drop for Session {
    fn drop(&mut self) {
        if let Some(host) = &self.host {
            let _ = host.control.send(Control::Release(self.id));
            host.available.fetch_add(1, Ordering::Relaxed);
        }
    }
}
#[derive(Clone)]
pub(crate) enum ClientSession<T = ()> {
    #[cfg_attr(any(not(feature = "host"), target_arch = "wasm32"), expect(dead_code))]
    Local(Arc<Session>, T),
    #[cfg(not(target_arch = "wasm32"))]
    Remote(Remote),
}
impl<T> ClientSession<T> {
    pub(crate) fn host(&self) -> Option<&Arc<Host>> {
        match self {
            Self::Local(session, _) => session.host.as_ref(),
            #[cfg(not(target_arch = "wasm32"))]
            Self::Remote(_) => None,
        }
    }
    pub(crate) async fn request<U>(&self, build: impl FnOnce(Reply<U>) -> Request) -> Result<U, RuntimeError> {
        self.host().ok_or(RuntimeError::LimitExceeded)?.request(build).await
    }
}
impl Host {
    pub(crate) async fn request<T>(&self, build: impl FnOnce(Reply<T>) -> Request) -> Result<T, RuntimeError> {
        let permit = self.requests.reserve().await.map_err(|_| RuntimeError::Closed)?;
        let (tx, rx) = oneshot::channel();
        permit.send(build(tx));
        rx.await.map_err(|_| RuntimeError::Closed)?
    }
}
/// A local or remote session shared by its handles and client clones.
#[derive(Clone)]
pub struct Client {
    pub(crate) session: ClientSession,
}

impl Client {
    #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
    pub(crate) fn local(session: Session) -> Self {
        Self { session: ClientSession::Local(Arc::new(session), ()) }
    }
    pub fn id(&self) -> ClientId {
        match &self.session {
            ClientSession::Local(session, ()) => session.id,
            #[cfg(not(target_arch = "wasm32"))]
            ClientSession::Remote(remote) => remote.info().session_id,
        }
    }

    pub fn create<T: Block>(&self, config: T::Config) -> Creation<T> {
        Creation { client: self.clone(), key: None, config, lifetime: Lifetime::Runtime }
    }
    pub fn ensure<T: Block>(&self, key: BlockKey, config: T::Config) -> Creation<T> {
        Creation { key: Some(key), ..self.create::<T>(config) }
    }
    pub async fn attach<T: Block>(&self, id: BlockId) -> Result<BlockHandle<T>, RuntimeError> {
        #[cfg(not(target_arch = "wasm32"))]
        if let ClientSession::Remote(remote) = &self.session {
            return remote.handle(&remote.typed(RpcRequest::Inspect { block_id: id }).await?, Some(id));
        }
        let ready = self.session.request(|reply| Request::Attach(Contract::of::<T>(), id, reply)).await?;
        self.handle(ready)
    }
    pub(crate) fn handle<T: Block>(&self, ready: Ready) -> Result<BlockHandle<T>, RuntimeError> {
        let endpoint = ready.endpoint.downcast::<Sender<Command<T>>>().map_err(|_| RuntimeError::WrongType)?;
        let session = match &self.session {
            ClientSession::Local(session, ()) => ClientSession::Local(session.clone(), endpoint),
            #[cfg(not(target_arch = "wasm32"))]
            ClientSession::Remote(_) => return Err(RuntimeError::WrongType),
        };
        Ok(BlockHandle { session, id: ready.id })
    }
    pub async fn list(&self) -> Result<Vec<BlockInfo>, RuntimeError> {
        #[cfg(not(target_arch = "wasm32"))]
        if let ClientSession::Remote(remote) = &self.session {
            return remote.typed(RpcRequest::List {}).await;
        }
        self.session.request(|reply| Request::List(None, reply)).await
    }
    pub async fn describe(&self) -> Result<Catalog, RuntimeError> {
        #[cfg(not(target_arch = "wasm32"))]
        if let ClientSession::Remote(remote) = &self.session {
            return remote.typed(RpcRequest::Describe { kind: None }).await;
        }
        self.session.request(Request::Describe).await
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn decode<T: DeserializeOwned>(value: Json) -> Result<T, RuntimeError> {
    serde_json::from_value(value).map_err(|_| RuntimeError::WrongType)
}
#[cfg(not(target_arch = "wasm32"))]
impl Remote {
    fn handle<T: Block>(&self, info: &BlockInfo, id: Option<BlockId>) -> Result<BlockHandle<T>, RuntimeError> {
        if info.kind != T::NAME || id.is_some_and(|id| id != info.id) {
            return Err(RuntimeError::WrongType);
        }
        if info.version != T::VERSION {
            return Err(RuntimeError::UnsupportedVersion { expected: info.version, actual: T::VERSION });
        }
        Ok(BlockHandle { session: ClientSession::Remote(self.clone()), id: info.id })
    }
    /// Access this connection through the typed block API.
    pub fn client(&self) -> Client {
        Client { session: ClientSession::Remote(self.clone()) }
    }
    async fn typed<T: DeserializeOwned>(&self, request: RpcRequest) -> Result<T, RuntimeError> {
        decode(self.execute(request).await.map_err(|e| e.runtime())?)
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
            #[cfg(not(target_arch = "wasm32"))]
            if let ClientSession::Remote(remote) = &self.client.session {
                let config = serde_json::to_value(self.config).map_err(|_| RuntimeError::WrongType)?;
                let request = RpcRequest::create(T::NAME.into(), T::VERSION, config, self.key, self.lifetime);
                return remote.handle(&remote.typed(request).await?, None);
            }
            let Self { client, key, config, lifetime } = self;
            let owner = (lifetime == Lifetime::Session).then_some(client.id());
            let create = |reply| Request::Create(Contract::of::<T>(), key, Arc::new(config), owner, reply);
            client.handle(client.session.request(create).await?)
        })
    }
}

/// A session-scoped reference, not ownership of the instance.
pub struct BlockHandle<T: Block> {
    id: BlockId,
    session: ClientSession<Arc<Sender<Command<T>>>>,
}
impl<T: Block> Clone for BlockHandle<T> {
    fn clone(&self) -> Self {
        Self { session: self.session.clone(), id: self.id }
    }
}
impl<T: Block> BlockHandle<T> {
    pub fn id(&self) -> &BlockId {
        &self.id
    }
    pub(crate) async fn request<U>(&self, build: impl FnOnce(Reply<U>) -> Operation<T>) -> Result<U, RuntimeError> {
        let (session, endpoint) = match &self.session {
            ClientSession::Local(session, endpoint) => (session, endpoint),
            #[cfg(not(target_arch = "wasm32"))]
            ClientSession::Remote(_) => return Err(RuntimeError::WrongType),
        };
        let permit = endpoint.try_reserve().map_err(|error| match error {
            TrySendError::Full(()) => RuntimeError::Busy,
            TrySendError::Closed(()) => RuntimeError::Closed,
        })?;
        let (reply, response) = oneshot::channel();
        let cancellation = CancellationToken::new();
        let guard = cancellation.clone().drop_guard();
        permit.send(Command { operation: build(reply), origin: session.id, cancellation });
        let value = response.await.map_err(|_| RuntimeError::Closed)??;
        guard.disarm();
        Ok(value)
    }
    /// Send a request owned by this contract. Dropping the pending call signals
    /// cancellation without interrupting an active turn.
    pub async fn call<U: Method<Block = T>>(&self, request: U) -> Result<U::Output, CallError<U::Error>> {
        #[cfg(not(target_arch = "wasm32"))]
        if let ClientSession::Remote(remote) = &self.session {
            let args = serde_json::to_value(request).map_err(|_| RuntimeError::WrongType)?;
            let call = RpcRequest::Call { block_id: self.id, method: U::NAME.into(), args };
            return match remote.execute(call).await {
                Ok(value) => Ok(decode(value)?),
                Err(error) if error.code == -32001 => Err(CallError::Domain(decode(error.data)?)),
                Err(error) => Err(error.runtime().into()),
            };
        }
        let value = self.request(|reply| Operation::Call(Box::new(request), reply)).await?;
        let result = value.downcast::<Result<U::Output, U::Error>>().map_err(|_| RuntimeError::WrongType)?;
        result.map_err(CallError::Domain)
    }
    pub async fn state(&self) -> Result<Snapshot<T::State>, RuntimeError> {
        #[cfg(not(target_arch = "wasm32"))]
        if let ClientSession::Remote(remote) = &self.session {
            return remote.typed(RpcRequest::State { block_id: self.id }).await;
        }
        self.request(Operation::State).await
    }
    pub async fn watch(&self) -> Result<Watch<T::State>, RuntimeError> {
        #[cfg(not(target_arch = "wasm32"))]
        if let ClientSession::Remote(remote) = &self.session {
            let mut sub = remote.subscribe(self.id, None).await.map_err(|e| e.runtime())?;
            let current = Arc::new(decode(sub.initial.take())?);
            let updates = sub.updates(CancellationToken::new()).map_ok(Arc::new);
            return Ok(Watch { current, updates: Box::pin(updates) });
        }
        self.request(Operation::Watch).await
    }
    pub async fn events<U: EventType>(&self) -> Result<Events<U>, RuntimeError>
    where
        T: Emits<U>,
    {
        #[cfg(not(target_arch = "wasm32"))]
        if let ClientSession::Remote(remote) = &self.session {
            let sub = remote.subscribe(self.id, Some(U::NAME)).await.map_err(|e| e.runtime())?;
            let stop = CancellationToken::new();
            return Ok(Events { feed: Box::pin(sub.updates(stop.clone())), stop: Some(stop) });
        }
        let source = self.request(|reply| Operation::Subscribe(TypeId::of::<U>(), reply)).await?;
        Ok(Events::new(source))
    }
    pub async fn close(&self) -> Result<(), RuntimeError> {
        match &self.session {
            ClientSession::Local(session, _) => {
                self.session.request(|reply| Request::Close(session.id, self.id, reply)).await
            }
            #[cfg(not(target_arch = "wasm32"))]
            ClientSession::Remote(remote) => remote.typed(RpcRequest::Close { block_id: self.id }).await,
        }
    }
}

/// A coalescing state subscription with an atomic initial snapshot.
pub struct Watch<T> {
    current: Arc<Snapshot<T>>,
    updates: Feed<Arc<Snapshot<T>>>,
}
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum WatchError {
    #[error("state source closed")]
    Closed,
    #[error(transparent)]
    Stream(#[from] StreamError),
}
impl<T> Watch<T> {
    #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
    pub(crate) fn new(mut receiver: watch::Receiver<Arc<Snapshot<T>>>) -> Self
    where
        T: Send + Sync + 'static,
    {
        let current = receiver.borrow_and_update().clone();
        let updates = stream::unfold(receiver, |mut rx| async move {
            rx.changed().await.ok()?;
            let snapshot = rx.borrow_and_update().clone();
            Some((Ok(snapshot), rx))
        });
        Self { current, updates: Box::pin(updates) }
    }
    pub fn current(&self) -> &Snapshot<T> {
        &self.current
    }
    pub async fn changed(&mut self) -> Result<&Snapshot<T>, WatchError> {
        self.current = self.updates.try_next().await?.ok_or(WatchError::Closed)?;
        Ok(self.current())
    }
}

/// A terminal delivery failure. Resubscribe to observe future updates.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum StreamError {
    #[error("subscriber fell behind")]
    Lagged,
    #[error("subscription access revoked")]
    Revoked,
    #[error("subscription transport lost")]
    TransportLost,
    #[error("subscription failed")]
    Failed,
}
#[cfg(not(target_arch = "wasm32"))]
impl From<RpcError> for StreamError {
    fn from(error: RpcError) -> Self {
        match error.runtime() {
            RuntimeError::Forbidden => Self::Revoked,
            RuntimeError::TransportLost => Self::TransportLost,
            _ if error.data["kind"] == "lagged" => Self::Lagged,
            _ => Self::Failed,
        }
    }
}

pub(crate) struct EventSource {
    #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
    pub(crate) sequence: u64,
    pub(crate) receiver: Receiver<Event<SharedValue>>,
    pub(crate) shutdown: CancellationToken,
}

/// A source-scoped stream. Falling behind yields one `Lagged` error and ends the stream.
pub struct Events<T> {
    feed: Feed<Event<T>>,
    stop: Option<CancellationToken>,
}
type Feed<T> = Pin<Box<dyn Stream<Item = Result<T, StreamError>> + Send + Sync>>;

#[cfg(not(target_arch = "wasm32"))]
impl RemoteSubscription {
    fn updates<T: DeserializeOwned>(self, stop: CancellationToken) -> impl Stream<Item = Result<T, StreamError>> {
        stream::try_unfold((self, stop), |(mut sub, stop)| async move {
            let value = tokio::select! {
                biased;
                () = stop.cancelled() => { sub.unsubscribe().await?; return Ok(None); }
                value = sub.next() => value?,
            };
            let item = value.map(decode).transpose().map_err(|_| StreamError::Failed)?;
            Ok(item.map(|item| (item, (sub, stop))))
        })
    }
}

impl<T: EventType> Events<T> {
    pub(crate) fn new(source: EventSource) -> Self {
        let events = stream::try_unfold(source, |mut subscription| async move {
            let Event { source, sequence, revision, origin, data } = match subscription.receiver.recv().await {
                Ok(event) => event,
                Err(RecvError::Lagged(_)) => return Err(StreamError::Lagged),
                Err(RecvError::Closed) if subscription.shutdown.is_cancelled() => return Ok(None),
                Err(RecvError::Closed) => return Err(StreamError::Failed),
            };
            let data = Arc::unwrap_or_clone(data.downcast::<T>().map_err(|_| StreamError::Failed)?);
            Ok(Some((Event { source, sequence, revision, origin, data }, subscription)))
        });
        Self { feed: Box::pin(events), stop: None }
    }
    /// Release capacity, waiting for acknowledgement on a remote connection.
    pub async fn unsubscribe(mut self) -> Result<(), StreamError> {
        if let Some(stop) = self.stop.take() {
            stop.cancel();
            self.try_next().await?;
        }
        Ok(())
    }
}

impl<T: EventType> Stream for Events<T> {
    type Item = Result<Event<T>, StreamError>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.feed.poll_next_unpin(cx)
    }
}
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
mod subscription;
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
pub use subscription::Subscription;
