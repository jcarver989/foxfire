use std::any::TypeId;
use std::collections::HashMap;
use std::mem::take;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use futures::{FutureExt, future::BoxFuture};
use thiserror::Error;
use tokio::sync::{broadcast, watch};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use super::{Instance, Limits, registry::Launch};
use crate::client::{Command, EventSource, Operation, SharedValue, Value};
use crate::{Block, BlockId, ClientId, Emits, Event, EventType, Method, RuntimeError, Snapshot, Watch};

type State<T> = <<T as Instance>::Contract as Block>::State;
pub(super) type Handler<T, U> =
    for<'a> fn(&'a mut T, U, &'a mut Context<T>) -> BoxFuture<'a, Result<<U as Method>::Output, <U as Method>::Error>>;
pub(super) type Dispatch<T> = Box<
    dyn for<'a> Fn(&'a mut T, Value, &'a mut Context<T>) -> BoxFuture<'a, Result<Value, RuntimeError>> + Send + Sync,
>;

pub(super) fn dispatch<T: Instance, U: Method<Block = T::Contract>>(handler: Handler<T, U>) -> Dispatch<T> {
    Box::new(move |actor, request, cx| {
        let request = *request.downcast::<U>().expect("dispatch by request type");
        Box::pin(async move {
            let result = handler(actor, request, cx).await;
            cx.finish(result.is_ok())?;
            Ok(Box::new(result) as Value)
        })
    })
}

/// Admission error for a background operation.
#[derive(Debug, Error)]
pub enum SpawnError {
    #[error("instance task limit reached")]
    LimitExceeded,
}

/// Commit an external input or completed task as a single actor turn.
pub type Completion<T> = Box<dyn FnOnce(&mut T, &mut Context<T>) + Send>;
type TaskResult<T> = (Option<ClientId>, Completion<T>);

struct Topic {
    sequence: u64,
    sender: broadcast::Sender<Event<SharedValue>>,
}

struct Pending<T: Instance> {
    state: Option<State<T>>,
    events: Vec<SharedValue>,
    tasks: Vec<BoxFuture<'static, TaskResult<T>>>,
    invalid_event: bool,
}

impl<T: Instance> Default for Pending<T> {
    fn default() -> Self {
        Self { state: None, events: Vec::new(), tasks: Vec::new(), invalid_event: false }
    }
}

/// Transactional public state, events and deferred work for the current turn.
pub struct Context<T: Instance> {
    state: watch::Sender<Arc<Snapshot<State<T>>>>,
    current: Arc<Snapshot<State<T>>>,
    source: BlockId,
    origin: Option<ClientId>,
    topics: HashMap<TypeId, Topic>,
    tasks: JoinSet<TaskResult<T>>,
    pending: Pending<T>,
    limits: Limits,
    cancellation: CancellationToken,
    shutdown: CancellationToken,
}

impl<T: Instance> Context<T> {
    pub fn state(&self) -> &State<T> {
        self.pending.state.as_ref().unwrap_or(&self.current.state)
    }

    pub fn state_mut(&mut self) -> &mut State<T> {
        self.pending.state.get_or_insert_with(|| self.current.state.clone())
    }

    pub fn cancellation(&self) -> CancellationToken {
        self.cancellation.clone()
    }

    /// Buffer a declared event until the current turn commits.
    pub fn emit<U: EventType>(&mut self, data: U)
    where
        T::Contract: Emits<U>,
    {
        if self.topics.contains_key(&TypeId::of::<U>()) {
            self.pending.events.push(Arc::new(data));
        } else {
            self.pending.invalid_event = true;
        }
    }

