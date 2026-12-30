//! Connection-scoped JSON-RPC requests and subscriptions.
use std::collections::HashMap;
use std::sync::{
    Arc, Weak,
    atomic::{AtomicU64, Ordering},
};

use futures::StreamExt;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};
use tokio_util::sync::CancellationToken;

use super::{EndReason, Write, Writer};
use crate::{
    BlockId, FrameTransport, MAX_FRAME_BYTES, PROTOCOL_VERSION, RpcError, RpcRequest, RuntimeError, RuntimeInfo,
    SubscriptionKind,
};
use serde::Deserialize;

const CAPACITY: usize = 256;

/// A multiplexed connection. Clones share the negotiated session.
#[derive(Clone)]
pub struct Remote(pub(crate) Arc<Connection>, Arc<RuntimeInfo>);

impl Remote {
    /// Establish a session, optionally resuming a disconnected lease.
    pub async fn connect(transport: FrameTransport, resume_token: Option<String>) -> Result<Self, RpcError> {
        Self::open(transport, RpcRequest::Info { resume_token, protocol: None, resumable: None }).await
    }

    /// Establish a session without retaining a lease after disconnect.
    pub async fn connect_once(transport: FrameTransport) -> Result<Self, RpcError> {
        Self::open(transport, RpcRequest::Info { resume_token: None, protocol: None, resumable: Some(false) }).await
    }

    async fn open(transport: FrameTransport, hello: RpcRequest) -> Result<Self, RpcError> {
        let (commands, mut inbox) = mpsc::channel(CAPACITY);
        let stop = CancellationToken::new();
        let (writer, send) = Writer::new(transport.outgoing);
        let connection =
            Arc::new(Connection { commands, writer: writer.clone(), next: AtomicU64::new(1), stop: stop.clone() });
        let mut driver =
            Driver { connection: Arc::downgrade(&connection), writer, pending: HashMap::new(), routes: HashMap::new() };
        let mut incoming = transport.incoming;
        let drive = async move {
            tokio::pin!(send);
            loop {
                tokio::select! {
                    () = stop.cancelled() => return None,
                    _ = &mut send => return None::<()>,
                    command = inbox.recv() => driver.command(command?)?,
                    frame = incoming.next() => {
                        let frame = frame?.ok()?;
                        if frame.len() > MAX_FRAME_BYTES { return None; }
                        driver.receive(serde_json::from_str(&frame).ok()?)?;
                    }
                }
            }
        };
        #[cfg(not(target_arch = "wasm32"))]
        tokio::spawn(drive);
        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_futures::spawn_local(async move {
            drive.await;
        });
        let value = connection.request(json!(hello), None).await?.0;
        let info: RuntimeInfo = serde_json::from_value(value).map_err(|_| RpcError::internal())?;
        if info.protocol != PROTOCOL_VERSION {
            return Err(RuntimeError::UnsupportedVersion { expected: PROTOCOL_VERSION, actual: info.protocol }.into());
        }
        Ok(Self(connection, Arc::new(info)))
    }

    /// The negotiated runtime and session identity.
    pub fn info(&self) -> &RuntimeInfo {
        &self.1
    }

    /// Send a protocol request without installing a subscription route.
    pub async fn execute(&self, req: RpcRequest) -> Result<Value, RpcError> {
        Ok(self.0.request(json!(req), None).await?.0)
    }

    /// Send a raw request. Dropping the future requests cancellation.
    pub async fn request(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        Ok(self.0.request(json!({"method":method,"params":params}), None).await?.0)
    }

    /// Subscribe to state or to one named event type.
    pub async fn subscribe(&self, block_id: BlockId, event: Option<&str>) -> Result<RemoteSubscription, RpcError> {
        let kind = if event.is_some() { SubscriptionKind::Event } else { SubscriptionKind::State };
        let req = RpcRequest::Subscribe { block_id, kind, event: event.map(str::to_owned) };
        self.0.request(json!(req), Some(kind)).await?.1.ok_or_else(RpcError::internal)
    }

    /// Wait for earlier outbound frames, including drop notifications, to reach the sink.
    pub async fn flush(&self) -> Result<(), RpcError> {
        let (tx, rx) = oneshot::channel();
        self.0.commands.send(Command::Flush(tx)).await.map_err(|_| RpcError::unavailable())?;
        rx.await.map_err(|_| RpcError::unavailable())
    }
}

