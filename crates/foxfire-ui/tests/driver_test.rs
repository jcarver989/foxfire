#[cfg(not(target_arch = "wasm32"))]
use agent_client_protocol::v2::schema::Implementation;
use agent_client_protocol::v2::schema::SessionId;
use foxfire_acp::client::AcpEvent;
#[cfg(not(target_arch = "wasm32"))]
use foxfire_acp::testing::texts;
use foxfire_acp::testing::{Channel, FakeAgent, run_local};
use foxfire_acp::websocket::Endpoint;
use foxfire_blocks::{diff::Diff, workspace};
use foxfire_core::command::{Command, CommandResult, GitReviewCommand, ReviewSource};
#[cfg(not(target_arch = "wasm32"))]
use foxfire_core::connection::Connection;
use foxfire_core::session_core::Input;
#[cfg(not(target_arch = "wasm32"))]
use foxfire_core::session_core::SessionCore;
use foxfire_core::testing::TestWorkspace;
use foxfire_runtime::{Block, BlockId, Client, FrameTransport, Grants, RpcServer, RuntimeError};
use foxfire_ui::backend::{ConnectFailure, SessionEvent, SessionLink};
use foxfire_ui::driver::{OpenedSession, drive};
use foxfire_ui::driver::{RuntimeLease, open_runtime};
use rouge::reactive::{Runtime, set_tokio};
use std::future::pending;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::runtime::Handle;
use tokio::sync::oneshot::{self, error::RecvError};
use tokio::sync::{mpsc, watch};
use tokio::task::{JoinError, JoinHandle, spawn_local};
use tokio_tungstenite::accept_async;

mod support;
use support::open;

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_embedded_link_replays_its_initial_projection_before_opening_review() -> Result<(), TestError> {
    driven(async {
        let cwd = std::env::current_dir()?;
        let (client, agent) = fake_agent(FakeAgent::new(SESSION).replay_message(SESSION, "before reconnect"));
        let mut link = drive(|_| async move {
            let connection = Connection::connect_to(Implementation::new("foxfire-test", "1"), client).await?;
            OpenedSession::embed(connection.open(Some(SESSION.into()), cwd).await?).await
        });
        let SessionEvent::Connected(config, replay) = next(&mut link).await? else {
            return Err(TestError::NotConnected);
        };
        assert_eq!(config.session_id, SessionId::new(SESSION));
        assert!(matches!(replay.first(), Some(Input::Projection(_))));
        let mut core = SessionCore::new(*config);
        for input in replay {
            core.on_input(input);
        }
        assert_eq!(texts(core.conversation()), ["before reconnect"]);
        assert!(matches!(next(&mut link).await?, SessionEvent::OpenReview));
        agent.abort();
        while !matches!(next(&mut link).await?, SessionEvent::Input(Input::Event(AcpEvent::ConnectionClosed))) {}
        assert!(link.events.recv().await.is_none());
        Ok(())
    })
}

#[test]
fn a_session_is_handed_over_before_its_review_is_found() -> Result<(), TestError> {
    driven(async {
        let (found, review) = oneshot::channel();
        let (mut link, _agent) = LinkBuilder::default().review(review).open();

        assert_eq!(connected(&mut link).await?, SessionId::new(SESSION));
        while let Ok(event) = link.events.try_recv() {
            assert!(matches!(event, SessionEvent::Input(_)));
        }

        let _ = found.send(());
        loop {
            match next(&mut link).await? {
                SessionEvent::OpenReview => break,
                SessionEvent::Input(_) => (),
                _ => return Err(TestError::NotConnected),
            }
        }
        Ok(())
    })
}

#[test]
fn an_instance_is_reported_even_if_its_session_fails_to_open() -> Result<(), TestError> {
    driven(async {
        let failure = ConnectFailure::Unauthenticated("sign in".to_owned());
        let (mut link, _agent) = LinkBuilder::default().launching("vm-1").failing(failure.clone()).open();

        assert!(matches!(next(&mut link).await?, SessionEvent::Launched(id) if id == "vm-1"));
        assert!(matches!(next(&mut link).await?, SessionEvent::ConnectFailed(reason) if reason == failure));
        assert!(link.events.recv().await.is_none());
        Ok(())
    })
}

#[test]
fn a_link_ends_when_its_agent_disconnects() -> Result<(), TestError> {
    driven(async {
        let (mut link, agent) = LinkBuilder::default().open();
        connected(&mut link).await?;

        agent.abort();

        while !matches!(next(&mut link).await?, SessionEvent::Input(Input::Event(AcpEvent::ConnectionClosed))) {}
        assert!(link.events.recv().await.is_none());
        Ok(())
    })
}

#[test]
fn dropping_a_link_disconnects_its_agent() -> Result<(), TestError> {
    driven(async {
        let (mut link, agent) = LinkBuilder::default().open();
        connected(&mut link).await?;

        drop(link);

        agent.await?;
        Ok(())
    })
}

#[test]
fn dropping_a_link_abandons_a_session_that_is_still_opening() -> Result<(), TestError> {
    driven(async {
        let (opening, abandoned) = oneshot::channel::<()>();
        let link = drive(|_| async move {
            let _opening = opening;
            pending().await
        });

        drop(link);

        assert!(abandoned.await.is_err());
        Ok(())
    })
}