    pub fn spawn<U: Send + 'static>(
        &mut self,
        work: impl Future<Output = U> + Send + 'static,
        completion: fn(&mut T, U, &mut Self),
    ) -> Result<(), SpawnError> {
        if self.tasks.len() + self.pending.tasks.len() >= self.limits.tasks {
            return Err(SpawnError::LimitExceeded);
        }
        let origin = self.origin;
        self.pending.tasks.push(Box::pin(async move {
            let value = work.await;
            let complete: Completion<T> = Box::new(move |actor, cx| completion(actor, value, cx));
            (origin, complete)
        }));
        Ok(())
    }

    fn finish(&mut self, success: bool) -> Result<(), RuntimeError> {
        let pending = take(&mut self.pending);
        if pending.invalid_event {
            return Err(RuntimeError::InvalidDefinition(T::Contract::NAME.into()));
        }
        if !success {
            return Ok(());
        }
        if let Some(state) = pending.state
            && state != self.current.state
        {
            self.current = Arc::new(Snapshot { revision: self.current.revision + 1, state });
            self.state.send_replace(self.current.clone());
        }
        let origin = self.origin;
        for data in pending.events {
            let topic = self.topics.get_mut(&data.as_ref().type_id()).expect("validated emission");
            topic.sequence += 1;
            let _ = topic.sender.send(Event {
                source: self.source,
                sequence: topic.sequence,
                revision: self.current.revision,
                origin,
                data,
            });
        }
        for work in pending.tasks {
            self.tasks.spawn(work);
        }
        Ok(())
    }

    async fn execute(&mut self, actor: &mut T, command: Command<T::Contract>, methods: &HashMap<TypeId, Dispatch<T>>) {
        let Command { operation, cancellation, origin } = command;
        if cancellation.is_cancelled() {
            // Queued cancellation comes from dropping the reply receiver.
            return;
        }
        self.origin = Some(origin);
        self.cancellation = cancellation.clone();
        let guard = cancellation.drop_guard();
        match operation {
            Operation::Call(request, reply) => {
                let result = match methods.get(&(*request).type_id()) {
                    Some(handler) => handler(actor, request, self).await,
                    None => Err(RuntimeError::UnknownMethod),
                };
                let _ = reply.send(result);
            }
            Operation::State(reply) => {
                let _ = reply.send(Ok((*self.current).clone()));
            }
            Operation::Watch(reply) => {
                let _ = reply.send(self.admit_subscription().map(|()| Watch::new(self.state.subscribe())));
            }
            Operation::Subscribe(id, reply) => {
                let _ = reply.send(self.subscribe(id));
            }
        }
        guard.disarm();
    }

    fn admit_subscription(&self) -> Result<(), RuntimeError> {
        let listeners: usize = self.topics.values().map(|topic| topic.sender.receiver_count()).sum();
        if self.state.receiver_count() + listeners >= self.limits.subscriptions {
            return Err(RuntimeError::LimitExceeded);
        }
        Ok(())
    }

    fn subscribe(&self, id: TypeId) -> Result<EventSource, RuntimeError> {
        self.admit_subscription()?;
        let topic = self.topics.get(&id).ok_or(RuntimeError::WrongType)?;
        Ok(EventSource {
            sequence: topic.sequence,
            receiver: topic.sender.subscribe(),
            shutdown: self.shutdown.clone(),
        })
    }
}

pub(super) async fn run<T: Instance>(
    mut actor: T,
    launch: Launch,
    methods: Arc<HashMap<TypeId, Dispatch<T>>>,
    events: Vec<TypeId>,
) {
    let current = Arc::new(Snapshot { revision: 0, state: actor.initial_state() });
    let topic = || Topic { sequence: 0, sender: broadcast::Sender::new(launch.limits.event_buffer) };
    let mut cx = Context::<T> {
        source: launch.id,
        origin: None,
        state: watch::Sender::new(current.clone()),
        current,
        topics: events.into_iter().map(|id| (id, topic())).collect(),
        tasks: JoinSet::new(),
        pending: Pending::default(),
        limits: launch.limits,
        cancellation: launch.stop.child_token(),
        shutdown: launch.stop.clone(),
    };
    let mut mailbox = launch.publish::<T::Contract>();
    let turns = async {
        while !launch.stop.is_cancelled() {
            let (origin, complete) = tokio::select! {
                input = actor.next_turn() => {
                    let Some(complete) = input else {
                        launch.stop.cancel();
                        break;
                    };
                    (None, complete)
                }
                Some(done) = cx.tasks.join_next() => {
                    let Ok(result) = done else { break };
                    result
                }
                message = mailbox.recv() => {
                    let Some(command) = message else { break };
                    cx.execute(&mut actor, command, &methods).await;
                    continue;
                }
            };
            cx.origin = origin;
            cx.cancellation = launch.stop.child_token();
            complete(&mut actor, &mut cx);
            if cx.finish(true).is_err() {
                break;
            }
        }
    };
    // Only instance shutdown may interrupt a turn. Even a panicking turn must join its children.
    let turns = AssertUnwindSafe(turns).catch_unwind();
    let result = launch.stop.run_until_cancelled(turns).await;
    drop(mailbox);
    cx.tasks.shutdown().await;
    drop(cx);
    if !matches!(result, Some(Err(_))) {
        actor.shutdown().await;
    }
}
