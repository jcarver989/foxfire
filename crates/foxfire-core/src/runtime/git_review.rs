#[cfg(not(target_arch = "wasm32"))]
use super::Task;
#[cfg(not(target_arch = "wasm32"))]
use super::host;
#[cfg(not(target_arch = "wasm32"))]
use crate::command::RequestId;
use crate::command::{CommandResult, GitReviewCommand, Reply, ReviewSource, failed_review};
#[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
use crate::testing::FakeGit;
use clankerdiff_client::ClientError;
#[cfg(not(target_arch = "wasm32"))]
use clankerdiff_client::{ClientSubscription, ConnectionHeader, DiffClient, DiffReviewEvent};
#[cfg(not(target_arch = "wasm32"))]
use foxfire_remote::Invocation;
#[cfg(not(target_arch = "wasm32"))]
use futures::{StreamExt, future::BoxFuture, stream::FuturesUnordered};
use std::future::pending;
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

/// A host-configured review endpoint. Never opens a workspace from a client path.
#[derive(Default)]
pub struct ReviewProvider {
    pub(super) source: Option<ReviewOverride>,
    connection: Connection,
}

#[derive(Default)]
enum Connection {
    #[default]
    Closed,
    #[cfg(not(target_arch = "wasm32"))]
    Opening(BoxFuture<'static, Result<ReviewConnection, ClientError>>),
    #[cfg(not(target_arch = "wasm32"))]
    Open(Box<ReviewConnection>),
}

impl ReviewProvider {
    pub(super) fn close(&mut self) {
        self.connection = Connection::Closed;
    }

    /// Start a configured endpoint independently of any ACP agent.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn open(source: ReviewOverride) -> Self {
        Self { source: None, connection: Connection::Opening(Box::pin(host::open_review(source))) }
    }

    /// Route a review command, returning an immediate reply if one is available.
    pub fn dispatch(&mut self, command: GitReviewCommand) -> Option<CommandResult> {
        match command {
            GitReviewCommand::Close => self.close(),
            GitReviewCommand::Open(source) => {
                self.close();
                match (self.source.clone(), source) {
                    (Some(ReviewOverride::Unavailable(reason)), _) | (None, ReviewSource::Unavailable(reason)) => {
                        return Some(failed(ClientError::Transport(reason)));
                    }
                    (None, ReviewSource::Local(_)) => {
                        return Some(failed(ClientError::Transport("local reviews require a workspace".into())));
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    (Some(source), _) => self.connection = Connection::Opening(Box::pin(host::open_review(source))),
                }
            }
            GitReviewCommand::Event(origin, event) => {
                #[cfg(not(target_arch = "wasm32"))]
                if let Connection::Open(connection) = &mut self.connection {
                    return connection.dispatch(origin, event);
                }
                return Some(CommandResult::Reply(origin, Reply::disconnected_review(event)));
            }
        }
        None
    }

    /// Wait for the next publication or asynchronous command reply.
    pub async fn next(&mut self) -> CommandResult {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Connection::Opening(opening) = &mut self.connection {
                match opening.await {
                    Ok(connection) => self.connection = Connection::Open(Box::new(connection)),
                    Err(error) => {
                        self.close();
                        return failed(error);
                    }
                }
            }
            if let Connection::Open(connection) = &mut self.connection {
                tokio::select! {
                    Some(reply) = connection.requests.next() => return reply,
                    state = connection.subscription.changed() => match state {
                        Ok(state) => return CommandResult::GitReview(state),
                        Err(_) => self.close(),
                    }
                }
            }
        }
        pending().await
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) struct ReviewConnection {
    client: DiffClient,
    subscription: ClientSubscription,
    requests: FuturesUnordered<Task>,
    _child: Option<Child>,
}

#[cfg(not(target_arch = "wasm32"))]
impl ReviewConnection {
    pub(super) fn new(client: DiffClient, child: Option<Child>) -> Self {
        Self { subscription: client.subscribe(), client, requests: FuturesUnordered::new(), _child: child }
    }

    fn dispatch(&mut self, origin: Option<RequestId>, event: DiffReviewEvent) -> Option<CommandResult> {
        if let DiffReviewEvent::Lookup(lookup) = event {
            let client = self.client.clone();
            self.requests.push(Box::pin(async move {
                CommandResult::Reply(origin, Reply::GitReviewLookup(client.lookup(lookup).await))
            }));
            return None;
        }
        match self.client.dispatch(event) {
            Ok(Some(reply)) => self.requests.push(Box::pin(async move {
                let result = reply.await.unwrap_or(Err(ClientError::Disconnected));
                CommandResult::Reply(origin, Reply::GitReviewAction(result))
            })),
            Ok(None) => (),
            Err(error) => return Some(CommandResult::Reply(origin, Reply::GitReviewAction(Err(error)))),
        }
        None
    }
}

fn failed(error: ClientError) -> CommandResult {
    CommandResult::GitReview(failed_review(error))
}
