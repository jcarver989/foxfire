mod agent;
#[cfg(target_arch = "wasm32")]
mod browser_host;
mod git_review;
#[cfg(not(target_arch = "wasm32"))]
mod native_host;

pub use git_review::ReviewOverride;

#[cfg(target_arch = "wasm32")]
use browser_host as host;
#[cfg(not(target_arch = "wasm32"))]
use native_host as host;

use crate::command::{Command, CommandResult};
use crate::connection::Session;
use crate::session_core::{Effect, Input, SessionCore};
use agent::Requests;
use agent_client_protocol::{RawJsonRpcId, RequestCancellation};
use clankerdiff_client::MaybeSend;
use foxfire_acp::client::{AcpClientHandle, AcpEvent};
use foxfire_artifacts::client::ArtifactLoader;
use futures::StreamExt;
#[cfg(not(target_arch = "wasm32"))]
use futures::future::BoxFuture;
#[cfg(target_arch = "wasm32")]
use futures::future::LocalBoxFuture;
use futures::future::{AbortHandle, Abortable, abortable};
use futures::stream::FuturesUnordered;
use git_review::GitReviewRuntime;
use std::collections::VecDeque;
use tokio::sync::mpsc::UnboundedReceiver;

/// An opened session with a single owner for its reducer, requests and execution.
pub struct LiveSession {
    pub core: SessionCore,
    pub runtime: SessionRuntime,
}

impl LiveSession {
    pub fn start(session: Session) -> Self {
        let (config, runtime) = session.into_core();
        Self { core: SessionCore::new(config), runtime }
    }

    /// Existing single-dialog hosts replace the previous question instead.
    pub fn concurrent_questions(mut self) -> Self {
        self.core.concurrent_questions = true;
        self
    }

    pub fn receive(&mut self, input: Input) {
        let source = match &input {
            Input::Event(event @ (AcpEvent::ElicitationRequest { .. } | AcpEvent::PermissionRequest { .. })) => {
                event.session_id().map(ToString::to_string)
            }
            _ => return self.core.on_input(input),
        };
        let previous = self.core.questions.last().map(|q| q.id);
        self.core.on_input(input);
        if let Some(question) = self.core.questions.last_mut().filter(|q| Some(q.id) != previous) {
            question.session = source;
            question.withdrawal = self.runtime.watching.take();
        }
    }

    /// Execute commands immediately, leaving presentation effects for the caller.
    pub fn dispatch(&mut self) -> Vec<Effect> {
        self.core
            .take_effects()
            .into_iter()
            .filter_map(|effect| match effect {
                Effect::Dispatch(command) => {
                    self.runtime.dispatch(command);
                    None
                }
                other => Some(other),
            })
            .collect()
    }

    pub async fn shutdown(self) {
        self.runtime.shutdown().await;
    }
}

/// The application event loop drives its session without owning its execution resources.
pub trait SessionDriver: MaybeSend {
    fn dispatch(&mut self, command: Command);
    fn next(&mut self) -> impl Future<Output = Input> + MaybeSend;
    fn try_next(&mut self) -> Option<Input>;
    fn set_review_override(&mut self, source: Option<ReviewOverride>);
    fn shutdown(self) -> impl Future<Output = ()> + MaybeSend;
}

impl SessionDriver for SessionRuntime {
    fn set_review_override(&mut self, source: Option<ReviewOverride>) {
        SessionRuntime::set_review_override(self, source);
    }

    fn dispatch(&mut self, command: Command) {
        SessionRuntime::dispatch(self, command);
    }

    async fn next(&mut self) -> Input {
        SessionRuntime::next(self).await
    }

    fn try_next(&mut self) -> Option<Input> {
        self.try_next_event().map(Input::Event)
    }

    async fn shutdown(mut self) {
        SessionRuntime::shutdown(&mut self).await;
    }
}

pub struct SessionRuntime {
    handle: AcpClientHandle,
    events: UnboundedReceiver<AcpEvent>,
    events_closed: bool,
    requests: Requests,
    tasks: FuturesUnordered<Abortable<Task>>,
    preparing: Option<AbortHandle>,
    watching: Option<AbortHandle>,
    git_review: GitReviewRuntime,
    artifacts: ArtifactLoader,
    ready: VecDeque<CommandResult>,
}

impl SessionRuntime {
    pub fn new(handle: AcpClientHandle, events: UnboundedReceiver<AcpEvent>) -> Self {
        Self {
            git_review: GitReviewRuntime::new(),
            artifacts: ArtifactLoader::new(handle.clone()),
            handle,
            events,
            events_closed: false,
            requests: Requests::new(),
            tasks: FuturesUnordered::new(),
            preparing: None,
            watching: None,
            ready: VecDeque::new(),
        }
    }

    /// Sets the host override for subsequent review opens, or clears it to use the session default.
    pub fn set_review_override(&mut self, source: Option<ReviewOverride>) {
        self.git_review.set_review_override(source);
    }

    pub fn dispatch(&mut self, command: Command) {
        let result = match command {
            Command::View(_) => unreachable!("view intents are routed to the session owner"),
            Command::Agent(command) => agent::execute(&self.handle, command, &mut self.requests),
            Command::GitReview(command) => self.git_review.dispatch(command, &mut self.requests),
            Command::PrepareSubmission { attachments, access } => {
                let preparing = self.start(host::prepare_submission(attachments, access));
                if let Some(superseded) = self.preparing.replace(preparing) {
                    superseded.abort();
                }
                None
            }
            Command::ReadWorkspaceStatus { cwd } => {
                self.start(host::resolve_workspace(cwd));
                None
            }
            Command::LoadArtifact { session_id, id } => self.artifacts.load(session_id, id).map(CommandResult::from),
        };
        self.ready.extend(result);
    }

    pub async fn next(&mut self) -> Input {
        if let Some(result) = self.ready.pop_front() {
            return Input::Result(result);
        }
        loop {
            tokio::select! {
                event = self.events.recv(), if !self.events_closed => {
                    let Some(event) = event else {
                        self.events_closed = true;
                        return Input::Event(AcpEvent::ConnectionClosed);
                    };
                    return Input::Event(self.route(event));
                }
                state = self.git_review.changed() => match state {
                    Some(state) => return Input::Result(CommandResult::GitReview(state)),
                    None => self.git_review.close(),
                },
                Some(result) = self.requests.next(), if !self.requests.is_empty() => {
                    return Input::Result(result);
                }
                loaded = self.artifacts.finished(), if self.artifacts.is_loading() => {
                    return Input::Result(loaded.into());
                }
                Some(result) = self.tasks.next(), if !self.tasks.is_empty() => {
                    if let Ok(result) = result {
                        return Input::Result(result);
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
        self.git_review.close();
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

/// Work that runs while the session does. Only native sessions move between threads.
#[cfg(not(target_arch = "wasm32"))]
type Task = BoxFuture<'static, CommandResult>;
#[cfg(target_arch = "wasm32")]
type Task = LocalBoxFuture<'static, CommandResult>;
