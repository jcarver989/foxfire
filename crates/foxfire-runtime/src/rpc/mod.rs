mod client;
pub use client::*;
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
mod server;
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
pub use server::*;
#[cfg(all(feature = "websocket", not(target_arch = "wasm32")))]
mod websocket;
#[cfg(all(feature = "websocket", not(target_arch = "wasm32")))]
pub use websocket::*;

#[cfg(not(target_arch = "wasm32"))]
use futures::stream::BoxStream;
#[cfg(target_arch = "wasm32")]
use futures::stream::LocalBoxStream as BoxStream;
use std::pin::Pin;

#[cfg(not(target_arch = "wasm32"))]
type FrameSink = Pin<Box<dyn Sink<String, Error = TransportError> + Send>>;
#[cfg(target_arch = "wasm32")]
type FrameSink = Pin<Box<dyn Sink<String, Error = TransportError>>>;

use futures::{Sink, SinkExt, Stream, StreamExt, channel::mpsc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;
use tokio::sync::{mpsc as queue, oneshot, watch};

use crate::{BlockId, BlockKey, ClientId, Lifetime, RuntimeError, RuntimeId};

/// Maximum encoded size of one JSON-RPC message.
pub const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;
/// Major version served at `/blocks/v1`.
pub const PROTOCOL_VERSION: u32 = 1;

/// An I/O or framing failure. Never includes the frame or endpoint credentials.
#[derive(Debug, Error)]
#[error("block transport failed")]
pub struct TransportError;

/// Independently pollable UTF-8 frame streams for one authenticated connection.
pub struct FrameTransport {
    pub incoming: BoxStream<'static, Result<String, TransportError>>,
    pub outgoing: FrameSink,
}

impl FrameTransport {
    #[cfg(target_arch = "wasm32")]
    pub fn new<T, U>(incoming: T, outgoing: U) -> Self
    where
        T: Stream<Item = Result<String, TransportError>> + 'static,
        U: Sink<String, Error = TransportError> + 'static,
    {
        Self { incoming: incoming.boxed_local(), outgoing: Box::pin(outgoing) }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn new<T, U>(incoming: T, outgoing: U) -> Self
    where
        T: Stream<Item = Result<String, TransportError>> + Send + 'static,
        U: Sink<String, Error = TransportError> + Send + 'static,
    {
        Self { incoming: incoming.boxed(), outgoing: Box::pin(outgoing) }
    }

    /// A bounded, bidirectional in-memory link using the same codec as a socket.
    pub fn pair() -> (Self, Self) {
        let (a, rx_a) = mpsc::channel(8);
        let (b, rx_b) = mpsc::channel(8);
        (
            Self::new(rx_a.map(Ok), b.sink_map_err(|_| TransportError)),
            Self::new(rx_b.map(Ok), a.sink_map_err(|_| TransportError)),
        )
    }
}

/// Handshake result. The rotating resume credential must not be logged.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeInfo {
    pub protocol: u32,
    pub runtime_id: RuntimeId,
    pub session_id: ClientId,
    pub resume_token: Option<String>,
    pub grace_ms: u64,
    pub limits: Value,
}

/// Terminal reason carried by a `block.ended` notification.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum EndReason {
    Closed,
    Lagged,
    AccessRevoked,
    Failed,
}

impl EndReason {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Closed => "closed",
            Self::Lagged => "lagged",
            Self::AccessRevoked => "access_revoked",
            Self::Failed => "failed",
        }
    }
}

/// A structured protocol rejection. Code -32001 carries a declared domain error;
/// the client-only code -1 indicates transport loss with an unknown outcome.
#[derive(Debug, Clone, Error, Serialize, Deserialize)]
#[error("{message} ({code})")]
pub struct RpcError {
    pub code: i32,
    pub message: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub data: Value,
}

impl RpcError {
    pub(crate) fn new(code: i32, message: &str) -> Self {
        Self { code, message: message.into(), data: Value::Null }
    }
    pub fn invalid() -> Self {
        Self::new(-32602, "Invalid params")
    }
    pub fn internal() -> Self {
        Self::new(-32603, "Internal error")
    }
    pub fn domain(data: Value) -> Self {
        Self { data, ..Self::new(-32001, "Block rejected the request") }
    }
    pub fn unavailable() -> Self {
        Self::new(-1, "Transport lost; request outcome unknown")
    }

    pub fn runtime(&self) -> RuntimeError {
        match self.code {
            -1 => RuntimeError::TransportLost,
            -32000 => RuntimeError::deserialize(&self.data).unwrap_or(RuntimeError::Unavailable),
            _ => RuntimeError::Unavailable,
        }
    }
}

