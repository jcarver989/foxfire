mod runtime;
use crate::backend::{ConnectFailure, SessionEvent, SessionLink};
use clankerdiff_client::MaybeSend;
use foxfire_acp::client::AcpEvent;
use foxfire_blocks::session::BlockSession;
use foxfire_core::command::Command;
#[cfg(not(target_arch = "wasm32"))]
use foxfire_core::connection::Session;
use foxfire_core::runtime::ReviewOverride;
use foxfire_core::session_core::{Input, SessionViewConfig};
use foxfire_runtime::ClientId;
#[cfg(target_arch = "wasm32")]
use rouge::reactive::spawn;
#[cfg(not(target_arch = "wasm32"))]
use rouge::reactive::spawn_tokio;
pub use runtime::{RuntimeLease, open_runtime};
use std::future::Future;
#[cfg(not(target_arch = "wasm32"))]
use std::future::ready;
use std::pin::Pin;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tracing::Instrument;
use web_time::Instant;

/// A session a host has opened, and where its changes are reviewed.
pub struct OpenedSession {
    session: Box<(SessionViewConfig, BlockSession)>,
    reconnect: Option<(ClientId, RuntimeLease)>,
    review: Review,
}

/// Tells a thread which instance was launched for it, even if its session then fails to open.
pub struct Launches(UnboundedSender<SessionEvent>);

#[cfg(not(target_arch = "wasm32"))]
type Review = Pin<Box<dyn Future<Output = Option<ReviewOverride>> + Send>>;
#[cfg(target_arch = "wasm32")]
type Review = Pin<Box<dyn Future<Output = Option<ReviewOverride>>>>;

/// Opens a session and runs it until its agent disconnects or the link is dropped.
pub fn drive<T>(open: impl FnOnce(Launches) -> T) -> SessionLink
where
    T: Future<Output = Result<OpenedSession, ConnectFailure>> + MaybeSend + 'static,
{
    start_link(|messages, commands| {
        let opening = open(Launches(messages.clone()));
        run(opening, commands, messages)
    })
}

fn start_link<T>(run: impl FnOnce(UnboundedSender<SessionEvent>, UnboundedReceiver<Command>) -> T) -> SessionLink
where
    T: Future<Output = ()> + MaybeSend + 'static,
{
    let (commands, commands_rx) = unbounded_channel();
    let (messages, events) = unbounded_channel();
    start(run(messages, commands_rx).in_current_span());
    SessionLink { commands, events }
}

impl OpenedSession {
    /// Embed an ACP session, mounting only workspaces the session can access locally.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn embed(session: Session) -> Result<Self, ConnectFailure> {
        let opened = BlockSession::embed(session).await.map_err(|error| ConnectFailure::Other(error.to_string()))?;
        Ok(Self { session: Box::new(opened), reconnect: None, review: Box::pin(ready(None)) })
    }

    /// Reviews the session's changes where `review` says, instead of through its agent.
    #[must_use]
    pub fn reviewed_at(mut self, review: impl Future<Output = Option<ReviewOverride>> + MaybeSend + 'static) -> Self {
        self.review = Box::pin(review);
        self
    }
}

impl Launches {
    pub fn launched(&self, instance: String) {
        let _ = self.0.send(SessionEvent::Launched(instance));
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn start(session: impl Future<Output = ()> + Send + 'static) {
    spawn_tokio(session);
}

#[cfg(target_arch = "wasm32")]
fn start(session: impl Future<Output = ()> + 'static) {
    spawn(session);
}

fn hand_off(
    messages: &UnboundedSender<SessionEvent>,
    config: SessionViewConfig,
    replay: Vec<Input>,
    started: Instant,
) -> bool {
    let closed = replay.iter().any(is_closed);
    if messages.send(SessionEvent::Connected(Box::new(config), replay)).is_err() || closed {
        return false;
    }
    tracing::debug!(target: "foxfire_startup", elapsed_ms = started.elapsed().as_millis(), "Session handed to the UI");
    true
}

fn is_closed(input: &Input) -> bool {
    matches!(input, Input::Event(AcpEvent::ConnectionClosed))
}

async fn connect<T>(
    opening: impl Future<Output = Result<T, ConnectFailure>>,
    messages: &UnboundedSender<SessionEvent>,
) -> Option<T> {
    let opened = tokio::select! {
        () = messages.closed() => return None,
        opened = opening => opened,
    };
    match opened {
        Ok(opened) => Some(opened),
        Err(failure) => {
            let _ = messages.send(SessionEvent::ConnectFailed(failure));
            None
        }
    }
}

async fn run(
    opening: impl Future<Output = Result<OpenedSession, ConnectFailure>>,
    mut commands: UnboundedReceiver<Command>,
    messages: UnboundedSender<SessionEvent>,
) {
    let started = Instant::now();
    let Some(OpenedSession { session, reconnect, mut review }) = connect(opening, &messages).await else {
        return;
    };
    let (config, mut runtime) = *session;
    let mut replay = Vec::new();
    while let Some(input) = runtime.try_next() {
        let closed = is_closed(&input);
        replay.push(input);
        if closed {
            break;
        }
    }
    let mut review_pending = true;
    if hand_off(&messages, config, replay, started) {
        loop {
            let message = tokio::select! {
                () = messages.closed() => break,
                source = &mut review, if review_pending => {
                    review_pending = false;
                    runtime.set_review_override(source);
                    SessionEvent::OpenReview
                }
                input = runtime.next() => SessionEvent::Input(input),
                command = commands.recv() => match command {
                    Some(command) => {
                        runtime.dispatch(command);
                        continue;
                    }
                    None => break,
                },
            };
            let closed = matches!(&message, SessionEvent::Input(input) if is_closed(input));
            if messages.send(message).is_err() || closed {
                break;
            }
        }
    }
    if let Some((id, lease)) = reconnect {
        lease.remember(id, runtime.detach());
    } else {
        runtime.shutdown().await;
    }
}
