use super::{AgentFixture, AgentFixtureBuilder, AttachedSession, TestResult};
use agent_client_protocol::v2::schema::PromptRequest;
use foxfire_acp::websocket::Endpoint;
use foxfire_blocks::session::{BlockSession, RuntimeLease};
use foxfire_core::composer::submission::Submission;
use foxfire_core::session_core::ViewInput;
use foxfire_runtime::testing::websocket;
use foxfire_runtime::{RpcServer, Runtime};
use std::time::Duration;
use tokio::sync::watch;

#[tokio::test]
async fn reconnecting_after_a_cut_preserves_the_prompt_without_replaying_it() -> TestResult {
    enum Destination {
        SameAddress,
        NewAddress,
        Restarted,
    }

    let grace = Duration::from_secs(30);
    for (grace, destination) in [
        (grace, Destination::SameAddress),
        (Duration::ZERO, Destination::SameAddress),
        (grace, Destination::NewAddress),
        (grace, Destination::Restarted),
    ] {
        let mut fixture =
            AgentFixtureBuilder::default().agent(|agent, _| agent.hold::<PromptRequest>()).build().await?;
        let mut server = Server::start(&fixture.host, grace).await?;
        let lease = RuntimeLease::default();
        let mut view = server.connect(&lease).await?;
        let draft = Submission::from("hello");
        view.submit(None, draft.clone());
        fixture.send_without_reply(&mut view).await?;
        server.disconnect(view, &lease).await;

        if matches!(destination, Destination::Restarted) {
            fixture.shutdown().await?;
            fixture = AgentFixture::open().await?;
        }
        if !matches!(destination, Destination::SameAddress) {
            server = Server::start(&fixture.host, grace).await?;
        }
        let mut restored = server.connect(&lease).await?;
        if matches!(destination, Destination::Restarted) {
            fixture.assert_restored(&mut restored, None, &draft, "restarted").await;
        } else {
            restored.list_sessions().await;
            fixture.assert_no_prompt();
        }
        fixture.shutdown_view(restored).await?;
    }
    Ok(())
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
        let (config, session) = BlockSession::connect(Endpoint::new(self.url.clone()), lease).await?;
        AttachedSession::new(config, session)
    }

    async fn disconnect(&mut self, mut view: AttachedSession, lease: &RuntimeLease) {
        self.cut.send_replace(());
        while !matches!(view.session.next().await, ViewInput::ConnectionClosed) {}
        lease.remember(view.session.detach());
    }
}
