use super::FakeGit;
use crate::connection::{Connection, ConnectionError};
pub use crate::runtime::LiveSession;
use crate::runtime::ReviewOverride;
use crate::session_core::SessionCore;
use agent_client_protocol::v2::schema::{Implementation, SessionId};
use foxfire_acp::testing::FakeAgent;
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
        let mut live = Self::connect(FakeAgent::new("reviewing"), git.root(), None).await?;
        live.runtime.set_review_override(Some(ReviewOverride::InMemory(git)));
        Ok(live)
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
