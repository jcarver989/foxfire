mod actor;
mod contract;
mod error;

use std::future::ready;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use crate::runtime::{Fixture, TestResult};
use actor::{Actor, Alternative};
pub(crate) use actor::{Controls, Gate};
pub(crate) use contract::*;
pub(crate) use error::Rejection;
use foxfire_runtime::prelude::*;

impl Controls {
    pub(crate) fn definition(self: &Arc<Self>) -> Definition<Actor> {
        Definition::new(self.factory()).method::<Set>(Actor::set).method::<Read>(Actor::read)
    }
}

impl Actor {
    fn set<'a>(&'a mut self, request: Set, cx: &'a mut Context<Self>) -> BoxFuture<'a, Result<(), Rejection>> {
        Box::pin(ready(self.apply(request.value, request.background, request.reject, cx)))
    }

    fn read<'a>(&'a mut self, request: Read, cx: &'a mut Context<Self>) -> BoxFuture<'a, Result<u32, Rejection>> {
        Box::pin(self.current(request.gated, cx))
    }
}

pub(crate) fn alternative_definition() -> Definition<Alternative> {
    Definition::new(Alternative::factory())
        .method::<Read>(|actor, request, _| Box::pin(ready(actor.current(request.gated))))
        .method::<Set>(|_, _, _| Box::pin(async { panic!("injected actor failure") }))
}

#[tokio::test]
async fn named_and_generic_calls_share_results_without_serialization() -> TestResult {
    let (fixture, counter) = Fixture::builder().counter(17).await?;
    assert_eq!(counter.read(false).await?, 17);
    counter.call(Set::now(23)).await?;
    assert_eq!(counter.call(Read::default()).await?, 23);
    assert!(!SERIALIZED.load(Ordering::SeqCst));
    fixture.shutdown().await
}

#[tokio::test]
async fn incomplete_handwritten_binding_is_rejected_before_admission() -> TestResult {
    let controls = Arc::new(Controls::default());
    let partial = Definition::new(controls.factory()).method::<Set>(Actor::set);
    let result = Runtime::builder().register(partial).build();
    assert!(matches!(result, Err(RuntimeError::InvalidDefinition(_))));
    assert_eq!(controls.factories.load(Ordering::Relaxed), 0);
    Ok(())
}
