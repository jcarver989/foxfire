//! One connection owns its outstanding operations and subscriptions. Dropping a
//! request stream propagates cancellation through the existing actor guard.
mod dispatch;

use futures::{FutureExt, StreamExt, stream::BoxStream};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::sync::watch;
use tokio_stream::StreamMap;
use uuid::Uuid;

use super::{MAX_OUTBOUND, Writer};
use crate::client::{Host, Request};
use crate::host::Lease;
use crate::{
    EndReason, FrameTransport, MAX_FRAME_BYTES, PROTOCOL_VERSION, RpcError, RpcRequest, Runtime, RuntimeError,
    RuntimeInfo, TransportError,
};
pub(crate) use dispatch::WireSubscription;
pub use dispatch::{Access, Grants};
use dispatch::{Dispatch, Response};

const MAX_PENDING: usize = 64;
const MAX_SUBSCRIPTIONS: usize = 128;

/// Shares the host registry's session authority across connections.
#[derive(Clone)]
pub struct RpcServer {
    host: Arc<Host>,
    grace: Duration,
}
impl RpcServer {
    /// The server allocates a distinct host session per handshake.
    pub fn new(runtime: &Runtime, grace: Duration) -> Self {
        Self { host: runtime.host.clone(), grace }
    }

    /// Serve a peer admitted by the deployment. Publish grant changes to revoke access.
    pub async fn serve(&self, transport: FrameTransport, principal: String, grants: watch::Receiver<Grants>) {
        let FrameTransport { mut incoming, outgoing } = transport;
        let (writer, send) = Writer::new(outgoing);
        let mut peer = Peer { writer, lease: None, grants, work: StreamMap::new(), subscriptions: StreamMap::new() };
        let receive = async {
            loop {
                tokio::select! {
                    frame = incoming.next() => {
                        let Some(frame) = frame else { return Ok(()) };
                        let frame = frame?;
                        if frame.len() > MAX_FRAME_BYTES { return Err(TransportError); }
                        match parse(&frame) {
                            Ok((id, request)) => peer.receive(self, &principal, id, decode(request)).await?,
                            Err(error) => peer.reply(&Value::Null, Err(error))?,
                        }
                    }
                    Some((id, result)) = peer.work.next() => {
                        peer.work.remove(&id);
                        let result = result.and_then(|response| peer.install(response));
                        peer.reply(&id, result)?;
                    }
                    // Keep snapshots coalescing at the source until the writer has
                    // flushed earlier frames, including the subscription reply.
                    Some((id, item)) = async {
                        peer.writer.flush().await.ok()?;
                        peer.subscriptions.next().await
                    }, if !peer.subscriptions.is_empty() => peer.notify(id, item)?,
                }
            }
        };
        tokio::select! { _ = send => (), _ = receive => () }
    }
}

type Pending = BoxStream<'static, Result<Response, RpcError>>;
type Updates = BoxStream<'static, Result<Value, EndReason>>;
struct Peer {
    writer: Writer,
    lease: Option<Lease>,
    grants: watch::Receiver<Grants>,
    work: StreamMap<Value, Pending>,
    subscriptions: StreamMap<String, Updates>,
}

fn parse(frame: &str) -> Result<(Option<Value>, Value), RpcError> {
    let mut value: Value = serde_json::from_str(frame).map_err(|_| RpcError::new(-32700, "Parse error"))?;
    let invalid = || RpcError::new(-32600, "Invalid Request");
    let object = value.as_object_mut().ok_or_else(invalid)?;
    let id = object.remove("id");
    if object.remove("jsonrpc").as_ref() != Some(&json!("2.0"))
        || !object.get("method").is_some_and(Value::is_string)
        || id.as_ref().is_some_and(|v| !(v.is_string() || v.is_i64() || v.is_u64() || v.is_null()))
        || object.keys().any(|key| !matches!(key.as_str(), "method" | "params"))
    {
        return Err(invalid());
    }
    object.entry("params").or_insert_with(|| json!({}));
    Ok((id, value))
}

fn decode(value: Value) -> Result<RpcRequest, RpcError> {
    let params = &value["params"];
    if !params.is_object()
        || ["event", "resumeToken", "protocol", "resumable"]
            .iter()
            .any(|key| params.get(*key).is_some_and(Value::is_null))
    {
        return Err(RpcError::invalid());
    }
    let method = value["method"].clone();
    serde_json::from_value(value).map_err(|_| {
        // Probe just the tag so an unknown method is distinct from invalid arguments.
        if matches!(serde_json::from_value(json!({"method":method})), Ok(RpcRequest::Unknown)) {
            RpcError::new(-32601, "Method not found")
        } else {
            RpcError::invalid()
        }
    })
}

