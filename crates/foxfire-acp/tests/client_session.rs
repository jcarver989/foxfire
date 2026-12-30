use acp::v2::schema::{AgentCapabilities, CompactionStatus, LoginAuthRequest};
use agent_client_protocol::schema::{MaybeUndefined, ProtocolVersion};
use agent_client_protocol::v2::schema::{
    CancelSessionNotification, CloseSessionRequest, ContentBlock, ContentChunk, Implementation, ListSessionsRequest,
    NewSessionRequest, NewSessionResponse, PromptRequest, PromptResponse, ReplayFrom, ReplayFromStart,
    ResumeSessionRequest, SessionId, SessionInfo, SessionUpdate, SetSessionConfigOptionRequest,
    SetSessionConfigOptionResponse, StopReason, TextContent, UpdateSessionNotification,
};
use agent_client_protocol::{self as acp, Channel, Client, ConnectTo};
use foxfire_acp::aether::{PromptSearchParams, SessionPreviewParams};
use foxfire_acp::client::{AcpClient, AcpClientError, AcpEvent, connect_acp_client, replay_complete};
use foxfire_acp::testing::{FakeAgent, run_local};
use std::path::PathBuf;
use tokio::sync::mpsc::error::TryRecvError;
use tokio::task::spawn_local;

#[test]
fn cancel_reaches_the_agent_while_a_config_response_is_outstanding() -> Result<(), TestError> {
    run_local(async {
        let (agent, mut requests) = FakeAgent::default()
            .new_session_response(NewSessionResponse::new("sess-1"))
            .hold::<SetSessionConfigOptionRequest>()
            .hold::<PromptRequest>()
            .capture();
        let client = agent.build().await?;

        let created = client.handle.request(NewSessionRequest::new(PathBuf::from("/tmp"))).await?;

        let session_id = created.session_id;
        let prompt_task_handle = client.handle.clone();
        let prompt_session_id = session_id.clone();
        spawn_local(async move {
            let _ = prompt_task_handle
                .request(PromptRequest::new(prompt_session_id, vec![ContentBlock::Text(TextContent::new("hi"))]))
                .await;
        });
        let (_, prompt_responder) = requests.held::<PromptRequest>().recv().await.ok_or(TestError::Closed)?;
        let config_handle = client.handle.clone();
        let config_session_id = session_id.clone();
        spawn_local(async move {
            let _ = config_handle.request(SetSessionConfigOptionRequest::new(config_session_id, "mode", "Plan")).await;
        });
        let (_, config_responder) =
            requests.held::<SetSessionConfigOptionRequest>().recv().await.ok_or(TestError::Closed)?;
        client.handle.notify(CancelSessionNotification::new(session_id))?;

        assert_eq!(
            requests.received::<CancelSessionNotification>().recv().await.ok_or(TestError::Closed)?.session_id,
            SessionId::new("sess-1")
        );
        drop((prompt_responder, config_responder));
        client.handle.disconnect().await;
        Ok(())
    })
}

#[test]
fn prompt_completion_follows_session_updates_on_the_event_stream() -> Result<(), TestError> {
    run_local(async {
        let (agent, mut requests) = FakeAgent::default().hold::<PromptRequest>().capture();
        let mut client = agent.build().await?;
        let cx = requests.connection().await.ok_or(TestError::Closed)?;
        let prompt = client.handle.request(PromptRequest::new("session", vec![ContentBlock::from("hello")]));
        let (request, responder) = requests.held::<PromptRequest>().recv().await.ok_or(TestError::Closed)?;
        cx.send_notification(UpdateSessionNotification::new(
            request.session_id.clone(),
            SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::from("final answer"), "answer")),
        ))?;
        cx.send_notification(foxfire_acp::testing::idle_notification(request.session_id, Some(StopReason::EndTurn)))?;
        responder.respond(PromptResponse::new("user-message"))?;
        prompt.await?;

        assert!(matches!(client.event_rx.recv().await, Some(AcpEvent::SessionUpdate(_))));
        assert!(matches!(client.event_rx.recv().await, Some(AcpEvent::SessionUpdate(notification))
                if notification.update == foxfire_acp::testing::idle_notification("session", Some(StopReason::EndTurn)).update));
        client.handle.disconnect().await;
        assert!(matches!(client.event_rx.recv().await, Some(AcpEvent::ConnectionClosed)));
        Ok(())
    })
}