pub(crate) struct Connection {
    commands: mpsc::Sender<Command>,
    writer: Writer,
    next: AtomicU64,
    stop: CancellationToken,
}

impl Connection {
    fn frame(&self, mut request: Value) -> (u64, String) {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        request["jsonrpc"] = "2.0".into();
        request["id"] = id.into();
        (id, request.to_string())
    }

    async fn request(&self, request: Value, kind: Option<SubscriptionKind>) -> Result<Response, RpcError> {
        let permit = self.commands.reserve().await.map_err(|_| RpcError::unavailable())?;
        let (id, frame) = self.frame(request);
        if frame.len() > MAX_FRAME_BYTES {
            return Err(RuntimeError::LimitExceeded.into());
        }
        if !self.writer.reserve(frame.len()) {
            return Err(RuntimeError::Busy.into());
        }
        let (reply, response) = oneshot::channel();
        permit.send(Command::Request(id, frame, Pending { reply, kind }));
        let mut guard = Cancel(self, Some(id));
        let result = response.await;
        guard.1 = None;
        result.map_err(|_| RpcError::unavailable())?
    }

    fn control(&self, command: Command) {
        // Disconnect rather than leak a server resource if cleanup cannot be queued.
        if self.commands.try_send(command).is_err() {
            self.stop.cancel();
        }
    }
}

struct Cancel<'a>(&'a Connection, Option<u64>);
impl Drop for Cancel<'_> {
    fn drop(&mut self) {
        if let Some(id) = self.1 {
            self.0.control(Command::Cancel(id));
        }
    }
}

enum Command {
    Request(u64, String, Pending),
    Cancel(u64),
    Unsubscribe(String),
    Forget(String),
    Flush(oneshot::Sender<()>),
}
struct Pending {
    reply: oneshot::Sender<Result<Response, RpcError>>,
    kind: Option<SubscriptionKind>,
}
type Response = (Value, Option<RemoteSubscription>);

/// A routed subscription. Dropping it requests removal on the connection.
#[must_use]
pub struct RemoteSubscription {
    /// Atomic initial snapshot or event sequence.
    pub initial: Value,
    connection: Arc<Connection>,
    id: Option<String>,
    feed: Feed,
    end: oneshot::Receiver<Result<(), RpcError>>,
}
enum Feed {
    State(watch::Receiver<Value>),
    Event(mpsc::Receiver<Value>),
}
enum Delivery {
    State(watch::Sender<Value>),
    Event(mpsc::Sender<Value>),
}
struct Route {
    delivery: Delivery,
    end: oneshot::Sender<Result<(), RpcError>>,
}

impl RemoteSubscription {
    /// Receive a snapshot or event, returning a terminal error at most once.
    pub async fn next(&mut self) -> Result<Option<Value>, RpcError> {
        if self.id.is_none() {
            return Ok(None);
        }
        let value = match &mut self.feed {
            Feed::State(rx) => rx.changed().await.ok().map(|()| rx.borrow_and_update().clone()),
            Feed::Event(rx) => rx.recv().await,
        };
        if value.is_none() {
            self.id = None;
            self.end.try_recv().map_err(|_| RpcError::unavailable())??;
        }
        Ok(value)
    }

    /// Confirm removal with the server while connected.
    pub async fn unsubscribe(mut self) -> Result<(), RpcError> {
        if let Some(subscription_id) = self.id.clone() {
            let req = RpcRequest::Unsubscribe { subscription_id };
            self.connection.request(json!(req), None).await?;
            if let Some(id) = self.id.take() {
                self.connection.control(Command::Forget(id));
            }
        }
        Ok(())
    }
}
impl Drop for RemoteSubscription {
    fn drop(&mut self) {
        if let Some(id) = self.id.take() {
            self.connection.control(Command::Unsubscribe(id));
        }
    }
}

