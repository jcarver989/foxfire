use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use foxfire_runtime::prelude::*;
use tokio::sync::Notify;

use super::{Changed, Counter, Rejection, Set};

impl Set {
    pub(crate) fn now(value: u32) -> Self {
        Self { value, background: false, reject: false }
    }

    pub(crate) fn later(value: u32) -> Self {
        Self { value, background: true, reject: false }
    }
}

#[derive(Default)]
pub(crate) struct Gate {
    pub(crate) entered: Notify,
    pub(crate) release: Notify,
}

impl Gate {
    pub(crate) async fn pause(&self) {
        self.entered.notify_one();
        self.release.notified().await;
    }
}

#[derive(Default)]
pub(crate) struct Controls {
    pub(crate) factories: AtomicUsize,
    pub(crate) hold_factory: AtomicBool,
    pub(crate) fail_next: AtomicBool,
    pub(crate) panic_next: AtomicBool,
    pub(crate) opening: Gate,
    pub(crate) read: Gate,
    pub(crate) cancelled: Notify,
    pub(crate) tasks_started: AtomicUsize,
    pub(crate) task: Gate,
    pub(crate) tasks_dropped: AtomicUsize,
}

impl Controls {
    pub(super) fn factory(self: &Arc<Self>) -> Factory<Actor> {
        let controls = self.clone();
        Factory::new(move |initial| {
            assert!(!controls.panic_next.swap(false, Ordering::Relaxed), "injected factory panic");
            let controls = controls.clone();
            async move {
                controls.factories.fetch_add(1, Ordering::Relaxed);
                if controls.hold_factory.swap(false, Ordering::Relaxed) {
                    controls.opening.pause().await;
                }
                if controls.fail_next.swap(false, Ordering::Relaxed) {
                    return Err(RuntimeError::Factory("injected failure".into()));
                }
                Ok(Actor { initial, controls })
            }
        })
    }
}

pub(crate) struct Actor {
    initial: u32,
    controls: Arc<Controls>,
}

impl Instance for Actor {
    type Contract = Counter;

    fn initial_state(&self) -> u32 {
        self.initial
    }
}

impl Actor {
    fn assign(_actor: &mut Self, value: u32, cx: &mut Context<Self>) {
        *cx.state_mut() = value;
        cx.emit(Changed { value });
    }

    pub(super) fn apply(
        &mut self,
        value: u32,
        background: bool,
        reject: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), Rejection> {
        if background {
            let controls = self.controls.clone();
            cx.spawn(
                async move {
                    let _guard = TaskGuard(controls.clone());
                    controls.tasks_started.fetch_add(1, Ordering::Relaxed);
                    controls.task.pause().await;
                    value
                },
                Self::assign,
            )
            .map_err(|_| Rejection::Full)?;
        }
        if !background || reject {
            Self::assign(self, value, cx);
        }
        if reject { Err(Rejection::Rejected) } else { Ok(()) }
    }

    pub(super) async fn current(&self, gated: bool, cx: &mut Context<Self>) -> Result<u32, Rejection> {
        if gated {
            let read = &self.controls.read;
            if cx.cancellation().run_until_cancelled(read.pause()).await.is_none() {
                self.controls.cancelled.notify_one();
                read.release.notified().await;
            }
        }
        Ok(*cx.state())
    }
}

pub(crate) struct Alternative(u32);

impl Alternative {
    pub(super) fn factory() -> Factory<Self> {
        Factory::new(|initial| async move { Ok(Self(initial)) })
    }

    pub(super) fn current(&self, gated: bool) -> Result<u32, Rejection> {
        if gated { Err(Rejection::Rejected) } else { Ok(self.0) }
    }
}

impl Instance for Alternative {
    type Contract = Counter;

    fn initial_state(&self) -> u32 {
        self.0
    }
}

struct TaskGuard(Arc<Controls>);

impl Drop for TaskGuard {
    fn drop(&mut self) {
        self.0.tasks_dropped.fetch_add(1, Ordering::Relaxed);
    }
}
