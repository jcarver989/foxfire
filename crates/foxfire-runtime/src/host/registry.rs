use std::any::{Any, TypeId};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use futures::future::BoxFuture;
use tokio::runtime::Handle;
use tokio::sync::{Semaphore, mpsc};
use tokio::task::{JoinError, JoinHandle};
use tokio_util::sync::CancellationToken;
use tokio_util::task::JoinMap;

use super::{Definition, Instance, Limits};
use crate::client::{Command, Contract, Control, Host, Ready, Reply, Request, Session, SharedValue};
use crate::{
    Block, BlockDescriptor, BlockId, BlockInfo, BlockKey, Catalog, Client, ClientId, Lifetime, RuntimeError, RuntimeId,
};

type Start = dyn Fn(SharedValue, Launch) -> BoxFuture<'static, Result<(), RuntimeError>> + Send + Sync;

pub(super) struct Registration {
    pub(super) descriptor: BlockDescriptor,
    pub(super) contract: TypeId,
    pub(super) start: Box<Start>,
    pub(super) equal: fn(&dyn Any, &dyn Any) -> bool,
}

/// Collects local definitions and resource limits before starting a host.
#[derive(Default)]
pub struct RuntimeBuilder {
    definitions: Vec<Result<Registration, RuntimeError>>,
    limits: Limits,
}

impl RuntimeBuilder {
    /// Installs a definition. Binding errors are reported by `build`.
    pub fn register<T: Instance>(mut self, definition: Definition<T>) -> Self {
        self.definitions.push(definition.erase());
        self
    }

    /// Overrides the host's resource limits.
    pub fn limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    /// Validates the catalog and starts the registry on the current Tokio runtime.
    pub fn build(self) -> Result<Runtime, RuntimeError> {
        let limits = self.limits;
        if !(1..=Semaphore::MAX_PERMITS).contains(&limits.mailbox)
            || !(1..=usize::MAX / 2).contains(&limits.event_buffer)
        {
            return Err(RuntimeError::InvalidDefinition("invalid mailbox or event buffer capacity".into()));
        }
        let mut definitions = BTreeMap::new();
        for definition in self.definitions {
            let registration = definition?;
            let name = registration.descriptor.name.clone();
            if definitions.insert(name, Arc::new(registration)).is_some() {
                return Err(RuntimeError::InvalidDefinition("duplicate block name".into()));
            }
        }
        let mut schemas = HashMap::new();
        for event in definitions.values().flat_map(|r| &r.descriptor.events) {
            if schemas.insert(&event.name, &event.payload).is_some_and(|schema| schema != &event.payload) {
                return Err(RuntimeError::InvalidDefinition(event.name.clone()));
            }
        }
        let executor = Handle::try_current().map_err(|_| RuntimeError::Unavailable)?;
        let (requests, inbox) = mpsc::channel(limits.mailbox);
        let (control, signals) = mpsc::unbounded_channel();
        let registry = Registry {
            id: RuntimeId::new(),
            limits,
            definitions,
            entries: HashMap::new(),
            keys: HashMap::new(),
            control: control.clone(),
            jobs: JoinMap::new(),
        };
        Ok(Runtime {
            host: Arc::new(Host { requests, control, available: AtomicUsize::new(limits.sessions) }),
            task: executor.spawn(registry.run(inbox, signals)),
        })
    }
}

/// Owns a local host. Dropping it initiates shutdown without waiting for teardown.
pub struct Runtime {
    host: Arc<Host>,
    task: JoinHandle<()>,
}

impl Runtime {
    /// Starts a builder with an empty catalog and default limits.
    pub fn builder() -> RuntimeBuilder {
        RuntimeBuilder::default()
    }

    /// Opens a session shared by all clones and handles of this client.
    /// Excess sessions report `LimitExceeded` on use.
    pub fn client(&self) -> Client {
        let admitted =
            self.host.available.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1)).is_ok();
        let host = admitted.then(|| self.host.clone());
        Client { session: Arc::new(Session { id: ClientId::new(), host }) }
    }

    /// Stops admission and waits for factories and actors to finish.
    pub async fn shutdown(mut self) -> Result<(), RuntimeError> {
        let _ = self.host.control.send(Control::Shutdown);
        (&mut self.task).await.map_err(|_| RuntimeError::Unavailable)
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        let _ = self.host.control.send(Control::Shutdown);
    }
}