#[test]
fn new_session_preserves_startup_updates_before_live_updates() -> Result<(), TestError> {
    run_local(async {
        let agent = FakeAgent::default().sessions(vec![]).agent().on_receive_request(
            async |_: NewSessionRequest, responder, cx| {
                cx.send_notification(message("old", "stale"))?;
                cx.send_notification(message("created", "startup"))?;
                responder.respond(NewSessionResponse::new("created"))?;
                cx.send_notification(message("created", "live"))
            },
            acp::on_receive_request!(),
        );
        let mut client = connect_test_agent(agent).await?;
        client.handle.request(NewSessionRequest::new("/tmp")).await?;
        client.handle.request(ListSessionsRequest::new()).await?;
        let mut updates = Vec::new();
        while let Ok(event) = client.event_rx.try_recv() {
            if let AcpEvent::SessionUpdate(notification) = event {
                updates.push(*notification);
            }
        }
        assert_eq!(updates, vec![message("old", "stale"), message("created", "startup"), message("created", "live")]);
        client.handle.disconnect().await;
        Ok(())
    })
}

#[test]
fn replay_updates_precede_the_resume_response() -> Result<(), TestError> {
    run_local(async {
        let mut client = foxfire_acp::testing::FakeAgent::default()
            .replay_message("saved", "snapshot")
            .compaction("saved", "compaction", CompactionStatus::Completed)
            .live_message("saved", "live")
            .build()
            .await?;

        client.handle.request(ResumeSessionRequest::new("saved", "/remote")).await?;
        assert!(client.event_rx.try_recv().is_err(), "plain resume must request no history");
        client
            .handle
            .request(
                ResumeSessionRequest::new("saved", "/remote").replay_from(ReplayFrom::Start(ReplayFromStart::new())),
            )
            .await?;

        let replay = [client.event_rx.try_recv()?, client.event_rx.try_recv()?, client.event_rx.try_recv()?];
        let [AcpEvent::SessionUpdate(notification), AcpEvent::SessionUpdate(compaction), AcpEvent::SessionUpdate(idle)] =
            replay.as_slice()
        else {
            return Err(TestError::Unexpected("expected message followed by compaction in replay"));
        };
        assert_eq!(notification.as_ref(), &message("saved", "snapshot"));
        assert!(matches!(&compaction.update, SessionUpdate::CompactionUpdate(update)
                if update.status == MaybeUndefined::Value(CompactionStatus::Completed)));
        assert_eq!(idle.as_ref(), &foxfire_acp::testing::idle_notification("saved", None));
        let AcpEvent::SessionUpdate(marker) = client.event_rx.try_recv()? else {
            return Err(TestError::Unexpected("expected the replay to end with its marker"));
        };
        assert_eq!(marker.as_ref(), &replay_complete("saved"));
        let Some(AcpEvent::SessionUpdate(notification)) = client.event_rx.recv().await else {
            return Err(TestError::Unexpected("expected live update after snapshot"));
        };
        assert_eq!(notification.session_id, SessionId::new("saved"));
        assert_eq!(notification.update, message("saved", "live").update);
        Ok(())
    })
}

#[test]
fn initialized_client_manages_typed_sessions_and_streams_replay() -> Result<(), TestError> {
    run_local(async {
        let agent_builder = foxfire_acp::testing::FakeAgent::default()
            .aether()
            .agent_info(Implementation::new("Typed Fake", "1.0"))
            .replay_message("other", "unrelated")
            .replay_message("listed", "replayed")
            .new_session_response(NewSessionResponse::new("created"))
            .sessions(vec![SessionInfo::new("listed", "/tmp/project")])
            .session_preview(foxfire_acp::testing::session_preview("listed", "/tmp/project"))
            .agent();
        let mut client = connect_test_agent(agent_builder).await?;
        assert_eq!(client.agent_name(), "Typed Fake");
        assert_eq!(client.initialize_response.info.name, "Typed Fake");

        let created = client.handle.request(NewSessionRequest::new("/tmp/project")).await?;
        assert_eq!(created.session_id, SessionId::new("created"));
        assert!(client.event_rx.try_recv().is_err());

        let listed = client.handle.request(ListSessionsRequest::new()).await?;
        assert_eq!(listed.sessions.len(), 1);
        assert_eq!(listed.sessions[0].session_id, SessionId::new("listed"));

        client
            .handle
            .request(
                ResumeSessionRequest::new("listed", "/tmp/project")
                    .replay_from(ReplayFrom::Start(ReplayFromStart::new())),
            )
            .await?;
        for id in ["other", "listed", "listed"] {
            assert!(
                matches!(client.event_rx.try_recv()?, AcpEvent::SessionUpdate(notification) if notification.session_id == SessionId::new(id))
            );
        }

        client.handle.request(ResumeSessionRequest::new("listed", "/tmp/project")).await?;
        let search = client.handle.request(PromptSearchParams { query: "hello".to_string(), limit: Some(10) }).await?;
        assert_eq!(search.query, "hello");
        let preview = client.handle.request(SessionPreviewParams { session_id: "listed".to_string() }).await?;
        assert_eq!(preview.session_id, "listed");
        client.handle.request(CloseSessionRequest::new("listed")).await?;
        Ok(())
    })
}

