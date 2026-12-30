use super::{FakeGit, git_diff_agent};
use crate::connection::{Connection, ConnectionError};
pub use crate::runtime::LiveSession;
use crate::session_core::SessionCore;
use agent_client_protocol::v2::schema::{Implementation, SessionId};
use foxfire_acp::testing::{Channel, FakeAgent};
use std::future::Future;
use std::path::PathBuf;

impl LiveSession {
    pub fn connect(
        agent: FakeAgent,
        working_dir: impl Into<PathBuf>,
        session_id: Option<SessionId>,
    ) -> impl Future<Output = Result<Self, ConnectionError>> {
        let (transport, working_dir) = (agent.serve(), working_dir.into());
        async move {
            let connection = Connection::connect_to(Implementation::new("foxfire-test", "1"), transport).await?;
            Ok(Self::start(connection.open(session_id, working_dir).await?))
        }
    }

    pub async fn reviewing(git: FakeGit) -> Result<Self, ConnectionError> {
        let (agent_end, client_end) = Channel::duplex();
        tokio::task::spawn_local(git_diff_agent(FakeAgent::new("reviewing"), git).connect_to(agent_end));
        let connection = Connection::connect_to(Implementation::new("foxfire-test", "1"), client_end).await?;
        Ok(Self::start(connection.open(None, "/repo".into()).await?))
    }

    pub async fn run_until(&mut self, done: impl Fn(&SessionCore) -> bool) {
        loop {
            self.dispatch();
            if done(&self.core) {
                return;
            }
            let input = self.runtime.next().await;
            self.receive(input);
        }
    }
}
