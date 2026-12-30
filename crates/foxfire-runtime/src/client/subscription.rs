use super::{Block, BlockHandle, Client, ClientSession, Emits, Event, EventType, RuntimeError, StreamError};
use futures::{
    FutureExt, TryStreamExt,
    future::{BoxFuture, Shared},
};
use std::error::Error;
use std::sync::Arc;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

#[cfg(not(target_arch = "wasm32"))]
use std::marker::Send as CallbackSend;
#[cfg(target_arch = "wasm32")]
pub trait CallbackSend {}
#[cfg(target_arch = "wasm32")]
impl<T> CallbackSend for T {}

/// Owns a sequential callback consumer. Dropping the guard stops delivery.
#[must_use = "dropping the subscription cancels delivery"]
pub struct Subscription {
    cancel: CancellationToken,
    task: Shared<BoxFuture<'static, Result<(), StreamError>>>,
}
impl Subscription {
    /// Interrupt any running callback and wait for unsubscribe to complete.
    pub async fn cancel(self) {
        self.cancel.cancel();
        let _ = self.task.await;
    }
    /// Wait for the terminal result without cancelling delivery.
    pub async fn finished(&mut self) -> Result<(), StreamError> {
        self.task.clone().await
    }
}
impl Client {
    /// Subscribe before returning, then run callbacks outside the actor.
    pub async fn on<T, U, V, W, X>(&self, source: &BlockHandle<T>, mut handler: V) -> Result<Subscription, RuntimeError>
    where
        T: Block + Emits<U>,
        U: EventType,
        V: FnMut(Event<U>) -> W + CallbackSend + 'static,
        W: Future<Output = Result<(), X>> + CallbackSend + 'static,
        X: Error + 'static,
    {
        if !self.session.same(&source.session) {
            return Err(RuntimeError::Forbidden);
        }
        let mut events = source.events::<U>().await?;
        let id = *source.id();
        let cancel = CancellationToken::new();
        let stop = cancel.clone();
        let run = async move {
            let consume = async {
                while let Some(event) = events.try_next().await? {
                    if let Err(error) = handler(event).await {
                        tracing::warn!(source=?id,event=U::NAME,%error,"block callback failed");
                    }
                }
                Ok(())
            };
            tokio::select! {
                biased;
                () = stop.cancelled() => events.unsubscribe().await,
                result = consume => result,
            }
        };
        // The receiver owns delivery even on wasm, where spawn_local has no join handle.
        let (mut done, result) = oneshot::channel();
        let worker = async move {
            tokio::select! {
                biased;
                () = done.closed() => (),
                result = run => { let _ = done.send(result); }
            }
        };
        #[cfg(not(target_arch = "wasm32"))]
        tokio::spawn(worker);
        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_futures::spawn_local(worker);
        let task = result.map(|r| r.unwrap_or(Err(StreamError::Failed))).boxed().shared();
        Ok(Subscription { cancel, task })
    }
}

impl ClientSession {
    fn same<T>(&self, other: &ClientSession<T>) -> bool {
        match (self, other) {
            (Self::Local(a, ()), ClientSession::Local(b, _)) => Arc::ptr_eq(a, b),
            (Self::Remote(a), ClientSession::Remote(b)) => Arc::ptr_eq(&a.0, &b.0),
            _ => false,
        }
    }
}