impl Peer {
    fn reply(&self, id: &Value, result: Result<Value, RpcError>) -> Result<(), TransportError> {
        let message = match result {
            Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
            Err(error) => json!({"jsonrpc":"2.0","id":id,"error":error}),
        };
        self.writer.send(message.to_string())
    }

    async fn hello(
        &mut self,
        server: &RpcServer,
        principal: &str,
        token: Option<String>,
        protocol: Option<u32>,
        resumable: bool,
    ) -> Result<Value, RpcError> {
        if self.lease.is_some() || (!resumable && token.is_some()) {
            return Err(RpcError::invalid());
        }
        if let Some(actual) = protocol
            && actual != PROTOCOL_VERSION
        {
            return Err(RuntimeError::UnsupportedVersion { expected: PROTOCOL_VERSION, actual }.into());
        }
        let host = &server.host;
        let grace = resumable.then_some(server.grace);
        let lease =
            self.lease.insert(host.request(|reply| Request::Claim(principal.into(), token, grace, reply)).await?);
        Ok(json!(RuntimeInfo {
            protocol: PROTOCOL_VERSION,
            runtime_id: host.id,
            session_id: lease.client.id(),
            resume_token: lease.token.clone(),
            grace_ms: u64::try_from(grace.unwrap_or_default().as_millis()).unwrap_or(u64::MAX),
            limits: json!({"frameBytes":MAX_FRAME_BYTES,"outboundBytes":MAX_OUTBOUND,"requests":MAX_PENDING,
                "subscriptions":MAX_SUBSCRIPTIONS,"instances":host.limits.instances,"sessions":host.limits.sessions,
                "mailbox":host.limits.mailbox,"subscriptionsPerInstance":host.limits.subscriptions,
                "eventBuffer":host.limits.event_buffer,"tasks":host.limits.tasks}),
        }))
    }

    async fn receive(
        &mut self,
        server: &RpcServer,
        principal: &str,
        id: Option<Value>,
        request: Result<RpcRequest, RpcError>,
    ) -> Result<(), TransportError> {
        let Some(id) = id else {
            if let Ok(RpcRequest::Cancel { request_id }) = request
                && self.work.remove(&request_id).is_some()
            {
                self.reply(&request_id, Err(RuntimeError::Cancelled.into()))?;
            }
            return Ok(());
        };
        if self.work.contains_key(&id) {
            return self.reply(&Value::Null, Err(RpcError::new(-32600, "Duplicate request ID")));
        }
        let result = match request {
            Err(error) => Err(error),
            Ok(RpcRequest::Info { resume_token, protocol, resumable }) => {
                self.hello(server, principal, resume_token, protocol, resumable.unwrap_or(true)).await
            }
            _ if self.lease.is_none() => Err(RuntimeError::Forbidden.into()),
            Ok(RpcRequest::Unsubscribe { subscription_id }) => {
                self.subscriptions.remove(&subscription_id);
                Ok(Value::Null)
            }
            _ if self.work.len() >= MAX_PENDING => Err(RuntimeError::Busy.into()),
            Ok(req) => {
                let dispatch = Dispatch {
                    client: self.lease.as_ref().ok_or(TransportError)?.client.clone(),
                    policy: self.grants.clone(),
                };
                self.work.insert(id, dispatch.run(req).into_stream().boxed());
                return Ok(());
            }
        };
        self.reply(&id, result)
    }

    fn install(&mut self, response: Response) -> Result<Value, RpcError> {
        match response {
            Response::Value(value) => Ok(value),
            Response::Subscribe(mut source) => {
                if self.subscriptions.len() >= MAX_SUBSCRIPTIONS {
                    return Err(RuntimeError::LimitExceeded.into());
                }
                let id = Uuid::new_v4().simple().to_string();
                source.initial["subscriptionId"] = json!(id);
                self.subscriptions.insert(id, source.stream);
                Ok(source.initial)
            }
        }
    }

    fn notify(&mut self, id: String, item: Result<Value, EndReason>) -> Result<(), TransportError> {
        let (method, mut params) = match item {
            Ok(value) if value.get("event").is_some() => ("block.event", value),
            Ok(value) => ("block.changed", value),
            Err(reason) => {
                self.subscriptions.remove(&id);
                ("block.ended", json!({"reason":reason.as_str()}))
            }
        };
        params["subscriptionId"] = id.into();
        self.writer.send(json!({"jsonrpc":"2.0","method":method,"params":params}).to_string())
    }
}
