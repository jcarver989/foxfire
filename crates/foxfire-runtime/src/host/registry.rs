use std::any::Any;
use std::collections::{BTreeMap, HashMap};
use std::mem::take;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use futures::future::BoxFuture;
use serde_json::Value;
use tokio::runtime::Handle;
use tokio::sync::{Semaphore, mpsc};
use tokio::task::{JoinError, JoinHandle};
use tokio::time::{Instant, sleep_until};
use tokio_util::sync::CancellationToken;
use tokio_util::task::JoinMap;
use uuid::Uuid;

use super::{Adapters, Definition, Instance, Limits, Resolved};
use crate::client::{Command, Contract, Control, Host, Ready, Reply, Request, Session, SharedValue};
use crate::{
    Access, Block, BlockDescriptor, BlockId, BlockInfo, BlockKey, Catalog, Client, ClientId, Lifetime, RuntimeError,
    RuntimeId,
};

type Start = dyn Fn(SharedValue, Launch) -> BoxFuture<'static, Result<(), RuntimeError>> + Send + Sync;

pub(crate) struct Registration {
    pub(super) descriptor: BlockDescriptor,
    pub(super) wire: Adapters,
    pub(super) decode: fn(Value) -> serde_json::Result<SharedValue>,
    pub(super) contract: Contract,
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
        let host = Arc::new(Host {
            id: RuntimeId::new(),
            limits,
            definitions,
            requests,
            control,
            available: AtomicUsize::new(limits.sessions),
        });
        let registry = Registry {
            host: host.clone(),
            idle: HashMap::new(),
            entries: HashMap::new(),
            keys: HashMap::new(),
            jobs: JoinMap::new(),
        };
        Ok(Runtime { host, task: executor.spawn(registry.run(inbox, signals)) })
    }
}

/// Owns a local host. Dropping it initiates shutdown without waiting for teardown.
pub struct Runtime {
    pub(crate) host: Arc<Host>,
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
        self.host.client()
    }

    /// Stops admission and waits for factories and actors to finish.
    pub async fn shutdown(mut self) -> Result<(), RuntimeError> {
        let _ = self.host.control.send(Control::Shutdown);
        (&mut self.task).await.map_err(|_| RuntimeError::Unavailable)
    }
}

impl Host {
    pub(crate) fn client(self: &Arc<Self>) -> Client {
        let admitted = self.available.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1)).is_ok();
        let host = admitted.then(|| self.clone());
        Client::local(Session { id: ClientId::new(), host })
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        let _ = self.host.control.send(Control::Shutdown);
    }
}

pub(crate) struct Lease {
    pub(crate) client: Client,
    pub(crate) token: Option<String>,
    principal: String,
    grace: Duration,
}

impl Drop for Lease {
    fn drop(&mut self) {
        let Some(host) = self.client.session.host() else { return };
        let Some(token) = self.token.take() else { return };
        let claim = (take(&mut self.principal), token);
        let expires = Instant::now().checked_add(self.grace);
        let _ = host.control.send(Control::Retain(claim, self.client.clone(), expires));
    }
}

struct Registry {
    host: Arc<Host>,
    idle: HashMap<(String, String), (Client, Option<Instant>)>,
    entries: HashMap<BlockId, Entry>,
    keys: HashMap<BlockKey, BlockId>,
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
    info: BlockInfo,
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

    fn visible(&self, client: ClientId) -> bool {
        self.owner.is_none_or(|owner| owner == client)
    }

    fn resolve(&self) -> Result<Resolved, RuntimeError> {
        Ok(Resolved { ready: self.ready()?.clone(), info: self.info.clone(), registration: self.registration.clone() })
    }

    fn ready(&self) -> Result<&Ready, RuntimeError> {
        let Phase::Running(ready) = &self.phase else { return Err(RuntimeError::Closed) };
        Ok(ready)
    }
}

