use foxfire_runtime::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::error::Rejection;

/// A value was assigned, including repeated assignments
#[derive(BlockEvent, Clone, Serialize, Deserialize, JsonSchema)]
#[event(name = "test.counter.changed")]
pub(crate) struct Changed {
    pub(crate) value: u32,
}

/// A counter with a gated reader
#[block(name = "test.counter", version = 1, config = u32, state = u32, events(Changed))]
pub(crate) trait Counter {
    /// Set the counter now or in a private completion
    fn set(value: u32, background: bool, reject: bool) -> Result<(), Rejection>;

    /// Read the current counter
    fn read(gated: bool) -> Result<u32, Rejection>;
}

pub(crate) async fn write_and_read(handle: &BlockHandle<Counter>, value: u32) -> Result<u32, CallError<Rejection>> {
    handle.set(value, false, false).await?;
    handle.call(counter_api::Read { gated: false }).await
}
