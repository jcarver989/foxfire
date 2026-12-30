use crate::backend::{ConnectFailure, SessionEvent, SessionLink};
use clankerdiff_client::MaybeSend;
use foxfire_acp::websocket::Endpoint;
#[cfg(not(target_arch = "wasm32"))]
use foxfire_blocks::session::ReviewOverride;
use foxfire_blocks::session::{BlockSession, RuntimeLease};
#[cfg(not(target_arch = "wasm32"))]
use foxfire_core::connection::Session;
use foxfire_core::session_core::{Intent, SessionViewConfig, ViewInput};
#[cfg(target_arch = "wasm32")]
use rouge::reactive::spawn;
#[cfg(not(target_arch = "wasm32"))]
use rouge::reactive::spawn_tokio;
#[cfg(target_arch = "wasm32")]
use std::future::Ready;
use std::future::{Future, ready};
#[cfg(not(target_arch = "wasm32"))]
use std::pin::Pin;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tracing::Instrument;
use web_time::Instant;

/// A session a host has opened, and where its changes are reviewed.
pub struct OpenedSession {
    session: Box<(SessionViewConfig, BlockSession)>,
    reconnect: Option<RuntimeLease>,
    review: Review,
}

/// Tells a thread which instance was launched for it, even if its session then fails to open.
pub struct Launches(UnboundedSender<SessionEvent>);

#[cfg(not(target_arch = "wasm32"))]
type Review = Pin<Box<dyn Future<Output = Option<ReviewOverride>> + Send>>;
/// Only a native host can configure where a session is reviewed.
#[cfg(target_arch = "wasm32")]
type Review = Ready<()>;

/// Opens a session and runs it until its agent disconnects or the link is dropped.
pub fn drive<T>(open: impl FnOnce(Launches) -> T) -> SessionLink
where
    T: Future<Output = Result<OpenedSession, ConnectFailure>> + MaybeSend + 'static,
{
    start_link(|messages, intents| {
        let opening = open(Launches(messages.clone()));
        run(opening, intents, messages)
    })
}

fn start_link<T>(run: impl FnOnce(UnboundedSender<SessionEvent>, UnboundedReceiver<Intent>) -> T) -> SessionLink
where
    T: Future<Output = ()> + MaybeSend + 'static,
{
    let (intents, intents_rx) = unbounded_channel();
    let (messages, events) = unbounded_channel();
    start(run(messages, intents_rx).in_current_span());
    SessionLink { intents, events }
}

impl OpenedSession {
    /// Join the session a relay serves, resuming this lease's previous connection if it can.
    pub async fn connect(endpoint: Endpoint, lease: RuntimeLease) -> Result<Self, ConnectFailure> {
        let opened = BlockSession::connect(endpoint, &lease).await?;
        Ok(Self { session: Box::new(opened), reconnect: Some(lease), review: unconfigured() })
    }

    /// Embed an ACP session, mounting only workspaces the session can access locally.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn embed(session: Session) -> Result<Self, ConnectFailure> {
        let opened = BlockSession::embed(session).await.map_err(|error| ConnectFailure::Other(error.to_string()))?;
        Ok(Self { session: Box::new(opened), reconnect: None, review: unconfigured() })
    }

    /// Reviews the session's changes where `review` says, instead of through its agent.
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub fn reviewed_at(mut self, review: impl Future<Output = Option<ReviewOverride>> + Send + 'static) -> Self {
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

fn unconfigured() -> Review {
    #[cfg(not(target_arch = "wasm32"))]
    return Box::pin(ready(None));
    #[cfg(target_arch = "wasm32")]
    ready(())
}

fn hand_off(
    messages: &UnboundedSender<SessionEvent>,
    config: SessionViewConfig,
    replay: Vec<ViewInput>,
    started: Instant,
) -> bool {
    let closed = replay.iter().any(is_closed);
    if messages.send(SessionEvent::Connected(Box::new(config), replay)).is_err() || closed {
        return false;
    }
    tracing::debug!(target: "foxfire_startup", elapsed_ms = started.elapsed().as_millis(), "Session handed to the UI");
    true
}

fn is_closed(input: &ViewInput) -> bool {
    matches!(input, ViewInput::ConnectionClosed)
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
    mut intents: UnboundedReceiver<Intent>,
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
                configured = &mut review, if review_pending => {
                    review_pending = false;
                    #[cfg(not(target_arch = "wasm32"))]
                    runtime.set_review_override(configured);
                    #[cfg(target_arch = "wasm32")]
                    let () = configured;
                    SessionEvent::OpenReview
                }
                input = runtime.next() => SessionEvent::Input(input),
                intent = intents.recv() => match intent {
                    Some(intent) => {
                        runtime.dispatch(intent);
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
    if let Some(lease) = reconnect {
        lease.remember(runtime.detach());
    } else {
        runtime.shutdown().await;
    }
}