fn respond<T>(reply: Reply<T>, result: Result<T, RuntimeError>) {
    let _ = reply.send(result);
}

fn wait<T>(queue: &mut Vec<Reply<T>>, reply: Reply<T>, limit: usize) {
    queue.retain(|r| !r.is_closed());
    if queue.len() < limit {
        queue.push(reply);
    } else {
        respond(reply, Err(RuntimeError::Busy));
    }
}

impl Registration {
    fn check(&self, contract: &Contract) -> Result<(), RuntimeError> {
        let expected = self.contract.version;
        if self.contract.name == contract.name && expected != contract.version {
            return Err(RuntimeError::UnsupportedVersion { expected, actual: contract.version });
        }
        (self.contract.id == contract.id).then_some(()).ok_or(RuntimeError::WrongType)
    }
}

impl Registry {
    fn claim(
        &mut self,
        principal: String,
        token: Option<String>,
        grace: Option<Duration>,
    ) -> Result<Lease, RuntimeError> {
        let client = if let Some(token) = token {
            self.idle
                .remove(&(principal.clone(), token))
                .filter(|(_, expires)| expires.is_none_or(|at| at > Instant::now()))
                .ok_or(RuntimeError::SessionExpired)?
                .0
        } else {
            let client = self.host.client();
            client.session.host().ok_or(RuntimeError::LimitExceeded)?;
            client
        };
        Ok(Lease {
            client,
            principal,
            grace: grace.unwrap_or_default(),
            token: grace.map(|_| Uuid::new_v4().simple().to_string()),
        })
    }

    fn list(&self, client: Option<ClientId>) -> Vec<BlockInfo> {
        self.entries
            .values()
            .filter(|entry| client.is_none_or(|id| entry.visible(id)) && entry.ready().is_ok())
            .map(|entry| entry.info.clone())
            .collect()
    }

    fn dispatch(&mut self, request: Request) {
        let limit = self.host.limits.mailbox;
        match request {
            Request::Claim(.., reply) if reply.is_closed() => (),
            Request::Create(.., reply) if reply.is_closed() => (),
            Request::Claim(principal, token, grace, reply) => respond(reply, self.claim(principal, token, grace)),
            Request::Resolve(client, id, reply) => {
                let entry = self.entries.get(&id).filter(|entry| entry.visible(client));
                respond(reply, entry.ok_or(RuntimeError::NotFound).and_then(Entry::resolve));
            }
            Request::Create(contract, key, config, owner, reply) => {
                let result = match self.reserve(&contract, key, config, owner) {
                    Ok(Phase::Starting(queue)) => return wait(queue, reply, limit),
                    Ok(Phase::Running(ready)) => Ok(ready.clone()),
                    Ok(Phase::Closing(_)) => Err(RuntimeError::Closed),
                    Err(error) => Err(error),
                };
                respond(reply, result);
            }
            Request::Attach(contract, id, reply) => {
                let result = self.entries.get(&id).ok_or(RuntimeError::NotFound).and_then(|entry| {
                    entry.registration.check(&contract)?;
                    entry.ready().cloned()
                });
                respond(reply, result);
            }
            Request::Close(client, id, reply) => {
                let error = match self.entries.get_mut(&id) {
                    None => RuntimeError::NotFound,
                    Some(entry) if !entry.visible(client) => RuntimeError::Forbidden,
                    Some(entry) => {
                        entry.stop();
                        let Phase::Closing(queue) = &mut entry.phase else { unreachable!() };
                        return wait(queue, reply, limit);
                    }
                };
                respond(reply, Err(error));
            }
            Request::List(client, reply) => respond(reply, Ok(self.list(client))),
            Request::Describe(reply) => {
                let blocks = self.host.definitions.values().map(|r| r.descriptor.clone()).collect();
                respond(reply, Ok(Catalog { blocks }));
            }
        }
    }

