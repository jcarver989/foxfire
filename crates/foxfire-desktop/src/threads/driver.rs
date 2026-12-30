use crate::target::{AgentConnector, SessionTarget};
use foxfire_core::runtime::ReviewOverride;
use foxfire_ui::backend::{Opening, SessionLink};
use foxfire_ui::driver::{OpenedSession, RuntimeLease, drive, open_runtime};
use std::sync::Arc;
use std::time::Instant;
use tracing::{Span, field};

pub(super) fn open(
    thread: usize,
    connector: Arc<AgentConnector>,
    mut target: SessionTarget,
    opening: Opening,
    lease: RuntimeLease,
) -> SessionLink {
    let span = tracing::debug_span!(target: "foxfire_startup", "thread_startup", thread, agent = target.label(), instance = field::Empty);
    if let Some(instance) = target.instance() {
        span.record("instance", instance);
    }
    let _entered = span.entered();
    drive(|launches| async move {
        let started = Instant::now();
        if let Some(launched) = connector.launch(&target).await? {
            Span::current().record("instance", launched.as_str());
            tracing::debug!(target: "foxfire_startup", elapsed_ms = started.elapsed().as_millis(), "Launch command finished");
            target.set_instance(launched.clone());
            launches.launched(launched);
        }
        if let Some(endpoint) = connector.runtime_endpoint(&target).await? {
            return open_runtime(endpoint, lease).await;
        }
        let session = connector.connect(&target, opening).await?;
        let opened = OpenedSession::embed(session).await?;
        Ok(opened.reviewed_at(async move {
            let source = connector.review_override(&target).await;
            source.unwrap_or_else(|error| Some(ReviewOverride::Unavailable(error.to_string())))
        }))
    })
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;
    use crate::agents::{AgentConfig, AgentProfile, AgentTransport, EndpointSource};
    use crate::target::ProcessTransport;
    use clankerdiff_client::ConnectionState;
    use foxfire_acp::testing::FakeAgent;
    use foxfire_acp::websocket::{Endpoint, WebSocketTransport};
    use foxfire_core::command::{Command, CommandResult, GitReviewCommand, ReviewSource};
    use foxfire_core::session_core::Input;
    use foxfire_core::testing::TestWorkspace;
    use foxfire_remote::testing::FakeRemotes;
    use foxfire_ui::backend::SessionEvent;
    use rouge::reactive::{Runtime, set_tokio};
    use tokio::net::TcpListener;
    use tokio::runtime::Handle;
    use tokio_tungstenite::accept_async;

    #[tokio::test]
    async fn a_websocket_agent_reviews_the_local_repository() -> Result<(), std::io::Error> {
        let _entered = Runtime::new().enter();
        set_tokio(Handle::current());
        let repo = TestWorkspace::new().git_init().file("changed.rs", "fn changed() {}\n");
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let endpoint = Endpoint::new(format!("ws://{}", listener.local_addr()?));
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await?;
            let socket = accept_async(stream).await.map_err(std::io::Error::other)?;
            let _ = Box::pin(FakeAgent::new("local").agent().connect_to(WebSocketTransport::new(socket))).await;
            Ok::<_, std::io::Error>(())
        });
        let cwd = repo.root().to_owned();
        let agent = AgentProfile {
            name: "agent".into(),
            workspace: cwd.clone(),
            config: AgentConfig { transport: AgentTransport::WebSocket(EndpointSource::Fixed(endpoint)), diff: None },
        };
        let connector = Arc::new(AgentConnector::new(Arc::new(FakeRemotes::default()), Arc::new(ProcessTransport)));
        let mut link =
            open(0, connector, SessionTarget::agent(cwd.clone(), agent), Opening::default(), RuntimeLease::default());
        while let Some(event) = link.events.recv().await {
            match event {
                SessionEvent::OpenReview => {
                    let command = GitReviewCommand::Open(ReviewSource::Local(cwd.clone()));
                    link.commands.send(Command::GitReview(command)).map_err(std::io::Error::other)?;
                }
                SessionEvent::Input(Input::Result(CommandResult::GitReview(state))) => {
                    if let ConnectionState::Failed(error) = &state.connection {
                        return Err(std::io::Error::other(error.to_string()));
                    }
                    if state.snapshot.is_some() {
                        return Ok(());
                    }
                }
                SessionEvent::ConnectFailed(error) => return Err(std::io::Error::other(format!("{error:?}"))),
                _ => (),
            }
        }
        Err(std::io::Error::other("link ended before review"))
    }
}
