use super::{Block, BlockHandle, Client, Emits, Event, EventType, RuntimeError, StreamError};
use futures::StreamExt;
use std::error::Error;
use std::sync::Arc;
use tokio_util::task::AbortOnDropHandle;
use uuid::Uuid;

/// Owns a sequential callback consumer. Dropping the guard stops delivery.
#[must_use = "dropping the subscription cancels delivery"]
pub struct Subscription {
    task: AbortOnDropHandle<Result<(), StreamError>>,
    result: Option<Result<(), StreamError>>,
}
impl Subscription {
    pub async fn cancel(mut self) {
        self.task.abort();
        let _ = self.finished().await;
    }
    pub async fn finished(&mut self) -> Result<(), StreamError> {
        if let Some(result) = self.result {
            return result;
        }
        let result = (&mut self.task).await.unwrap_or(Err(StreamError::Failed));
        self.result = Some(result);
        result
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
        if !Arc::ptr_eq(&self.session, &source.client.session) {
            return Err(RuntimeError::Forbidden);
        }
        let mut events = source.events::<U>().await?;
        let subscription = Uuid::new_v4();
        let id = *source.id();
        let task = tokio::spawn(async move {
            while let Some(event) = events.next().await {
                if let Err(error) = handler(event?).await {
                    tracing::warn!(source=?id,event=U::NAME,%subscription,%error,"block callback failed");
                }
            }
            Ok(())
        });
        Ok(Subscription { task: AbortOnDropHandle::new(task), result: None })
    }
}
