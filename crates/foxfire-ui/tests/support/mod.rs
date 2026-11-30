use agent_client_protocol::v2::schema::{Implementation, SessionId};
use foxfire_acp::testing::Channel;
use foxfire_core::connection::{Connection, ConnectionError, Session};

/// Connect to the fake agent and open either a new or resumed session.
pub(crate) async fn open(client: Channel, resume: Option<SessionId>) -> Result<Session, ConnectionError> {
    let connection = Connection::connect_to(Implementation::new("foxfire-test", "1"), client).await?;
    connection.open(resume, "/work".into()).await
}
