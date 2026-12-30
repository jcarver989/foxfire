#[path = "actor.rs"]
mod actor;
mod error;
#[path = "generated.rs"]
mod generated;

use std::sync::Arc;

use crate::runtime::{Fixture, TestResult};
use actor::{Actor, Alternative};
pub(crate) use actor::{Controls, Gate};
pub(crate) use error::Rejection;
use foxfire_runtime::prelude::*;
pub(crate) use generated::counter_api::{Read, Set};
pub(crate) use generated::{Changed, Counter, CounterExt};

impl Controls {
    pub(crate) fn definition(self: &Arc<Self>) -> Definition<Actor> {
        Counter::bind(self.factory())
    }
}

#[block_impl(generated::Counter)]
impl Actor {
    fn set(&mut self, value: u32, background: bool, reject: bool, cx: &mut Context<Self>) -> Result<(), Rejection> {
        self.apply(value, background, reject, cx)
    }

    async fn read(&self, gated: bool, cx: &mut Context<Self>) -> Result<u32, Rejection> {
        self.current(gated, cx).await
    }
}

#[tokio::test]
async fn generated_named_calls_match_generic_dispatch() -> TestResult {
    let (fixture, counter) = Fixture::builder().counter(1).await?;
    assert_eq!(counter.read(false).await?, 1);
    assert_eq!(generated::write_and_read(&counter, 2).await?, 2);
    assert!(matches!(counter.set(3, false, true).await, Err(CallError::Domain(Rejection::Rejected))));
    assert_eq!(counter.read(false).await?, 2);
    fixture.shutdown().await
}

pub(crate) fn alternative_definition() -> Definition<Alternative> {
    Counter::bind(Alternative::factory())
}

#[block_impl(generated::Counter)]
impl Alternative {
    fn read(&self, gated: bool) -> Result<u32, Rejection> {
        self.current(gated)
    }

    fn set(&mut self, value: u32, background: bool, reject: bool) -> Result<(), Rejection> {
        panic!("injected actor failure for {}: {value}, {background}, {reject}", self.initial_state())
    }
}
