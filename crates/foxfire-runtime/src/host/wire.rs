use std::any::TypeId;
use std::collections::HashMap;
use std::sync::Arc;

use futures::{StreamExt, future::BoxFuture, stream::try_unfold};
use serde::Serialize;
use serde_json::Value;
use tokio::sync::watch;

use super::Registration;
use crate::client::{Operation, Ready, Request};
use crate::{
    Block, BlockId, BlockInfo, BlockKey, CallError, Client, Emits, EndReason, EventType, Events, Grants, Lifetime,
    Method, RpcError, RuntimeError, StreamError, WireSubscription,
};

type Response<T> = BoxFuture<'static, Result<T, RpcError>>;
type Call = fn(Client, Ready, Value) -> Response<Value>;
type Subscribe = fn(Client, Ready) -> Response<WireSubscription>;

pub(crate) struct Adapters {
    state: fn(Client, Ready) -> Response<Value>,
    watch: Subscribe,
    methods: HashMap<&'static str, Call>,
    events: HashMap<&'static str, Subscribe>,
}

fn encode(value: impl Serialize) -> Result<Value, RpcError> {
    serde_json::to_value(value).map_err(|_| RpcError::internal())
}

impl Adapters {
    pub(crate) fn new<T: Block>() -> Self {
        Self {
            state: |client, ready| Box::pin(async move { encode(client.handle::<T>(ready)?.state().await?) }),
            watch: |client, ready| {
                Box::pin(async move {
                    let watch = client.handle::<T>(ready)?.watch().await?;
                    let initial = encode(watch.current())?;
                    let stream = try_unfold(watch, |mut watch| async move {
                        let snapshot = watch.changed().await.map_err(|_| EndReason::Closed)?;
                        let value = serde_json::to_value(snapshot).map_err(|_| EndReason::Failed)?;
                        Ok(Some((value, watch)))
                    })
                    .boxed();
                    Ok(WireSubscription { initial, stream })
                })
            },
            methods: HashMap::new(),
            events: HashMap::new(),
        }
    }

    pub(crate) fn method<T: Method>(&mut self) {
        self.methods.insert(T::NAME, |client, ready, args| {
            Box::pin(async move {
                let request = serde_json::from_value::<T>(args).map_err(|_| RpcError::invalid())?;
                match client.handle::<T::Block>(ready)?.call(request).await {
                    Ok(output) => encode(output),
                    Err(CallError::Runtime(error)) => Err(error.into()),
                    Err(CallError::Domain(error)) => Err(RpcError::domain(encode(error)?)),
                }
            })
        });
    }

    pub(crate) fn event<T: Emits<U>, U: EventType>(&mut self) {
        self.events.insert(U::NAME, |client, ready| {
            Box::pin(async move {
                let handle = client.handle::<T>(ready)?;
                let source = handle.request(|reply| Operation::Subscribe(TypeId::of::<U>(), reply)).await?;
                let initial = Value::from(source.sequence);
                let stream = Events::<U>::new(source)
                    .map(|item| match item {
                        Ok(event) => serde_json::to_value(event).map_err(|_| EndReason::Failed),
                        Err(StreamError::Lagged) => Err(EndReason::Lagged),
                        Err(_) => Err(EndReason::Failed),
                    })
                    .boxed();
                Ok(WireSubscription { initial, stream })
            })
        });
    }
}

impl Client {
    pub(crate) async fn resolve(&self, id: BlockId) -> Result<Resolved, RuntimeError> {
        self.session.request(|reply| Request::Resolve(self.id(), id, reply)).await
    }

    pub(crate) async fn wire_create(
        &self,
        kind: &str,
        version: u32,
        key: Option<BlockKey>,
        config: Value,
        lifetime: Lifetime,
        policy: watch::Receiver<Grants>,
    ) -> Result<BlockInfo, RpcError> {
        let host = self.session.host().ok_or(RuntimeError::Unavailable)?;
        let registration = host.definitions.get(kind).ok_or(RuntimeError::NotFound)?;
        let mut contract = registration.contract.clone();
        if version != contract.version {
            return Err(RuntimeError::UnsupportedVersion { expected: contract.version, actual: version }.into());
        }
        let config = (registration.decode)(config).map_err(|_| RpcError::invalid())?;
        let owner = (lifetime == Lifetime::Session).then_some(self.id());
        contract.remote = Some((self.id(), policy));
        let ready = self.session.request(|reply| Request::Create(contract, key.clone(), config, owner, reply)).await?;
        Ok(BlockInfo { id: ready.id, kind: kind.into(), version, key, lifetime })
    }
}

/// Authorization metadata and the exact endpoint come from a single registry turn.
pub(crate) struct Resolved {
    pub(crate) info: BlockInfo,
    pub(super) ready: Ready,
    pub(super) registration: Arc<Registration>,
}

impl Resolved {
    pub(crate) async fn state(&self, client: &Client) -> Result<Value, RpcError> {
        (self.registration.wire.state)(client.clone(), self.ready.clone()).await
    }

    pub(crate) async fn call(&self, client: &Client, method: &str, args: Value) -> Result<Value, RpcError> {
        let call = self.registration.wire.methods.get(method).ok_or(RuntimeError::UnknownMethod)?;
        call(client.clone(), self.ready.clone(), args).await
    }

    pub(crate) async fn subscribe(&self, client: &Client, event: Option<&str>) -> Result<WireSubscription, RpcError> {
        let subscribe = match event {
            Some(name) => *self.registration.wire.events.get(name).ok_or_else(RpcError::invalid)?,
            None => self.registration.wire.watch,
        };
        subscribe(client.clone(), self.ready.clone()).await
    }
}
