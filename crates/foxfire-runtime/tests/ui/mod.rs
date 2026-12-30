use foxfire_runtime::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error, Serialize, Deserialize, JsonSchema)]
#[error("rejected")]
pub struct Rejected;

#[derive(BlockEvent, Clone, Serialize, Deserialize, JsonSchema)]
#[event(name = "test.changed")]
pub struct Changed;

#[block(name = "test.counter", version = 1, config = (), state = u32)]
pub trait Counter {
    #[method(name = "write")]
    fn set(value: u32) -> Result<(), Rejected>;
}

#[block(name = "test.other", version = 1, config = (), state = u32, events(Changed))]
pub trait Other {
    fn reset() -> Result<(), Rejected>;
}

struct Actor;

impl Instance for Actor {
    type Contract = Counter;

    fn initial_state(&self) -> u32 {
        0
    }
}

#[block_impl(Counter)]
impl Actor {
    fn set(&mut self, value: u32, cx: &mut Context<Self>) -> Result<(), Rejected> {
        *cx.state_mut() = value;
        Ok(())
    }
}

async fn client(counter: BlockHandle<Counter>, other: BlockHandle<Other>) {
    let _ = counter.set(1).await;
    let _ = other.call(other_api::Reset {}).await;
    let _ = other.events::<Changed>().await;
}
