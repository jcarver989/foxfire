use super::{Phase, Review};
use crate::session::stdio_transport;
#[cfg(feature = "testing")]
use foxfire_core::testing::FakeGit;
use foxfire_remote::Invocation;
use foxfire_review::ClientError;
use foxfire_runtime::{Client, Remote, connect_websocket};
pub use header::{ConnectionHeader, ConnectionHeaderError};
use std::process::Stdio;
use tokio::process::{Child, Command};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

mod header;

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

impl ReviewOverride {
    pub(super) fn open(self) -> Review {
        match self {
            #[cfg(feature = "testing")]
            Self::InMemory(git) => match git.connect() {
                Ok(review) => Review::new(Phase::InMemory(Box::new(review))),
                Err(error) => Review::unavailable(error.into()),
            },
            Self::Unavailable(reason) => Review::unavailable(ClientError::Transport(reason)),
            Self::Stdio(invocation) => Review::new(Phase::Connecting(Box::pin(launch(invocation)))),
            Self::WebSocket { url, headers } => Review::new(Phase::Connecting(Box::pin(websocket(url, headers)))),
        }
    }
}

pub(super) struct ReviewConnection {
    pub(super) client: Client,
    _child: Option<Child>,
}

async fn websocket(url: String, headers: Vec<ConnectionHeader>) -> Result<ReviewConnection, ClientError> {
    let mut request =
        url.into_client_request().map_err(|_| ClientError::Transport("invalid runtime WebSocket URL".into()))?;
    for header in headers {
        request.headers_mut().append(header.name(), header.value().clone());
    }
    let transport = connect_websocket(request).await.map_err(|error| ClientError::Transport(error.to_string()))?;
    let remote = Remote::connect_once(transport).await.map_err(|error| ClientError::Transport(error.to_string()))?;
    Ok(ReviewConnection { client: remote.client(), _child: None })
}

async fn launch(Invocation { program, args, dir, env }: Invocation) -> Result<ReviewConnection, ClientError> {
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
    let remote = Remote::connect_once(stdio_transport(stdout, stdin))
        .await
        .map_err(|error| ClientError::Transport(format!("failed to connect to `{program}`: {error}")))?;
    Ok(ReviewConnection { client: remote.client(), _child: Some(child) })
}