    async fn run(mut self, mut inbox: mpsc::Receiver<Request>, mut signals: mpsc::UnboundedReceiver<Control>) {
        // A full request queue must never starve shutdown, lease expiry or factory completion.
        loop {
            let deadline = self.idle.values().filter_map(|(_, expires)| *expires).min();
            tokio::select! {
                biased;
                () = async { if let Some(at) = deadline { sleep_until(at).await; } }, if deadline.is_some() => {
                    self.idle.retain(|_, (_, expires)| expires.is_none_or(|at| at > Instant::now()));
                }
                signal = signals.recv() => match signal {
                    Some(Control::Ready(ready)) => {
                        if let Some(entry) = self.entries.get_mut(&ready.id)
                            && let Phase::Starting(queue) = &mut entry.phase
                        {
                            for reply in queue.drain(..) {
                                respond(reply, Ok(ready.clone()));
                            }
                            entry.phase = Phase::Running(ready);
                        }
                    }
                    Some(Control::Retain(claim, client, expires)) => { self.idle.insert(claim, (client, expires)); }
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
        contract: &Contract,
        key: Option<BlockKey>,
        config: SharedValue,
        owner: Option<ClientId>,
    ) -> Result<&mut Phase, RuntimeError> {
        let lifetime = if owner.is_some() { Lifetime::Session } else { Lifetime::Runtime };
        // Inspect the reservation before comparing config, even while its factory is pending.
        let grants = contract.remote.as_ref().map(|(client, policy)| (*client, policy.borrow()));
        if let Some((_, policy)) = &grants
            && !policy.permits(Access::Create { kind: contract.name, key: key.as_ref(), lifetime })
        {
            return Err(RuntimeError::Forbidden);
        }
        if let Some(id) = key.as_ref().and_then(|key| self.keys.get(key)) {
            let entry = self.entries.get_mut(id).ok_or(RuntimeError::NotFound)?;
            if let Some((client, policy)) = &grants {
                if !entry.visible(*client) {
                    return Err(RuntimeError::NotFound);
                }
                if !policy.permits(Access::Inspect(&entry.info)) {
                    return Err(RuntimeError::Forbidden);
                }
            }
            if entry.owner != owner
                || entry.registration.check(contract).is_err()
                || !(entry.registration.equal)(entry.config.as_ref(), config.as_ref())
            {
                return Err(RuntimeError::KeyConflict);
            }
            return Ok(&mut entry.phase);
        }
        let registration = self.host.definitions.get(contract.name).ok_or(RuntimeError::NotFound)?.clone();
        registration.check(contract)?;
        if self.entries.len() >= self.host.limits.instances {
            return Err(RuntimeError::LimitExceeded);
        }
        let id = BlockId::new(self.host.id);
        let info = BlockInfo { id, kind: contract.name.into(), version: contract.version, key, lifetime };
        if let Some((_, policy)) = &grants
            && !policy.permits(Access::Inspect(&info))
        {
            return Err(RuntimeError::Forbidden);
        }
        if let Some(key) = &info.key {
            self.keys.insert(key.clone(), id);
        }
        let launch =
            Launch { id, limits: self.host.limits, stop: CancellationToken::new(), control: self.host.control.clone() };
        let entry = self.entries.entry(id).or_insert(Entry {
            registration: registration.clone(),
            config: config.clone(),
            info,
            owner,
            stop: launch.stop.clone(),
            phase: Phase::Starting(Vec::new()),
        });
        self.jobs.spawn(id, async move { (registration.start)(config, launch).await });
        Ok(&mut entry.phase)
    }

    fn remove(&mut self, id: BlockId, result: Result<Result<(), RuntimeError>, JoinError>) {
        let Some(entry) = self.entries.remove(&id) else { return };
        if let Some(key) = entry.info.key {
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
                    respond(reply, Err(error.clone()));
                }
            }
            Phase::Closing(queue) => {
                for reply in queue {
                    respond(reply, Ok(()));
                }
            }
            Phase::Running(_) => {}
        }
    }
}
