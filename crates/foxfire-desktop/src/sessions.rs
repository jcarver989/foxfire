use crate::agents::AgentProfile;
use crate::target::{AgentConnector, ConnectError};
use agent_client_protocol::v2::schema::{SessionId, SessionInfo};
use foxfire_core::connection::Connection;
use futures::stream::{FuturesUnordered, StreamExt};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SessionKey(String);

pub trait SessionSource: Send + Sync + 'static {
    fn list<'a>(&'a self, agent: &'a AgentProfile) -> ListFuture<'a>;
}

pub type ListFuture<'a> = Pin<Box<dyn Future<Output = Result<Vec<SessionInfo>, ConnectError>> + Send + 'a>>;

pub struct AcpSessions {
    requests: mpsc::UnboundedSender<Request>,
}

type Reply = oneshot::Sender<Result<Vec<SessionInfo>, ConnectError>>;

struct Request {
    agent: AgentProfile,
    reply: Reply,
}

impl SessionKey {
    pub fn new(agent: &str, id: &SessionId) -> Self {
        Self(format!("{agent}:{}", id.0))
    }

    /// The name of the agent that saved the session.
    pub fn agent(&self) -> &str {
        self.0.split_once(':').map_or(self.0.as_str(), |(agent, _)| agent)
    }
}

impl fmt::Display for SessionKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AcpSessions {
    pub fn new(connector: Arc<AgentConnector>) -> Self {
        let (requests, receiver) = mpsc::unbounded_channel();
        tokio::spawn(cache(connector, receiver));
        Self { requests }
    }
}

impl SessionSource for AcpSessions {
    fn list<'a>(&'a self, agent: &'a AgentProfile) -> ListFuture<'a> {
        Box::pin(async move {
            let (reply, result) = oneshot::channel();
            self.requests.send(Request { agent: agent.clone(), reply }).map_err(|_| ConnectError::CacheStopped)?;
            result.await.map_err(|_| ConnectError::CacheStopped)?
        })
    }
}

async fn cache(connector: Arc<AgentConnector>, mut requests: mpsc::UnboundedReceiver<Request>) {
    let mut connections = Vec::<(AgentProfile, Connection)>::new();
    let mut listings = FuturesUnordered::new();
    loop {
        tokio::select! {
            request = requests.recv() => {
                let Some(Request { agent, reply }) = request else { return };
                let connection = connections.iter().position(|(profile, _)| *profile == agent)
                    .map(|index| connections.swap_remove(index).1);
                listings.push(list(connector.clone(), agent, connection, reply));
            }
            Some((agent, reply, result)) = listings.next() => {
                let _ = reply.send(result.map(|(connection, sessions)| {
                    connections.retain(|(profile, _)| profile.name != agent.name || profile.workspace != agent.workspace);
                    connections.push((agent, connection));
                    sessions
                }));
            }
        }
    }
}

async fn list(
    connector: Arc<AgentConnector>,
    agent: AgentProfile,
    connection: Option<Connection>,
    reply: Reply,
) -> (AgentProfile, Reply, Result<(Connection, Vec<SessionInfo>), ConnectError>) {
    let result = async {
        if let Some(connection) = connection
            && let Ok(sessions) = connection.list_sessions(&agent.workspace).await
        {
            return Ok((connection, sessions));
        }
        let connection = connector.connect_agent(&agent).await?;
        let sessions = connection.list_sessions(&agent.workspace).await?;
        Ok((connection, sessions))
    }
    .await;
    (agent, reply, result)
}
