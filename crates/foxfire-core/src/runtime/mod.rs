mod agent;
mod git_review;

pub use git_review::{ReviewConnection, ReviewOverride};

use crate::command::CommandResult;
use crate::connection::Session;
use crate::session_core::{AgentInput, AgentSession, Effect};
use agent_client_protocol::{RawJsonRpcId, RequestCancellation};
use foxfire_acp::client::{AcpClientHandle, AcpEvent};
use futures::StreamExt;
use futures::future::{AbortHandle, Abortable, BoxFuture, abortable};
use futures::stream::FuturesUnordered;
use std::collections::VecDeque;
use tokio::sync::mpsc::UnboundedReceiver;

/// An opened session with a single owner for its reducer, requests and execution.
pub struct LiveSession {
    pub core: AgentSession,
    pub runtime: SessionRuntime,
}

impl LiveSession {
    pub fn start(session: Session) -> Self {
        let (config, runtime) = session.into_core();
        Self { core: AgentSession::new(config), runtime }
    }

    pub fn receive(&mut self, input: AgentInput) {
        self.core.on_input(input);
        if let Some(question) = self.core.unwatched_question() {
            question.withdrawal = self.runtime.watching.take();
        }
    }

    /// Execute commands immediately, leaving presentation effects for the caller.
    pub fn dispatch(&mut self) -> Vec<Effect> {
        for command in self.core.take_commands() {
            self.runtime.dispatch(command);
        }
        self.core.take_effects()
    }

    pub async fn shutdown(mut self) {
        // Unanswered requests must send cancellation before disconnecting their transport.
        drop(self.core);
        self.runtime.shutdown().await;
    }
}

/// Runs what an [`AgentSession`] asks for, and delivers what comes of it.
pub struct SessionRuntime {
    handle: AcpClientHandle,
    events: UnboundedReceiver<AcpEvent>,
    events_closed: bool,
    requests: FuturesUnordered<Task>,
    tasks: FuturesUnordered<Abortable<Task>>,
    preparing: Option<AbortHandle>,
    watching: Option<AbortHandle>,
    ready: VecDeque<CommandResult>,
}

type Task = BoxFuture<'static, CommandResult>;

impl SessionRuntime {
    pub fn new(handle: AcpClientHandle, events: UnboundedReceiver<AcpEvent>) -> Self {
        Self {
            handle,
            events,
            events_closed: false,
            requests: FuturesUnordered::new(),
            tasks: FuturesUnordered::new(),
            preparing: None,
            watching: None,
            ready: VecDeque::new(),
        }
    }

    pub async fn next(&mut self) -> AgentInput {
        if let Some(result) = self.ready.pop_front() {
            return AgentInput::Result(result);
        }
        loop {
            tokio::select! {
                event = self.events.recv(), if !self.events_closed => {
                    let Some(event) = event else {
                        self.events_closed = true;
                        return AgentInput::Event(AcpEvent::ConnectionClosed);
                    };
                    return AgentInput::Event(self.route(event));
                }
                Some(result) = self.requests.next(), if !self.requests.is_empty() => {
                    return AgentInput::Result(result);
                }
                Some(result) = self.tasks.next(), if !self.tasks.is_empty() => {
                    if let Ok(result) = result {
                        return AgentInput::Result(result);
                    }
                }
            }
        }
    }

    pub fn try_next_event(&mut self) -> Option<AcpEvent> {
        let event = self.events.try_recv().ok()?;
        Some(self.route(event))
    }

    pub async fn shutdown(&mut self) {
        self.handle.disconnect().await;
        self.requests.clear();
        self.tasks.clear();
    }

    fn route(&mut self, event: AcpEvent) -> AcpEvent {
        match event {
            AcpEvent::PermissionRequest { ref responder, .. } => {
                self.watch(responder.cancellation(), responder.raw_id());
            }
            AcpEvent::ElicitationRequest { ref responder, .. } => {
                self.watch(responder.cancellation(), responder.raw_id());
            }
            _ => {}
        }
        event
    }

    fn watch(&mut self, cancellation: RequestCancellation, id: &RawJsonRpcId) {
        let id = id.clone();
        let watching = self.start(Box::pin(async move {
            cancellation.cancelled().await;
            CommandResult::ElicitationWithdrawn(id)
        }));
        if let Some(superseded) = self.watching.replace(watching) {
            superseded.abort();
        }
    }

    fn start(&mut self, task: Task) -> AbortHandle {
        let (task, handle) = abortable(task);
        self.tasks.push(task);
        handle
    }
}
