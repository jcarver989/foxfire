use std::sync::Arc;

use futures::{
    StreamExt,
    stream::{BoxStream, unfold},
};
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::client::Request;
use crate::{BlockInfo, BlockKey, Client, EndReason, Lifetime, RpcError, RpcRequest, RuntimeError, SubscriptionKind};

/// Operations checked against the current connection policy, not the creator's rights.
#[derive(Clone, Copy)]
pub enum Access<'a> {
    Discover(&'a str),
    Create { kind: &'a str, key: Option<&'a BlockKey>, lifetime: Lifetime },
    Inspect(&'a BlockInfo),
    State(&'a BlockInfo),
    Call(&'a BlockInfo, &'a str),
    Subscribe(&'a BlockInfo, Option<&'a str>),
    Close(&'a BlockInfo),
}

/// An explicit authorization policy for one authenticated principal.
#[derive(Clone)]
pub struct Grants(Arc<dyn Fn(Access<'_>) -> bool + Send + Sync>);

impl Grants {
    pub fn new(policy: impl Fn(Access<'_>) -> bool + Send + Sync + 'static) -> Self {
        Self(Arc::new(policy))
    }
    /// Full workspace access, excluding other sessions' private leases.
    pub fn all() -> Self {
        Self::new(|_| true)
    }

    pub(crate) fn permits(&self, access: Access<'_>) -> bool {
        match access {
            Access::State(b) | Access::Call(b, _) | Access::Subscribe(b, _) | Access::Close(b)
                if !(self.0)(Access::Inspect(b)) =>
            {
                false
            }
            _ => (self.0)(access),
        }
    }
    pub(crate) fn require(&self, access: Access<'_>) -> Result<(), RpcError> {
        if self.permits(access) { Ok(()) } else { Err(RuntimeError::Forbidden.into()) }
    }
}

pub(crate) struct WireSubscription {
    pub(crate) initial: Value,
    pub(crate) stream: BoxStream<'static, Result<Value, EndReason>>,
}

pub(super) enum Response {
    Value(Value),
    Subscribe(WireSubscription),
}

pub(super) struct Dispatch {
    pub(super) client: Client,
    pub(super) policy: watch::Receiver<Grants>,
}

// Revocation must interrupt queued work and suppress results that raced the policy change.
async fn guarded<T>(
    mut grants: watch::Receiver<Grants>,
    access: Access<'_>,
    work: impl Future<Output = Result<T, RpcError>>,
) -> Result<T, RpcError> {
    grants.borrow().require(access)?;
    let result = tokio::select! {
        biased;
        Ok(_) = grants.wait_for(|policy| !policy.permits(access)) => return Err(RuntimeError::Forbidden.into()),
        result = work => result,
    };
    grants.borrow().require(access)?;
    result
}

impl Dispatch {
    pub(super) async fn run(self, req: RpcRequest) -> Result<Response, RpcError> {
        use RpcRequest::{Call, Close, Create, Describe, Ensure, Inspect, List, State, Subscribe};
        let Self { client, policy } = &self;
        let value = match req {
            Describe { kind } => {
                let mut catalog = client.describe().await?;
                let grants = policy.borrow();
                catalog.blocks.retain(|b| {
                    kind.as_ref().is_none_or(|k| k == &b.name) && grants.permits(Access::Discover(&b.name))
                });
                json!(catalog)
            }
            List {} => {
                let mut list = client.session.request(|reply| Request::List(Some(client.id()), reply)).await?;
                let grants = policy.borrow();
                list.retain(|b| grants.permits(Access::Inspect(b)));
                json!(list)
            }
            Create { kind, version, config, lifetime } => {
                return self.create(&kind, version, None, config, lifetime).await;
            }
            Ensure { kind, version, key, config, lifetime } => {
                return self.create(&kind, version, Some(key), config, lifetime).await;
            }
            Inspect { block_id } => {
                let info = client.resolve(block_id).await?.info;
                policy.borrow().require(Access::Inspect(&info))?;
                json!(info)
            }
            State { block_id } => {
                let target = client.resolve(block_id).await?;
                guarded(policy.clone(), Access::State(&target.info), target.state(client)).await?
            }
            Close { block_id } => {
                let info = client.resolve(block_id).await?.info;
                guarded(policy.clone(), Access::Close(&info), async {
                    Ok(client.session.request(|reply| Request::Close(client.id(), block_id, reply)).await?)
                })
                .await?;
                Value::Null
            }
            Call { block_id, method, args } => {
                let target = client.resolve(block_id).await?;
                guarded(policy.clone(), Access::Call(&target.info, &method), target.call(client, &method, args)).await?
            }
            Subscribe { block_id, kind, event } => {
                if (kind == SubscriptionKind::Event) != event.is_some() {
                    return Err(RpcError::invalid());
                }
                let target = client.resolve(block_id).await?;
                let access = Access::Subscribe(&target.info, event.as_deref());
                let source = guarded(policy.clone(), access, target.subscribe(client, event.as_deref())).await?;
                return Ok(Response::Subscribe(source.authorized(self.policy, target.info, event)));
            }
            _ => return Err(RpcError::new(-32601, "Method not found")),
        };
        Ok(Response::Value(value))
    }

    async fn create(
        self,
        kind: &str,
        version: u32,
        key: Option<BlockKey>,
        config: Value,
        lifetime: Lifetime,
    ) -> Result<Response, RpcError> {
        let access = Access::Create { kind, key: key.as_ref(), lifetime };
        let work = self.client.wire_create(kind, version, key.clone(), config, lifetime, self.policy.clone());
        let info = guarded(self.policy.clone(), access, work).await?;
        self.policy.borrow().require(Access::Inspect(&info))?;
        Ok(Response::Value(json!(info)))
    }
}

impl WireSubscription {
    fn authorized(self, policy: watch::Receiver<Grants>, info: BlockInfo, event: Option<String>) -> Self {
        let Self { initial, stream } = self;
        let initial = if event.is_some() { json!({"sequence":initial}) } else { json!({"snapshot":initial}) };

        let stream = unfold((stream, policy, info, event), |(mut stream, policy, info, event)| async move {
            let access = Access::Subscribe(&info, event.as_deref());
            let next = guarded(policy.clone(), access, async { Ok(stream.next().await) }).await;
            let item = match next {
                Ok(Some(Ok(mut item))) => Ok(if let Some(name) = &event {
                    item["event"] = json!(name);
                    item
                } else {
                    json!({"snapshot":item})
                }),
                Ok(Some(Err(reason))) => Err(reason),
                Ok(None) => Err(EndReason::Closed),
                Err(_) => Err(EndReason::AccessRevoked),
            };
            Some((item, (stream, policy, info, event)))
        })
        .boxed();
        Self { initial, stream }
    }
}
