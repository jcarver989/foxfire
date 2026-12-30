use acp::v2::schema::{
    CloseSessionRequest, ListSessionsRequest, PromptRequest, PromptResponse, ReplayFrom, ReplayFromStart,
    ResumeSessionRequest, ResumeSessionResponse, SessionId, UpdateSessionNotification,
};
use agent_client_protocol::{self as acp, Client, ConnectionTo, Responder};
use foxfire_acp::client::{AcpClient, AcpClientError, AcpEvent};
use foxfire_acp::testing::{FakeAgent, FakeAgentRequests, run_local, running_notification};
use tokio::task::{JoinError, JoinHandle, spawn_local};

#[test]
fn plain_resume_forwards_target_updates_without_collecting_history() -> Result<(), TestError> {
    run_local(async {
        let mut fake = TurnTest::connect().await?;
        let resume = fake.resume("one", false);
        let (request, responder) =
            fake.requests.held::<ResumeSessionRequest>().recv().await.ok_or(TestError::Closed)?;
        assert!(request.replay_from.is_none());
        fake.send(running_notification("one"))?;
        assert!(
            matches!(fake.client.event_rx.recv().await, Some(AcpEvent::SessionUpdate(notification)) if notification.session_id == SessionId::new("one"))
        );
        responder.respond(ResumeSessionResponse::new())?;
        resume.await??;
        fake.client.handle.disconnect().await;
        assert!(matches!(fake.client.event_rx.recv().await, Some(AcpEvent::ConnectionClosed)));
        Ok(())
    })
}

#[test]
fn prompts_and_resumes_do_not_gate_requests() -> Result<(), TestError> {
    run_local(async {
        let mut fake = TurnTest::connect().await?;
        let first = fake.submit("one").await?;
        let second = fake.submit("one").await?;
        fake.client.handle.request(CloseSessionRequest::new("saved")).await?;
        assert_eq!(fake.client.handle.request(ListSessionsRequest::new()).await?.sessions.len(), 0);
        let resume = fake.resume("two", true);
        let (_, responder) = fake.requests.held::<ResumeSessionRequest>().recv().await.ok_or(TestError::Closed)?;
        assert_eq!(fake.client.handle.request(ListSessionsRequest::new()).await?.sessions.len(), 0);
        for replay in [false, true] {
            let other = fake.resume("other", replay);
            let (_, responder) = fake.requests.held::<ResumeSessionRequest>().recv().await.ok_or(TestError::Closed)?;
            responder.respond(ResumeSessionResponse::new())?;
            other.await??;
        }
        responder.respond(ResumeSessionResponse::new())?;
        resume.await??;
        assert!(fake.client.event_rx.try_recv().is_err());
        first.accept().await?;
        second.accept().await?;
        fake.client.handle.disconnect().await;
        Ok(())
    })
}

struct PendingPrompt {
    responder: Responder<PromptResponse>,
    result: JoinHandle<Result<PromptResponse, AcpClientError>>,
}

impl PendingPrompt {
    async fn accept(self) -> Result<(), TestError> {
        self.responder.respond(PromptResponse::new("user-message"))?;
        self.result.await??;
        Ok(())
    }
}

struct TurnTest {
    client: AcpClient,
    connection: ConnectionTo<Client>,
    requests: FakeAgentRequests,
}

impl TurnTest {
    async fn connect() -> Result<Self, TestError> {
        let (agent, mut requests) =
            FakeAgent::default().sessions(vec![]).hold::<PromptRequest>().hold::<ResumeSessionRequest>().capture();
        let client = agent.build().await?;
        Ok(Self { client, connection: requests.connection().await.ok_or(TestError::Closed)?, requests })
    }

    async fn submit(&mut self, session: &str) -> Result<PendingPrompt, TestError> {
        let handle = self.client.handle.clone();
        let request = PromptRequest::new(session.to_owned(), vec![]);
        let result = spawn_local(async move { handle.request(request).await });
        let (_, responder) = self.requests.held::<PromptRequest>().recv().await.ok_or(TestError::Closed)?;
        Ok(PendingPrompt { responder, result })
    }

    fn resume(&self, session: &str, replay: bool) -> JoinHandle<Result<ResumeSessionResponse, AcpClientError>> {
        let handle = self.client.handle.clone();
        let request = ResumeSessionRequest::new(session.to_owned(), "/tmp")
            .replay_from(replay.then(|| ReplayFrom::Start(ReplayFromStart::new())));
        spawn_local(async move { handle.request(request).await })
    }

    fn send(&self, notification: UpdateSessionNotification) -> Result<(), acp::Error> {
        self.connection.send_notification(notification)
    }
}

#[derive(Debug, thiserror::Error)]
enum TestError {
    #[error(transparent)]
    Client(#[from] AcpClientError),
    #[error(transparent)]
    Protocol(#[from] acp::Error),
    #[error(transparent)]
    Join(#[from] JoinError),
    #[error("a channel closed early")]
    Closed,
}