#[test]
fn initialization_without_capabilities_exposes_none() -> Result<(), TestError> {
    run_local(async {
        let client = foxfire_acp::testing::FakeAgent::default().build().await?;
        assert!(client.prompt_capabilities().is_none());
        assert!(client.session_capabilities().is_none());
        client.handle.disconnect().await;
        Ok(())
    })
}

#[test]
fn v2_initialization_accessors_expose_agent_metadata() -> Result<(), TestError> {
    use acp::v2::schema::{PromptCapabilities, SessionCapabilities};
    run_local(async {
        let client = foxfire_acp::testing::FakeAgent::default()
            .agent_info(Implementation::new("agent", "1").title("Display Name"))
            .capabilities(
                AgentCapabilities::new().session(SessionCapabilities::new().prompt(PromptCapabilities::new())),
            )
            .build()
            .await?;
        assert_eq!(client.initialize_response.protocol_version, ProtocolVersion::V2);
        assert_eq!(client.agent_name(), "Display Name");
        assert!(client.prompt_capabilities().is_some());
        assert!(client.session_capabilities().is_some());
        assert_eq!(client.auth_methods(), []);
        client.handle.disconnect().await;
        Ok(())
    })
}

#[test]
fn login_accepts_supported_methods_and_rejects_unknown_methods() -> Result<(), TestError> {
    run_local(async {
        let client = foxfire_acp::testing::FakeAgent::default().login_method("login").build().await?;
        assert!(client.handle.request(LoginAuthRequest::new("unknown")).await.is_err());
        client.handle.request(LoginAuthRequest::new("login")).await?;
        client.handle.disconnect().await;
        Ok(())
    })
}

#[test]
fn permission_waits_for_the_clients_choice() -> Result<(), TestError> {
    use acp::v2::schema::{
        PermissionOption, PermissionOptionKind, RequestPermissionOutcome, RequestPermissionRequest,
        RequestPermissionResponse, SelectedPermissionOutcome,
    };

    run_local(async {
        let (agent, mut requests) = FakeAgent::default().capture();
        let mut client = agent.build().await?;
        let connection = requests.connection().await.ok_or(TestError::Closed)?;
        let options = vec![
            PermissionOption::new("allow", "Allow once", PermissionOptionKind::AllowOnce),
            PermissionOption::new("reject", "Reject", PermissionOptionKind::RejectOnce),
        ];
        let asked = connection.send_request(RequestPermissionRequest::new("session", "Run rm?", options));

        let Some(AcpEvent::PermissionRequest { params, responder }) = client.event_rx.recv().await else {
            panic!("the request reaches the client");
        };
        assert_eq!(params.title, "Run rm?");
        let rejected = RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new("reject"));
        responder.respond(RequestPermissionResponse::new(rejected.clone()))?;

        assert_eq!(asked.block_task().await?.outcome, rejected);
        client.handle.disconnect().await;
        Ok(())
    })
}

#[test]
fn requests_are_sent_in_call_order_without_polling_their_responses() -> Result<(), TestError> {
    use futures::FutureExt;

    run_local(async {
        let (agent, mut requests) =
            FakeAgent::default().sessions(vec![]).hold::<SetSessionConfigOptionRequest>().capture();
        let client = agent.build().await?;
        let config = client.handle.request(SetSessionConfigOptionRequest::new("session", "mode", "Plan"));
        client.handle.request(ListSessionsRequest::new()).await?;
        let (_, responder) = requests
            .held::<SetSessionConfigOptionRequest>()
            .recv()
            .now_or_never()
            .ok_or(TestError::Unexpected("config must already have been sent before the list request"))?
            .ok_or(TestError::Closed)?;
        responder.respond(SetSessionConfigOptionResponse::new(vec![]))?;
        config.await?;
        client.handle.disconnect().await;
        Ok(())
    })
}

#[test]
fn client_handles_are_send_sync_and_clone() {
    fn assert_traits<T: Send + Sync + Clone>() {}
    assert_traits::<foxfire_acp::client::AcpClientHandle>();
}

#[derive(Debug, thiserror::Error)]
enum TestError {
    #[error(transparent)]
    Client(#[from] AcpClientError),
    #[error(transparent)]
    Protocol(#[from] acp::Error),
    #[error(transparent)]
    Receive(#[from] TryRecvError),
    #[error("a channel closed early")]
    Closed,
    #[error("{0}")]
    Unexpected(&'static str),
}

async fn connect_test_agent(agent: impl ConnectTo<Client> + 'static) -> Result<AcpClient, TestError> {
    let (agent_transport, client_transport) = Channel::duplex();
    spawn_local(async move {
        let _ = agent.connect_to(agent_transport).await;
    });
    Ok(connect_acp_client(client_transport, foxfire_acp::testing::initialize_request()).await?)
}

fn message(session_id: &str, text: &str) -> UpdateSessionNotification {
    UpdateSessionNotification::new(
        SessionId::new(session_id.to_owned()),
        SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(TextContent::new(text)), "message")),
    )
}
