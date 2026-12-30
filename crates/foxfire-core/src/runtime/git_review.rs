use crate::command::{Reply, RequestId};
use crate::session_core::ViewInput;
#[cfg(feature = "testing")]
use crate::testing::{FakeGit, ReviewTransport};
use clankerdiff_client::transport::StreamTransport;
use clankerdiff_client::{
    ClientError, ClientOptions, ClientSubscription, ConnectionHeader, DiffClient, DiffReviewEvent,
};
use foxfire_remote::Invocation;
use futures::StreamExt;
use futures::future::BoxFuture;
use futures::stream::FuturesUnordered;
use std::process::Stdio;
use tokio::process::{Child, Command};

/// A host-configured review source that takes precedence over the session's default.
#[derive(Debug, Clone)]
pub enum ReviewOverride {
    #[cfg(feature = "testing")]
    InMemory(FakeGit),
    Stdio(Invocation),
    WebSocket {
        url: String,
        headers: Vec<ConnectionHeader>,
    },
    Unavailable(String),
}

/// An open review served by a host-configured endpoint, independently of any ACP agent.
pub struct ReviewConnection {
    client: DiffClient,
    subscription: ClientSubscription,
    requests: FuturesUnordered<BoxFuture<'static, ViewInput>>,
    _child: Option<Child>,
}

impl ReviewConnection {
    pub async fn open(source: ReviewOverride) -> Result<Self, ClientError> {
        match source {
            #[cfg(feature = "testing")]
            ReviewOverride::InMemory(git) => {
                let client = DiffClient::from_messages(ReviewTransport::new(git), ClientOptions::default()).await?;
                Ok(Self::new(client, None))
            }
            ReviewOverride::Stdio(invocation) => Self::launch(invocation).await,
            ReviewOverride::WebSocket { url, headers } => {
                let client = DiffClient::connect_with_headers(&url, ClientOptions::default(), headers).await?;
                Ok(Self::new(client, None))
            }
            ReviewOverride::Unavailable(reason) => Err(ClientError::Transport(reason)),
        }
    }

    async fn launch(Invocation { program, args, dir, env }: Invocation) -> Result<Self, ClientError> {
        let mut child = Command::new(&program)
            .args(&args)
            .envs(&env)
            .current_dir(&dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| ClientError::Transport(format!("failed to start `{program}`: {error}")))?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            unreachable!("both pipes were requested at spawn");
        };
        let client = DiffClient::from_messages(StreamTransport::new(stdout, stdin), ClientOptions::default())
            .await
            .map_err(|error| match error {
                ClientError::Disconnected => {
                    ClientError::Transport(format!("`{program}` exited before serving a diff"))
                }
                error => error,
            })?;
        Ok(Self::new(client, Some(child)))
    }

    fn new(client: DiffClient, child: Option<Child>) -> Self {
        Self { subscription: client.subscribe(), client, requests: FuturesUnordered::new(), _child: child }
    }

    /// Route a review event, returning an immediate reply if one is available.
    pub fn dispatch(&mut self, origin: Option<RequestId>, event: DiffReviewEvent) -> Option<ViewInput> {
        if let DiffReviewEvent::Lookup(lookup) = event {
            let client = self.client.clone();
            self.requests.push(Box::pin(async move {
                ViewInput::Reply(origin, Reply::GitReviewLookup(client.lookup(lookup).await))
            }));
            return None;
        }
        match self.client.dispatch(event) {
            Ok(Some(reply)) => self.requests.push(Box::pin(async move {
                let result = reply.await.unwrap_or(Err(ClientError::Disconnected));
                ViewInput::Reply(origin, Reply::GitReviewAction(result))
            })),
            Ok(None) => (),
            Err(error) => return Some(ViewInput::Reply(origin, Reply::GitReviewAction(Err(error)))),
        }
        None
    }

    /// The next publication or asynchronous reply, or `None` once the endpoint is gone.
    pub async fn next(&mut self) -> Option<ViewInput> {
        tokio::select! {
            Some(reply) = self.requests.next() => Some(reply),
            state = self.subscription.changed() => state.ok().map(ViewInput::GitReview),
        }
    }
}
