//! Embedded host and typed bindings for native actors.
mod actor;
mod registry;
mod wire;
pub(crate) use registry::{Lease, Registration};
pub(crate) use wire::{Adapters, Resolved};

use std::any::TypeId;
use std::collections::HashMap;
use std::sync::Arc;

use futures::future::BoxFuture;

use crate::client::Contract;
use crate::{Block, Method, RuntimeError};
pub use actor::{Completion, Context, SpawnError};
use actor::{Dispatch, Handler};

pub use registry::{Runtime, RuntimeBuilder};

/// Resource budgets per host, per instance and per event stream.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub instances: usize,
    pub sessions: usize,
    pub mailbox: usize,
    /// Concurrent watches and event receivers per instance, including lagged receivers until polled or dropped.
    pub subscriptions: usize,
    /// Shared capacity per instance and event type. Tokio rounds up to the next power of two.
    pub event_buffer: usize,
    pub tasks: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self { instances: 256, sessions: 64, mailbox: 64, subscriptions: 128, event_buffer: 64, tasks: 32 }
    }
}

/// Native resources owned exclusively by one actor task.
pub trait Instance: Sized + Send + 'static {
    type Contract: Block;
    fn initial_state(&self) -> <Self::Contract as Block>::State;

    /// Await an unsolicited input from an instance-owned resource. This wait must
    /// be cancellation safe: a mailbox turn or task completion can win the race.
    /// Return `None` when the resource ends to retire this instance.
    fn next_turn(&mut self) -> impl Future<Output = Option<Completion<Self>>> + Send {
        std::future::pending()
    }

    /// Release owned resources after admission stops and child tasks have joined.
    fn shutdown(self) -> impl Future<Output = ()> + Send {
        std::future::ready(())
    }
}

type Config<T> = <<T as Instance>::Contract as Block>::Config;
type Open<T> = dyn Fn(Arc<Config<T>>) -> BoxFuture<'static, Result<T, RuntimeError>> + Send + Sync;

/// Constructs an instance outside the registry task from a typed configuration.
pub struct Factory<T: Instance>(Box<Open<T>>);

impl<T: Instance> Factory<T> {
    pub fn new<U, V>(open: U) -> Self
    where
        Config<T>: Clone,
        U: Fn(Config<T>) -> V + Send + Sync + 'static,
        V: Future<Output = Result<T, RuntimeError>> + Send + 'static,
    {
        Self::from_shared(move |config| open((*config).clone()))
    }
    /// Borrows the registry's retained configuration without requiring a clone.
    pub fn from_shared<U, V>(open: U) -> Self
    where
        U: Fn(Arc<Config<T>>) -> V + Send + Sync + 'static,
        V: Future<Output = Result<T, RuntimeError>> + Send + 'static,
    {
        Self(Box::new(move |config| Box::pin(open(config))))
    }
}

/// A factory and the complete set of method bindings for its contract.
pub struct Definition<T: Instance> {
    factory: Factory<T>,
    methods: HashMap<TypeId, Dispatch<T>>,
    duplicate: bool,
}

impl<T: Instance> Definition<T> {
    pub fn new(factory: Factory<T>) -> Self {
        Self { factory, methods: HashMap::new(), duplicate: false }
    }

    pub fn method<U: Method<Block = T::Contract>>(mut self, handler: Handler<T, U>) -> Self {
        self.duplicate |= self.methods.insert(TypeId::of::<U>(), actor::dispatch(handler)).is_some();
        self
    }

    fn erase(self) -> Result<Registration, RuntimeError> {
        if self.duplicate {
            return Err(RuntimeError::InvalidDefinition(T::Contract::NAME.into()));
        }
        let (descriptor, wire, events) = T::Contract::api().bind(&self.methods)?;
        let methods = Arc::new(self.methods);
        Ok(Registration {
            wire,
            descriptor,
            contract: Contract::of::<T::Contract>(),
            decode: |value| Ok(Arc::new(serde_json::from_value::<Config<T>>(value)?)),
            start: Box::new(move |config, launch| {
                let config = config.downcast::<Config<T>>().expect("registry checked contract");
                let methods = methods.clone();
                let events = events.clone();
                let open = (self.factory.0)(config);
                Box::pin(async move {
                    let actor = launch.stop.run_until_cancelled(open).await.ok_or(RuntimeError::Closed)??;
                    actor::run(actor, launch, methods, events).await;
                    Ok(())
                })
            }),
            equal: |a, b| a.downcast_ref::<Config<T>>().zip(b.downcast_ref::<Config<T>>()).is_some_and(|(a, b)| a == b),
        })
    }
}
