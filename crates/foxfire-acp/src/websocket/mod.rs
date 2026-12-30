#[cfg(not(target_arch = "wasm32"))]
mod native;

#[cfg(not(target_arch = "wasm32"))]
pub use native::{ConnectError, HandshakeError, WebSocketError, WebSocketTransport, connect};

use serde::{Deserialize, Deserializer};
use std::collections::BTreeMap;

/// Where an agent's WebSocket is, and the credentials it asks for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Endpoint {
    pub url: String,
    /// Sent by native clients, as a JSON object when deserialized.
    #[serde(default, deserialize_with = "header_pairs")]
    pub headers: Vec<(String, String)>,
    /// Offered by browsers, which cannot set headers. Native clients leave them out, since a server that selects none
    /// of the protocols it is offered fails the handshake.
    #[serde(default)]
    pub subprotocols: Vec<String>,
}

impl Endpoint {
    pub fn new(url: impl Into<String>) -> Self {
        Self { url: url.into(), headers: Vec::new(), subprotocols: Vec::new() }
    }
}

fn header_pairs<'de, T: Deserializer<'de>>(deserializer: T) -> Result<Vec<(String, String)>, T::Error> {
    Ok(BTreeMap::deserialize(deserializer)?.into_iter().collect())
}
