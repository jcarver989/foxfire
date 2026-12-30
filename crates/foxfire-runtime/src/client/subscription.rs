use super::{Block, BlockHandle, Client, ClientSession, Emits, Event, EventType, RuntimeError, StreamError};
use futures::{
    FutureExt, TryStreamExt,
    future::{BoxFuture, Shared},
};
use std::error::Error;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use tokio_util::task::AbortOnDropHandle;
use uuid::Uuid;

/// Owns a sequential callback consumer. Dropping the guard stops delivery.
#[must_use = "dropping the subscription cancels delivery"]
pub struct Subscription {
    cancel: CancellationToken,
    task: Shared<BoxFuture<'static, Result<(), StreamError>>>,
}
impl Subscription {
    pub async fn cancel(self) {
        self.cancel.cancel();
        let _ = self.task.await;
    }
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
        V: FnMut(Event<U>) -> W + Send + 'static,
        W: Future<Output = Result<(), X>> + Send + 'static,
        X: Error + 'static,
    {
        if !self.session.same(&source.session) {
            return Err(RuntimeError::Forbidden);
        }
        let mut events = source.events::<U>().await?;
        let subscription = Uuid::new_v4();
        let id = *source.id();
        let cancel = CancellationToken::new();
        let stop = cancel.clone();
        let task = tokio::spawn(async move {
            let consume = async {
                while let Some(event) = events.try_next().await? {
                    if let Err(error) = handler(event).await {
                        tracing::warn!(source=?id,event=U::NAME,%subscription,%error,"block callback failed");
                    }
                }
                Ok(())
            };
            if let Some(result) = stop.run_until_cancelled(consume).await {
                return result;
            }
            events.unsubscribe().await
        });
        let task = AbortOnDropHandle::new(task).map(|r| r.unwrap_or(Err(StreamError::Failed))).boxed().shared();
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
