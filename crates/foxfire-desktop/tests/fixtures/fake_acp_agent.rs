use agent_client_protocol::ByteStreams;
use agent_client_protocol::v2::schema::NewSessionResponse;
use foxfire_acp::testing::FakeAgent;
use std::fs::File;
use std::future::pending;
use tokio::io::{stdin, stdout};
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};

/// Held for as long as the agent runs, so a test sees it start and stop.
const LOCK_FILE: &str = "agent.lock";

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let lock = File::create(LOCK_FILE).expect("create the lock file in the working directory");
    lock.lock().expect("lock the lock file");
    let agent = FakeAgent::default().new_session_response(NewSessionResponse::new("local-session"));
    let stdio = ByteStreams::new(stdout().compat_write(), stdin().compat());
    let _ = agent.agent().connect_to(stdio).await;
    pending::<()>().await;
    drop(lock);
}