struct Driver {
    connection: Weak<Connection>,
    writer: Writer,
    pending: HashMap<u64, Pending>,
    routes: HashMap<String, Route>,
}
impl Driver {
    fn command(&mut self, command: Command) -> Option<()> {
        match command {
            Command::Request(id, frame, pending) => {
                let error = if self.pending.len() >= CAPACITY || self.writer.frames.capacity() <= 1 {
                    RuntimeError::Busy
                } else if pending.kind.is_some()
                    && self.routes.len() + self.pending.values().filter(|p| p.kind.is_some()).count() >= CAPACITY
                {
                    RuntimeError::LimitExceeded
                } else {
                    self.writer.frames.try_send(Write::Frame(frame)).ok()?;
                    self.pending.insert(id, pending);
                    return Some(());
                };
                self.writer.bytes.send_modify(|used| *used -= frame.len());
                let _ = pending.reply.send(Err(error.into()));
            }
            Command::Flush(done) => self.writer.frames.try_send(Write::Barrier(done)).ok()?,
            Command::Cancel(id) if self.pending.contains_key(&id) => {
                let mut notice = json!(RpcRequest::Cancel { request_id: id.into() });
                notice["jsonrpc"] = "2.0".into();
                self.writer.send(notice.to_string()).ok()?;
            }
            Command::Unsubscribe(id) if self.routes.remove(&id).is_some() => self.remove(id)?,
            Command::Forget(id) => {
                self.routes.remove(&id);
            }
            Command::Cancel(_) | Command::Unsubscribe(_) => (),
        }
        Some(())
    }

    fn remove(&self, subscription_id: String) -> Option<()> {
        let req = RpcRequest::Unsubscribe { subscription_id };
        self.writer.send(self.connection.upgrade()?.frame(json!(req)).1).ok()
    }

    fn receive(&mut self, mut message: Value) -> Option<()> {
        if message.get("jsonrpc")? != "2.0" {
            return None;
        }
        if let Some(method) = message.get("method") {
            return self.notify(method.as_str()?, message.get("params")?);
        }
        let Some(pending) = self.pending.remove(&message.get("id")?.as_u64()?) else {
            return Some(());
        };
        let result = if let Some(error) = message.get_mut("error") {
            Err(serde_json::from_value(error.take()).ok()?)
        } else {
            let mut value = message.get_mut("result")?.take();
            let subscription = match pending.kind {
                None => None,
                Some(kind) => Some(self.install(&mut value, kind)?),
            };
            Ok((value, subscription))
        };
        let _ = pending.reply.send(result);
        Some(())
    }

    fn install(&mut self, result: &mut Value, kind: SubscriptionKind) -> Option<RemoteSubscription> {
        let id = result.get("subscriptionId")?.as_str()?.to_owned();
        if self.routes.contains_key(&id) {
            return None;
        }
        let (initial, delivery, feed) = match kind {
            SubscriptionKind::Event => {
                let (tx, rx) = mpsc::channel(CAPACITY);
                (Value::from(result.get("sequence")?.as_u64()?), Delivery::Event(tx), Feed::Event(rx))
            }
            SubscriptionKind::State => {
                let (tx, rx) = watch::channel(Value::Null);
                (result.get_mut("snapshot")?.take(), Delivery::State(tx), Feed::State(rx))
            }
        };
        let (end, receiver) = oneshot::channel();
        self.routes.insert(id.clone(), Route { delivery, end });
        Some(RemoteSubscription { initial, connection: self.connection.upgrade()?, id: Some(id), feed, end: receiver })
    }

    fn notify(&mut self, method: &str, params: &Value) -> Option<()> {
        let id = params.get("subscriptionId")?.as_str()?;
        let Some(route) = self.routes.get(id) else {
            return Some(());
        };
        let result = match (method, &route.delivery) {
            ("block.changed", Delivery::State(tx)) => {
                tx.send_replace(params.get("snapshot")?.clone());
                return Some(());
            }
            ("block.event", Delivery::Event(tx)) => {
                if tx.try_send(params.clone()).is_ok() {
                    return Some(());
                }
                self.remove(id.to_owned())?;
                EndReason::Lagged.result()
            }
            ("block.ended", _) => {
                let reason = params.get("reason")?;
                let raw = reason.as_str()?;
                match EndReason::deserialize(reason) {
                    Ok(reason) => reason.result(),
                    Err(_) => Err(terminal_error(raw)),
                }
            }
            _ => return None,
        };
        // Publish the reason before closing the feed, even when its buffer is full.
        let route = self.routes.remove(id)?;
        let _ = route.end.send(result);
        Some(())
    }
}

impl EndReason {
    fn result(self) -> Result<(), RpcError> {
        match self {
            Self::Closed => Ok(()),
            Self::AccessRevoked => Err(RuntimeError::Forbidden.into()),
            Self::Lagged | Self::Failed => Err(terminal_error(self.as_str())),
        }
    }
}

fn terminal_error(reason: &str) -> RpcError {
    RpcError { code: -32000, message: reason.into(), data: json!({"kind":reason}) }
}
