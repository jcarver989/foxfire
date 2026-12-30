use foxfire_runtime::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize, Serializer};
use std::sync::atomic::{AtomicBool, Ordering};

use super::error::Rejection;

pub(crate) struct Counter;

impl Block for Counter {
    const NAME: &'static str = "test.counter";
    const VERSION: u32 = 1;
    type Config = u32;
    type State = u32;

    fn api() -> Api<Self> {
        Api::new("A counter with a gated reader")
            .method::<Set>("Set the counter now or in a private completion")
            .method::<Read>("Read the current counter")
            .event::<Changed>()
    }
}

/// A value was assigned, including repeated assignments
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub(crate) struct Changed {
    pub(crate) value: u32,
}

impl EventType for Changed {
    const NAME: &'static str = "test.counter.changed";
    const DESCRIPTION: &'static str = "A value was assigned, including repeated assignments";
}

impl Emits<Changed> for Counter {}

#[derive(Clone, Copy, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Set {
    pub(crate) value: u32,
    pub(crate) background: bool,
    pub(crate) reject: bool,
}

impl Method for Set {
    type Block = Counter;
    type Output = ();
    type Error = Rejection;
    const NAME: &'static str = "set";
}

#[derive(Clone, Copy, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Read {
    #[serde(serialize_with = "record_serialization")]
    #[schemars(with = "bool")]
    pub(crate) gated: bool,
}

pub(crate) static SERIALIZED: AtomicBool = AtomicBool::new(false);

#[expect(clippy::trivially_copy_pass_by_ref, reason = "Serde requires a borrowed field")]
fn record_serialization<T: Serializer>(value: &bool, serializer: T) -> Result<T::Ok, T::Error> {
    SERIALIZED.store(true, Ordering::SeqCst);
    serializer.serialize_bool(*value)
}

impl Method for Read {
    type Block = Counter;
    type Output = u32;
    type Error = Rejection;
    const NAME: &'static str = "read";
}

pub(crate) trait CounterExt {
    async fn read(&self, gated: bool) -> Result<u32, CallError<Rejection>>;
}
impl CounterExt for BlockHandle<Counter> {
    async fn read(&self, gated: bool) -> Result<u32, CallError<Rejection>> {
        self.call(Read { gated }).await
    }
}