#[test]
fn reconnect_reuses_private_review_until_lease_expiry() -> Result<(), TestError> {
    driven(async {
        for grace in [Duration::from_secs(30), Duration::ZERO] {
            let repo = TestWorkspace::new().git_init().file("a", "before\n");
            repo.commit("initial");
            repo.write("a", "after\n");
            let host = workspace::builder(repo.root()).await?.build()?;
            workspace::ensure(&host.client()).await?;
            let server = RpcServer::new(&host, grace);
            let listener = TcpListener::bind("127.0.0.1:0").await?;
            let endpoint = Endpoint::new(format!("ws://{}/blocks/v1", listener.local_addr()?));
            let lease = RuntimeLease::default();
            let (disconnect, mut cuts) = mpsc::channel(1);
            let serving = tokio::spawn(async move {
                let (_authority, grants) = watch::channel(Grants::all());
                while let Ok((stream, _)) = listener.accept().await {
                    let Ok(socket) = accept_async(stream).await else { break };
                    tokio::select! {
                        _ = cuts.recv() => (),
                        () = server.serve(FrameTransport::from_websocket(socket), "workspace".into(), grants.clone()) => (),
                    }
                }
            });
            let open = || drive(|_| open_runtime(endpoint.clone(), lease.clone()));
            let mut link = open();
            let original = review_id(&mut link, host.client()).await?;
            for _ in 0..2 {
                disconnect.send(()).await.map_err(|_| TestError::LinkEnded)?;
                while link.events.recv().await.is_some() {}
                link = open();
                let current = review_id(&mut link, host.client()).await?;
                assert_eq!(current == original, !grace.is_zero());
            }
            drop(link);
            serving.abort();
            host.shutdown().await?;
        }
        Ok(())
    })
}

async fn review_id(link: &mut SessionLink, host: Client) -> Result<BlockId, TestError> {
    connected(link).await?;
    loop {
        match next(link).await? {
            SessionEvent::OpenReview => link
                .commands
                .send(Command::GitReview(GitReviewCommand::Open(ReviewSource::Unavailable(
                    "no external review".into(),
                ))))
                .map_err(|_| TestError::LinkEnded)?,
            SessionEvent::Input(Input::Result(CommandResult::GitReview(state))) if state.snapshot.is_some() => break,
            _ => (),
        }
    }
    let mut ids = host.list().await?.into_iter().filter(|block| block.kind == Diff::NAME);
    let id = ids.next().ok_or(TestError::NotConnected)?.id;
    assert!(ids.next().is_none());
    Ok(id)
}

#[derive(Debug, thiserror::Error)]
enum TestError {
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    #[error("the link ended early")]
    LinkEnded,
    #[error("expected a connected session")]
    NotConnected,
    #[error(transparent)]
    Agent(#[from] JoinError),
    #[error(transparent)]
    Workspace(#[from] std::io::Error),
}

const SESSION: &str = "live";

#[derive(Default)]
struct LinkBuilder {
    instance: Option<String>,
    failure: Option<ConnectFailure>,
    review: Option<oneshot::Receiver<()>>,
}

impl LinkBuilder {
    fn launching(mut self, instance: &str) -> Self {
        self.instance = Some(instance.to_owned());
        self
    }

    fn failing(mut self, failure: ConnectFailure) -> Self {
        self.failure = Some(failure);
        self
    }

    /// Finds nowhere else to review the session, once it is told to.
    fn review(mut self, found: oneshot::Receiver<()>) -> Self {
        self.review = Some(found);
        self
    }

    /// A link to a fake agent, and the task the agent runs in.
    fn open(self) -> (SessionLink, JoinHandle<()>) {
        let Self { instance, failure, review } = self;
        let (client_end, agent) = fake_agent(FakeAgent::new(SESSION));
        let link = drive(|launches| async move {
            if let Some(instance) = instance {
                launches.launched(instance);
            }
            if let Some(failure) = failure {
                return Err(failure);
            }
            let opened = OpenedSession::embed(open(client_end, None).await?).await?;
            Ok(match review {
                Some(found) => opened.reviewed_at(async move {
                    let _: Result<(), RecvError> = found.await;
                    None
                }),
                None => opened,
            })
        });
        (link, agent)
    }
}

fn driven<T>(test: impl Future<Output = T>) -> T {
    run_local(async {
        let _entered = Runtime::new().enter();
        set_tokio(Handle::current());
        test.await
    })
}

async fn next(link: &mut SessionLink) -> Result<SessionEvent, TestError> {
    link.events.recv().await.ok_or(TestError::LinkEnded)
}

async fn connected(link: &mut SessionLink) -> Result<SessionId, TestError> {
    match next(link).await? {
        SessionEvent::Connected(config, _) => Ok(config.session_id),
        _ => Err(TestError::NotConnected),
    }
}

/// Start a real ACP fake agent and retain its task so tests can stop or await it.
fn fake_agent(agent: FakeAgent) -> (Channel, JoinHandle<()>) {
    let (agent_end, client_end) = Channel::duplex();
    let task = spawn_local(async move {
        let _ = agent.agent().connect_to(agent_end).await;
    });
    (client_end, task)
}
