use super::agent::Requests;
#[cfg(not(target_arch = "wasm32"))]
use super::host;
use crate::command::{CommandResult, GitReviewCommand, Reply, RequestId, ReviewSource};
#[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
use crate::testing::FakeGit;
use clankerdiff_client::{ClientError, ClientState, ConnectionState, DiffReviewEvent, LookupReply};
#[cfg(not(target_arch = "wasm32"))]
use clankerdiff_client::{ClientSubscription, ConnectionHeader, DiffClient};
#[cfg(not(target_arch = "wasm32"))]
use foxfire_remote::Invocation;
#[cfg(not(target_arch = "wasm32"))]
use std::future::Future;
#[cfg(not(target_arch = "wasm32"))]
use std::pin::Pin;
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use tokio::process::Child;

/// A host-configured review source that takes precedence over the session's default.
#[derive(Debug, Clone)]
pub enum ReviewOverride {
    #[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
    InMemory(FakeGit),
    #[cfg(not(target_arch = "wasm32"))]
    Stdio(Invocation),
    #[cfg(not(target_arch = "wasm32"))]
    WebSocket {
        url: String,
        headers: Vec<ConnectionHeader>,
    },
    Unavailable(String),
}

pub(super) struct GitReviewRuntime {
    review: Review,
    source_override: Option<ReviewOverride>,
}

enum Review {
    Closed,
    #[cfg(not(target_arch = "wasm32"))]
    Opening(Opening),
    #[cfg(not(target_arch = "wasm32"))]
    Open(Box<ReviewConnection>),
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) type Opening = Pin<Box<dyn Future<Output = Result<ReviewConnection, ClientError>> + Send>>;

#[cfg(not(target_arch = "wasm32"))]
pub(super) struct ReviewConnection {
    client: DiffClient,
    subscription: ClientSubscription,
    _child: Option<Child>,
}

impl GitReviewRuntime {
    pub(super) fn new() -> Self {
        Self { review: Review::Closed, source_override: None }
    }

    pub(super) fn set_review_override(&mut self, source: Option<ReviewOverride>) {
        self.source_override = source;
    }

    pub(super) fn dispatch(&mut self, command: GitReviewCommand, requests: &mut Requests) -> Option<CommandResult> {
        match command {
            GitReviewCommand::Open(source) => self.open(source),
            GitReviewCommand::Event(origin, event) => self.on_event(origin, event, requests),
            GitReviewCommand::Close => {
                self.close();
                None
            }
        }
    }

    pub(super) async fn changed(&mut self) -> Option<Arc<ClientState>> {
        #[cfg(target_arch = "wasm32")]
        return std::future::pending().await;

        #[cfg(not(target_arch = "wasm32"))]
        loop {
            match &mut self.review {
                Review::Closed => return std::future::pending().await,
                Review::Opening(opening) => match opening.as_mut().await {
                    Ok(connection) => self.review = Review::Open(Box::new(connection)),
                    Err(error) => {
                        self.review = Review::Closed;
                        return Some(failed(error));
                    }
                },
                Review::Open(connection) => return connection.subscription.changed().await.ok(),
            }
        }
    }

    pub(super) fn close(&mut self) {
        self.review = Review::Closed;
    }

    fn open(&mut self, source: ReviewSource) -> Option<CommandResult> {
        self.close();
        let reason = match (self.source_override.clone(), source) {
            (Some(ReviewOverride::Unavailable(reason)), _) | (None, ReviewSource::Unavailable(reason)) => reason,
            (None, ReviewSource::Local(_)) => "local reviews require a workspace".into(),
            #[cfg(not(target_arch = "wasm32"))]
            (Some(source), _) => {
                self.review = Review::Opening(host::open_review(source));
                return None;
            }
        };
        Some(CommandResult::GitReview(failed(ClientError::Transport(reason))))
    }

    fn on_event(
        &mut self,
        origin: Option<RequestId>,
        event: DiffReviewEvent,
        #[cfg_attr(target_arch = "wasm32", expect(unused_variables))] requests: &mut Requests,
    ) -> Option<CommandResult> {
        match (&self.review, event) {
            #[cfg(not(target_arch = "wasm32"))]
            (Review::Open(connection), DiffReviewEvent::Lookup(lookup)) => {
                let client = connection.client.clone();
                requests.push(Box::pin(async move {
                    CommandResult::Reply(origin, Reply::GitReviewLookup(client.lookup(lookup).await))
                }));
                None
            }
            #[cfg(not(target_arch = "wasm32"))]
            (Review::Open(connection), event) => match connection.client.dispatch(event) {
                Ok(Some(reply)) => {
                    requests.push(Box::pin(async move {
                        let result = reply.await.unwrap_or(Err(ClientError::Disconnected));
                        CommandResult::Reply(origin, Reply::GitReviewAction(result))
                    }));
                    None
                }
                Ok(None) => None,
                Err(error) => Some(CommandResult::Reply(origin, Reply::GitReviewAction(Err(error)))),
            },
            (_, DiffReviewEvent::Lookup(lookup)) => {
                let reply = LookupReply::new(lookup, Err(ClientError::Disconnected.to_string()));
                Some(CommandResult::Reply(origin, Reply::GitReviewLookup(reply)))
            }
            (_, _) => Some(CommandResult::Reply(origin, Reply::GitReviewAction(Err(ClientError::Disconnected)))),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl ReviewConnection {
    pub(super) fn new(client: DiffClient, child: Option<Child>) -> Self {
        Self { subscription: client.subscribe(), client, _child: child }
    }
}

fn failed(error: ClientError) -> Arc<ClientState> {
    Arc::new(ClientState { connection: ConnectionState::Failed(error), ..ClientState::default() })
}
