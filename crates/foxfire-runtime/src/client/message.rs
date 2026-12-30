use std::any::{Any, TypeId};
use std::sync::{Arc, atomic::AtomicUsize};

use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use super::{EventSource, Watch};
use crate::{Block, BlockId, BlockInfo, BlockKey, Catalog, ClientId, RuntimeError, Snapshot};
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
use crate::{
    Client, Grants, Limits, RuntimeId,
    host::{Lease, Registration, Resolved},
};
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
use std::{collections::BTreeMap, time::Duration};
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
use tokio::{sync::watch, time::Instant};

#[derive(Clone)]
pub(crate) struct Contract {
    pub(crate) name: &'static str,
    pub(crate) version: u32,
    pub(crate) id: TypeId,
    #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
    pub(crate) remote: Option<(ClientId, watch::Receiver<Grants>)>,
}
impl Contract {
    pub(crate) fn of<T: Block>() -> Self {
        Self {
            name: T::NAME,
            version: T::VERSION,
            id: TypeId::of::<T>(),
            #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
            remote: None,
        }
    }
}
pub(crate) struct Host {
    #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
    pub(crate) id: RuntimeId,
    #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
    pub(crate) limits: Limits,
    #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
    pub(crate) definitions: BTreeMap<String, Arc<Registration>>,
    pub(crate) requests: mpsc::Sender<Request>,
    pub(crate) control: mpsc::UnboundedSender<Control>,
    pub(crate) available: AtomicUsize,
}

pub(crate) enum Control {
    Ready(Ready),
    Release(ClientId),
    #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
    Retain((String, String), Client, Option<Instant>),
    Shutdown,
}

pub(crate) type Reply<T> = oneshot::Sender<Result<T, RuntimeError>>;
pub(crate) type SharedValue = Arc<dyn Any + Send + Sync>;
pub(crate) enum Request {
    #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
    Claim(String, Option<String>, Option<Duration>, Reply<Lease>),
    #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
    Resolve(ClientId, BlockId, Reply<Resolved>),
    Create(Contract, Option<BlockKey>, SharedValue, Option<ClientId>, Reply<Ready>),
    Attach(Contract, BlockId, Reply<Ready>),
    Close(ClientId, BlockId, Reply<()>),
    List(Option<ClientId>, Reply<Vec<BlockInfo>>),
    Describe(Reply<Catalog>),
}

pub(crate) type Value = Box<dyn Any + Send>;
#[derive(Clone)]
pub(crate) struct Ready {
    pub(crate) id: BlockId,
    pub(crate) endpoint: SharedValue,
}

pub(crate) struct Command<T: Block> {
    pub(crate) operation: Operation<T>,
    pub(crate) origin: ClientId,
    pub(crate) cancellation: CancellationToken,
}

pub(crate) enum Operation<T: Block> {
    Call(Value, Reply<Value>),
    State(Reply<Snapshot<T::State>>),
    Watch(Reply<Watch<T::State>>),
    Subscribe(TypeId, Reply<EventSource>),
}