impl From<RuntimeError> for RpcError {
    fn from(error: RuntimeError) -> Self {
        if matches!(error, RuntimeError::InvalidId | RuntimeError::InvalidKey) {
            return Self::invalid();
        }
        // Local-only variants (including factory diagnostics) are skipped by Serde.
        let data = serde_json::to_value(error).unwrap_or_else(|_| json!(RuntimeError::Unavailable));
        Self { code: -32000, message: data["kind"].as_str().unwrap_or("unavailable").into(), data }
    }
}

/// The v1 operations, shared by dynamic tools, typed clients and the server.
#[derive(Serialize, Deserialize)]
#[serde(tag = "method", content = "params", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum RpcRequest {
    #[serde(rename = "runtime.info")]
    Info {
        #[serde(skip_serializing_if = "Option::is_none")]
        resume_token: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        protocol: Option<u32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        resumable: Option<bool>,
    },
    #[serde(rename = "runtime.describe")]
    Describe {
        #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
        kind: Option<String>,
    },
    #[serde(rename = "block.list")]
    List {},
    #[serde(rename = "block.create")]
    Create {
        #[serde(rename = "type")]
        kind: String,
        version: u32,
        config: Value,
        #[serde(default)]
        lifetime: Lifetime,
    },
    #[serde(rename = "block.ensure")]
    Ensure {
        key: BlockKey,
        #[serde(rename = "type")]
        kind: String,
        version: u32,
        config: Value,
        #[serde(default)]
        lifetime: Lifetime,
    },
    #[serde(rename = "block.inspect")]
    Inspect { block_id: BlockId },
    #[serde(rename = "block.call")]
    Call { block_id: BlockId, method: String, args: Value },
    #[serde(rename = "block.state")]
    State { block_id: BlockId },
    #[serde(rename = "block.close")]
    Close { block_id: BlockId },
    #[serde(rename = "block.subscribe")]
    Subscribe {
        block_id: BlockId,
        kind: SubscriptionKind,
        #[serde(skip_serializing_if = "Option::is_none")]
        event: Option<String>,
    },
    #[serde(rename = "block.unsubscribe")]
    Unsubscribe { subscription_id: String },
    #[serde(rename = "$/cancel_request")]
    Cancel { request_id: Value },
    #[serde(other)]
    Unknown,
}

impl RpcRequest {
    pub fn create(kind: String, version: u32, config: Value, key: Option<BlockKey>, lifetime: Lifetime) -> Self {
        match key {
            Some(key) => Self::Ensure { kind, version, config, key, lifetime },
            None => Self::Create { kind, version, config, lifetime },
        }
    }
}

/// State watches coalesce; event subscriptions preserve order and report lag.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SubscriptionKind {
    State,
    Event,
}

pub(crate) const MAX_OUTBOUND: usize = MAX_FRAME_BYTES * 2;

enum Write {
    Frame(String),
    Barrier(oneshot::Sender<()>),
}

/// One bounded writer for both peers. Count bytes until the sink has flushed,
/// so a pending socket write cannot admit more data than the advertised limit.
#[derive(Clone)]
pub(crate) struct Writer {
    frames: queue::Sender<Write>,
    bytes: watch::Sender<usize>,
}

impl Writer {
    pub(crate) fn new(mut sink: FrameSink) -> (Self, impl Future<Output = Result<(), TransportError>>) {
        let (frames, mut inbox) = queue::channel(64);
        let bytes = watch::Sender::new(0);
        let writer = Self { frames, bytes: bytes.clone() };
        (writer, async move {
            while let Some(write) = inbox.recv().await {
                match write {
                    Write::Frame(frame) => {
                        let len = frame.len();
                        sink.send(frame).await?;
                        bytes.send_modify(|used| *used -= len);
                    }
                    Write::Barrier(done) => {
                        let _ = done.send(());
                    }
                }
            }
            sink.close().await
        })
    }

    fn reserve(&self, len: usize) -> bool {
        self.bytes.send_if_modified(|used| {
            if *used + len > MAX_OUTBOUND {
                return false;
            }
            *used += len;
            true
        })
    }

    fn send(&self, frame: String) -> Result<(), TransportError> {
        let permit = self.frames.try_reserve().map_err(|_| TransportError)?;
        if frame.len() > MAX_FRAME_BYTES || !self.reserve(frame.len()) {
            return Err(TransportError);
        }
        permit.send(Write::Frame(frame));
        Ok(())
    }

    #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
    pub(crate) async fn flush(&self) -> Result<(), TransportError> {
        self.bytes.subscribe().wait_for(|used| *used == 0).await.map(|_| ()).map_err(|_| TransportError)
    }
}
