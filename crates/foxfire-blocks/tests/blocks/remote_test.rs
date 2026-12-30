use super::agent_test::{AgentFixture, AgentFixtureBuilder};
use super::{AttachedSession, TestError, TestResult};
use agent_client_protocol::v2::schema::PromptRequest;
use foxfire_acp::websocket::Endpoint;
use foxfire_blocks::session::{BlockSession, RuntimeLease};
use foxfire_core::command::Reply;
use foxfire_core::composer::submission::Submission;
use foxfire_core::session_core::{SessionView, ViewInput};
use foxfire_runtime::testing::websocket;
use foxfire_runtime::{RpcServer, Runtime};
use std::time::Duration;
use tokio::sync::watch;

#[tokio::test]
async fn a_prompt_cut_off_by_its_connection_reaches_the_agent_once() -> TestResult {
    for (grace, moves) in [(Duration::from_secs(30), false), (Duration::ZERO, false), (Duration::from_secs(30), true)] {
        let mut fixture = unanswering().await?;
        let mut server = Server::start(&fixture.host, grace).await?;
        let lease = RuntimeLease::default();
        let mut view = server.connect(&lease).await?;
        view.core.submit(None, "hello".into());
        view.dispatch();
        // Send the request without reading its reply.
        while let Some(input) = view.session.try_next() {
            view.core.on_input(input);
        }
        fixture.prompt().await?;
        server.disconnect(view, &lease).await;
        if moves {
            server = Server::start(&fixture.host, grace).await?;
        }
        let mut restored = server.connect(&lease).await?;
        restored.list_sessions().await;
        assert!(fixture.requests.received::<PromptRequest>().try_recv().is_err(), "{grace:?}, moves: {moves}");
        fixture.shutdown_view(restored).await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_prompt_cut_off_by_a_restart_is_given_back_at_the_new_address() -> TestResult {
    let mut first = unanswering().await?;
    let mut server = Server::start(&first.host, Duration::from_secs(30)).await?;
    let lease = RuntimeLease::default();
    let mut view = server.connect(&lease).await?;
    view.core.submit(None, "hello".into());
    view.dispatch();
    while let Some(input) = view.session.try_next() {
        view.core.on_input(input);
    }
    first.prompt().await?;
    server.disconnect(view, &lease).await;
    first.shutdown().await?;

    let mut second = AgentFixture::open().await?;
    let server = Server::start(&second.host, Duration::from_secs(30)).await?;
    let mut moved = server.connect(&lease).await?;
    let restored = moved.session.next().await;
    assert!(
        matches!(restored, ViewInput::Reply(None, Reply::SubmissionRestored(draft)) if draft == Submission::from("hello"))
    );
    assert!(matches!(moved.session.next().await, ViewInput::Failed(_)));
    moved.list_sessions().await;
    assert!(second.requests.received::<PromptRequest>().try_recv().is_err());
    second.shutdown_view(moved).await
}

/// An agent that never says whether it takes a prompt, so that no view learns it before being cut off.
async fn unanswering() -> TestResult<AgentFixture> {
    AgentFixtureBuilder::default().agent(|agent, _| agent.hold::<PromptRequest>()).build().await
}

/// Serves a runtime at an address of its own, one connection at a time.
struct Server {
    url: String,
    cut: watch::Sender<()>,
}

impl Server {
    async fn start(host: &Runtime, grace: Duration) -> TestResult<Self> {
        let server = RpcServer::new(host, grace);
        let (listener, url) = websocket::bind().await?;
        let (cut, mut cuts) = watch::channel(());
        tokio::spawn(async move {
            while let Ok(transport) = websocket::accept(&listener).await {
                tokio::select! {
                    result = cuts.changed() => if result.is_err() { return },
                    () = websocket::serve(&server, transport) => (),
                }
            }
        });
        Ok(Self { url, cut })
    }

    async fn connect(&self, lease: &RuntimeLease) -> TestResult<AttachedSession> {
        let (config, mut session) = BlockSession::connect(Endpoint::new(self.url.clone()), lease).await?;
        let mut core = SessionView::new(config);
        core.on_input(session.try_next().ok_or(TestError::Ended)?);
        Ok(AttachedSession { session, core })
    }

    async fn disconnect(&mut self, mut view: AttachedSession, lease: &RuntimeLease) {
        self.cut.send_replace(());
        while !matches!(view.session.next().await, ViewInput::ConnectionClosed) {}
        lease.remember(view.session.detach());
    }
}
