Typed block contracts, local and remote clients, and a native actor host.
Defaults to `authoring` (the three macros) and `host` (native Tokio actors,
including `client`). For browser contracts and typed calls, disable defaults
and enable `authoring,client`. For handwritten contracts alone, use no features.
`websocket` adds the native WebSocket transport. In-process calls bypass
JSON serialization and the transport entirely.

Declare methods without receivers or scheduling details. Implement them on
an actor, using the same argument names and an optional trailing context.
Across modules, pass the full contract path to `#[block_impl]` so it can
find the sibling handler trait and request module.

```
# #[cfg(all(feature = "authoring", feature = "host", not(target_arch = "wasm32")))]
# mod example {
use foxfire_runtime::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error, Serialize, Deserialize, JsonSchema)]
#[error("counter overflow")]
pub struct Overflow;

#[block(name = "example.counter", version = 1, config = u32, state = u32)]
pub trait Counter {
    /// Increase the count and return its new value.
    fn add(amount: u32) -> Result<u32, Overflow>;
}

struct Actor(u32);
impl Instance for Actor {
    type Contract = Counter;
    fn initial_state(&self) -> u32 { self.0 }
}

#[block_impl(Counter)]
impl Actor {
    fn add(&mut self, amount: u32, cx: &mut Context<Self>) -> Result<u32, Overflow> {
        let next = cx.state().checked_add(amount).ok_or(Overflow)?;
        *cx.state_mut() = next;
        Ok(next)
    }
}

pub async fn run() -> Result<(), CallError<Overflow>> {
    let factory = Factory::new(|initial| async move { Ok(Actor(initial)) });
    let host = Runtime::builder().register(Counter::bind(factory)).build()?;
    let counter = host.client().create::<Counter>(1).await?;
    let mut watch = counter.watch().await?;
    assert_eq!(counter.add(2).await?, 3);
    let snapshot = watch.changed().await.map_err(|_| RuntimeError::Closed)?;
    assert_eq!(snapshot.state, 3);
    host.shutdown().await?;
    Ok(())
}
# }
# #[cfg(all(feature = "authoring", feature = "host", not(target_arch = "wasm32")))]
# #[tokio::main(flavor = "current_thread")]
# async fn main() -> Result<(), foxfire_runtime::CallError<example::Overflow>> { example::run().await }
# #[cfg(not(all(feature = "authoring", feature = "host", not(target_arch = "wasm32"))))]
# fn main() {}
```

Handles share their client's session. Runtime-owned instances survive that
session. For local clients, session-owned instances close when the last
client or handle drops.

## Remote sessions

On native and browser targets, `Remote::connect` takes a `FrameTransport` and an optional
resume token. It completes the `runtime.info` handshake before returning.
For one-shot automation, `Remote::connect_once(link)` requests `resumable: false`.
It receives no resume secret and releases the session on disconnect.
Use `remote.client()` for the same typed calls, watches and events as above,
or `remote.request()` and `remote.subscribe()` for catalog-driven tools.

```rust,no_run
# #[cfg(all(feature = "websocket", not(target_arch = "wasm32")))]
# async fn example() -> Result<(), foxfire_runtime::RpcError> {
use foxfire_runtime::{Remote, RpcError, connect_websocket};
let link = connect_websocket("ws://127.0.0.1:7777/blocks/v1")
    .await.map_err(|_| RpcError::unavailable())?;
let remote = Remote::connect(link, None).await?;
let catalog = remote.client().describe().await?;
# Ok(())
# }
```

`connect_websocket` also accepts a prepared WebSocket handshake request for
proxy-specific headers or subprotocols. Browser clients can offer protocols
through the standard `WebSocket` constructor. The proxy handles negotiation.

An embedding host creates one `RpcServer::new(&runtime, grace)` and shares it
across connections. Authenticate **before** calling `serve`, supply a stable
principal and explicit grants, and publish policy changes over the watch
channel. The server does not authenticate arbitrary frames. Use an encrypted
channel outside a trusted local boundary.

Disconnect cancels pending calls and ends subscriptions. To reclaim private
instances before `grace_ms`, connect to the same endpoint with the secret from
`remote.info().resume_token`. Check the runtime ID, replace the secret with the
rotated value and reattach and subscribe again. Never log tokens. An expired
session needs an explicit fresh connection. Transport loss (`RuntimeError::TransportLost`, RPC client code
`-1`) does not tell you whether a mutation committed; do not blindly retry it.
