#![allow(dead_code, reason = "Each test binary uses only some of these helpers.")]

pub(crate) mod browser;

use agent_client_protocol::v2::schema::{Implementation, SessionId};
use agent_client_protocol::{Client, ConnectTo};
use foxfire_core::connection::{Connection, ConnectionError, Session};
use foxfire_ui::backend::ConnectFailure;
use foxfire_ui::driver::{OpenedSession, drive};
use foxfire_ui::platform::ChatPlatform;
use foxfire_ui::thread::Thread;
use std::cell::RefCell;
use std::path::PathBuf;

pub(crate) struct NoPlatform;

impl ChatPlatform for NoPlatform {
    fn open(&self, _: &str) {}
}

/// Connect to an agent and open either a new or resumed session.
pub(crate) async fn connect(
    agent: impl ConnectTo<Client>,
    resume: Option<SessionId>,
    cwd: PathBuf,
) -> Result<Session, ConnectionError> {
    let connection = Connection::connect_to(Implementation::new("foxfire-test", "1"), agent).await?;
    connection.open(resume, cwd).await
}

/// A thread over one session that is already open. It has nothing to reconnect to.
pub(crate) fn embed(session: Session) -> Thread {
    let session = RefCell::new(Some(session));
    Thread::connect(0, None, None, move |_| {
        let session = session.take();
        drive(|_| async move {
            let session = session.ok_or_else(|| ConnectFailure::Ended("the session was used".to_owned()))?;
            OpenedSession::embed(session).await
        })
    })
}
