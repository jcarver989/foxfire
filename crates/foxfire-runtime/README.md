Typed block contracts, clients and a native, in-process host.
Defaults to `authoring` (the three macros) and `host` (native Tokio actors,
including `client`). For browser contracts and typed calls, disable defaults
and enable `authoring,client`. For handwritten contracts alone, use no features.
`websocket` reserves the client feature for a future transport; calls here
are in-process and never serialize their arguments.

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
session; session-owned instances close when the last client or handle drops.