struct Registry {
    id: RuntimeId,
    limits: Limits,
    definitions: BTreeMap<String, Arc<Registration>>,
    entries: HashMap<BlockId, Entry>,
    keys: HashMap<BlockKey, BlockId>,
    control: mpsc::UnboundedSender<Control>,
    jobs: JoinMap<BlockId, Result<(), RuntimeError>>,
}

pub(super) struct Launch {
    pub(super) id: BlockId,
    pub(super) limits: Limits,
    pub(super) stop: CancellationToken,
    control: mpsc::UnboundedSender<Control>,
}

impl Launch {
    pub(super) fn publish<T: Block>(&self) -> mpsc::Receiver<Command<T>> {
        let (endpoint, mailbox) = mpsc::channel::<Command<T>>(self.limits.mailbox);
        let _ = self.control.send(Control::Ready(Ready { id: self.id, endpoint: Arc::new(endpoint) }));
        mailbox
    }
}

struct Entry {
    registration: Arc<Registration>,
    config: SharedValue,
    key: Option<BlockKey>,
    owner: Option<ClientId>,
    stop: CancellationToken,
    phase: Phase,
}

enum Phase {
    Starting(Vec<Reply<Ready>>),
    Running(Ready),
    Closing(Vec<Reply<()>>),
}

impl Entry {
    fn stop(&mut self) {
        if !matches!(self.phase, Phase::Closing(_)) {
            self.stop.cancel();
            self.phase = Phase::Closing(Vec::new());
        }
    }

    fn info(&self) -> Option<BlockInfo> {
        let Phase::Running(ready) = &self.phase else { return None };
        let descriptor = &self.registration.descriptor;
        Some(BlockInfo {
            id: ready.id,
            kind: descriptor.name.clone(),
            version: descriptor.version,
            key: self.key.clone(),
            lifetime: if self.owner.is_some() { Lifetime::Session } else { Lifetime::Runtime },
        })
    }
}

fn wait<T>(queue: &mut Vec<Reply<T>>, reply: Reply<T>, limit: usize) {
    queue.retain(|r| !r.is_closed());
    if queue.len() < limit {
        queue.push(reply);
    } else {
        let _ = reply.send(Err(RuntimeError::Busy));
    }
}

impl Registration {
    fn check(&self, contract: Contract) -> Result<(), RuntimeError> {
        if self.descriptor.name == contract.name && self.descriptor.version != contract.version {
            return Err(RuntimeError::UnsupportedVersion {
                expected: self.descriptor.version,
                actual: contract.version,
            });
        }
        if self.contract != contract.id {
            return Err(RuntimeError::WrongType);
        }
        Ok(())
    }
}

impl Registry {
    fn dispatch(&mut self, request: Request) {
        let limit = self.limits.mailbox;
        match request {
            Request::Create(contract, key, config, owner, reply) => {
                if reply.is_closed() {
                    return;
                }
                let result = match self.reserve(contract, key, config, owner) {
                    Ok(Phase::Starting(queue)) => return wait(queue, reply, limit),
                    Ok(Phase::Running(ready)) => Ok(ready.clone()),
                    Ok(Phase::Closing(_)) => Err(RuntimeError::Closed),
                    Err(error) => Err(error),
                };
                let _ = reply.send(result);
            }
            Request::Attach(contract, id, reply) => {
                let result = self.entries.get(&id).ok_or(RuntimeError::NotFound).and_then(|entry| {
                    entry.registration.check(contract)?;
                    let Phase::Running(ready) = &entry.phase else { return Err(RuntimeError::Closed) };
                    Ok(ready.clone())
                });
                let _ = reply.send(result);
            }
            Request::Close(client, id, reply) => {
                let error = match self.entries.get_mut(&id) {
                    None => RuntimeError::NotFound,
                    Some(entry) if entry.owner.is_some_and(|owner| owner != client) => RuntimeError::Forbidden,
                    Some(entry) => {
                        entry.stop();
                        let Phase::Closing(queue) = &mut entry.phase else { unreachable!() };
                        return wait(queue, reply, limit);
                    }
                };
                let _ = reply.send(Err(error));
            }
            Request::List(reply) => {
                let _ = reply.send(Ok(self.entries.values().filter_map(Entry::info).collect()));
            }
            Request::Describe(reply) => {
                let blocks = self.definitions.values().map(|r| r.descriptor.clone()).collect();
                let _ = reply.send(Ok(Catalog { blocks }));
            }
        }
    }

