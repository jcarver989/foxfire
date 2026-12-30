use std::any::{Any, TypeId};
use std::sync::{Arc, atomic::AtomicUsize};

use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use super::{EventSource, Watch};
use crate::{Block, BlockId, BlockInfo, BlockKey, Catalog, ClientId, RuntimeError, Snapshot};

#[derive(Clone, Copy)]
pub(crate) struct Contract {
    pub(crate) name: &'static str,
    pub(crate) version: u32,
    pub(crate) id: TypeId,
}
impl Contract {
    pub(super) fn of<T: Block>() -> Self {
        Self { name: T::NAME, version: T::VERSION, id: TypeId::of::<T>() }
    }
}
pub(crate) struct Host {
    pub(crate) requests: mpsc::Sender<Request>,
    pub(crate) control: mpsc::UnboundedSender<Control>,
    pub(crate) available: AtomicUsize,
}

pub(crate) enum Control {
    Ready(Ready),
    Release(ClientId),
    Shutdown,
}

pub(crate) type Reply<T> = oneshot::Sender<Result<T, RuntimeError>>;
pub(crate) type SharedValue = Arc<dyn Any + Send + Sync>;
pub(crate) enum Request {
    Create(Contract, Option<BlockKey>, SharedValue, Option<ClientId>, Reply<Ready>),
    Attach(Contract, BlockId, Reply<Ready>),
    Close(ClientId, BlockId, Reply<()>),
    List(Reply<Vec<BlockInfo>>),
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