    async fn run(mut self, mut inbox: mpsc::Receiver<Request>, mut signals: mpsc::UnboundedReceiver<Control>) {
        // A full request queue must never starve shutdown, lease expiry or factory completion.
        loop {
            tokio::select! {
                biased;
                signal = signals.recv() => match signal {
                    Some(Control::Ready(ready)) => {
                        if let Some(entry) = self.entries.get_mut(&ready.id)
                            && let Phase::Starting(queue) = &mut entry.phase
                        {
                            for reply in queue.drain(..) {
                                let _ = reply.send(Ok(ready.clone()));
                            }
                            entry.phase = Phase::Running(ready);
                        }
                    }
                    Some(Control::Release(owner)) => {
                        for entry in self.entries.values_mut().filter(|e| e.owner == Some(owner)) {
                            entry.stop();
                        }
                    }
                    Some(Control::Shutdown) | None => break,
                },
                Some((id, result)) = self.jobs.join_next() => self.remove(id, result),
                request = inbox.recv() => {
                    let Some(request) = request else { break };
                    self.dispatch(request);
                }
            }
        }
        drop(inbox);
        drop(signals);
        for entry in self.entries.values_mut() {
            entry.stop();
        }
        while let Some((id, result)) = self.jobs.join_next().await {
            self.remove(id, result);
        }
    }

    fn reserve(
        &mut self,
        contract: Contract,
        key: Option<BlockKey>,
        config: SharedValue,
        owner: Option<ClientId>,
    ) -> Result<&mut Phase, RuntimeError> {
        if let Some(id) = key.as_ref().and_then(|key| self.keys.get(key)) {
            let entry = self.entries.get_mut(id).ok_or(RuntimeError::NotFound)?;
            if entry.owner != owner
                || entry.registration.check(contract).is_err()
                || !(entry.registration.equal)(entry.config.as_ref(), config.as_ref())
            {
                return Err(RuntimeError::KeyConflict);
            }
            return Ok(&mut entry.phase);
        }
        let registration = self.definitions.get(contract.name).ok_or(RuntimeError::NotFound)?.clone();
        registration.check(contract)?;
        if self.entries.len() >= self.limits.instances {
            return Err(RuntimeError::LimitExceeded);
        }
        let id = BlockId::new(self.id);
        if let Some(key) = &key {
            self.keys.insert(key.clone(), id);
        }
        let launch = Launch { id, limits: self.limits, stop: CancellationToken::new(), control: self.control.clone() };
        let entry = self.entries.entry(id).or_insert(Entry {
            registration: registration.clone(),
            config: config.clone(),
            key,
            owner,
            stop: launch.stop.clone(),
            phase: Phase::Starting(Vec::new()),
        });
        self.jobs.spawn(id, async move { (registration.start)(config, launch).await });
        Ok(&mut entry.phase)
    }

    fn remove(&mut self, id: BlockId, result: Result<Result<(), RuntimeError>, JoinError>) {
        let Some(entry) = self.entries.remove(&id) else { return };
        if let Some(key) = entry.key {
            self.keys.remove(&key);
        }
        match entry.phase {
            Phase::Starting(queue) => {
                let error = match result {
                    Ok(Err(error)) => error,
                    Err(error) if error.is_panic() => RuntimeError::Factory("instance startup panicked".into()),
                    _ => RuntimeError::Closed,
                };
                for reply in queue {
                    let _ = reply.send(Err(error.clone()));
                }
            }
            Phase::Closing(queue) => {
                for reply in queue {
                    let _ = reply.send(Ok(()));
                }
            }
            Phase::Running(_) => {}
        }
    }
}
