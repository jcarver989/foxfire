use agent_client_protocol::schema::{MaybeUndefined, ProtocolVersion};
use agent_client_protocol::v2::schema::{
    CancelSessionNotification, CloseSessionRequest, CompactionStatus, ContentBlock, ContentChunk,
    CreateElicitationRequest, ElicitationFormMode, ElicitationSchema, ElicitationSessionScope, Implementation,
    InitializeRequest, ListSessionsRequest, LoginAuthRequest, NewSessionRequest, NewSessionResponse, PermissionOption,
    PermissionOptionKind, PromptRequest, PromptResponse, ReplayFrom, ReplayFromStart, RequestPermissionOutcome,
    RequestPermissionRequest, RequestPermissionResponse, ResumeSessionRequest, ResumeSessionResponse,
    SelectedPermissionOutcome, SessionId, SessionInfo, SessionUpdate, SetSessionConfigOptionRequest,
    SetSessionConfigOptionResponse, StopReason, TextContent, UpdateSessionNotification,
};
use agent_client_protocol::{self as acp, Agent, ByteStreams, Channel, Client, ConnectTo, ConnectionTo, Responder};
use foxfire_acp::aether::{PromptSearchParams, SessionPreviewParams};
use foxfire_acp::client::{AcpClient, AcpClientError, AcpClientHandle, AcpEvent, connect_acp_client, replay_complete};
use foxfire_acp::testing::{
    FakeAgent, FakeAgentRequests, idle_notification, initialize_request, initialize_response, run_local,
    running_notification, session_preview,
};
use futures::FutureExt;
use serde_json::{Value, json};
use std::io;
use std::path::PathBuf;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, duplex};
use tokio::sync::mpsc::error::TryRecvError;
use tokio::sync::mpsc::unbounded_channel;
use tokio::task::{JoinError, JoinHandle, spawn_local};
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};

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
        cx.send_notification(idle_notification(request.session_id, Some(StopReason::EndTurn)))?;
        responder.respond(PromptResponse::new("user-message"))?;
        prompt.await?;

        assert!(matches!(client.event_rx.recv().await, Some(AcpEvent::SessionUpdate(_))));
        assert!(matches!(client.event_rx.recv().await, Some(AcpEvent::SessionUpdate(notification))
                if notification.update == idle_notification("session", Some(StopReason::EndTurn)).update));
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
        let mut client = FakeAgent::default()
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
        assert_eq!(idle.as_ref(), &idle_notification("saved", None));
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
        let agent_builder = FakeAgent::default()
            .aether()
            .agent_info(Implementation::new("Typed Fake", "1.0"))
            .replay_message("other", "unrelated")
            .replay_message("listed", "replayed")
            .new_session_response(NewSessionResponse::new("created"))
            .sessions(vec![SessionInfo::new("listed", "/tmp/project")])
            .session_preview(session_preview("listed", "/tmp/project"))
            .agent();
        let mut client = connect_test_agent(agent_builder).await?;
        assert_eq!(client.initialize_response.protocol_version, ProtocolVersion::V2);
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
fn login_accepts_supported_methods_and_rejects_unknown_methods() -> Result<(), TestError> {
    run_local(async {
        let client = FakeAgent::default().login_method("login").build().await?;
        assert!(client.handle.request(LoginAuthRequest::new("unknown")).await.is_err());
        client.handle.request(LoginAuthRequest::new("login")).await?;
        client.handle.disconnect().await;
        Ok(())
    })
}

#[test]
fn permission_waits_for_the_clients_choice() -> Result<(), TestError> {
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
    assert_traits::<AcpClientHandle>();
}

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

#[test]
fn dropping_the_last_handle_closes_the_event_stream_and_transport() -> Result<(), TestError> {
    run_local(async {
        let (agent_transport, client_transport) = Channel::duplex();
        let agent = FakeAgent::default().agent();
        let server = spawn_local(agent.connect_to(agent_transport));
        let mut client = connect_acp_client(client_transport, initialize_request()).await?;
        let retained = client.handle.clone();
        drop(client.handle);
        drop(retained);
        assert!(matches!(client.event_rx.recv().await, Some(AcpEvent::ConnectionClosed)));
        assert!(client.event_rx.recv().await.is_none());
        let _ = server.await?;
        Ok(())
    })
}

#[test]
fn concurrent_disconnects_wait_for_the_same_connection_closure() -> Result<(), TestError> {
    run_local(async {
        let (agent_transport, client_transport) = Channel::duplex();
        let agent = FakeAgent::default().agent();
        let server = spawn_local(agent.connect_to(agent_transport));
        let mut client = connect_acp_client(client_transport, initialize_request()).await?;
        let first = client.handle.clone();
        let second = client.handle.clone();

        tokio::join!(client.handle.disconnect(), first.disconnect(), second.disconnect());

        assert!(matches!(client.event_rx.recv().await, Some(AcpEvent::ConnectionClosed)));
        assert!(client.event_rx.recv().await.is_none());
        let _ = server.await?;
        Ok(())
    })
}

#[test]
fn initialization_failure_releases_the_connection_while_initialize_is_held_open() -> Result<(), TestError> {
    run_local(async {
        for failure in ["caller dropped", "rejected", "eof"] {
            let (agent_transport, client_transport) = Channel::duplex();
            let (init_tx, mut init_rx) = unbounded_channel();
            let agent = Agent.v2().on_receive_request(
                async move |_: InitializeRequest, responder, _cx| {
                    init_tx.send(responder).map_err(acp::Error::into_internal_error)
                },
                acp::on_receive_request!(),
            );
            let server = spawn_local(agent.connect_to(agent_transport));
            let connecting = spawn_local(connect_acp_client(client_transport, initialize_request()));
            let responder = init_rx.recv().await.ok_or(TestError::Closed)?;
            match failure {
                "caller dropped" => {
                    connecting.abort();
                    assert!(matches!(connecting.await, Err(error) if error.is_cancelled()));
                }
                "rejected" => {
                    responder.respond_with_error(acp::Error::invalid_params())?;
                    assert!(connecting.await?.is_err());
                }
                _ => {
                    server.abort();
                    assert!(connecting.await?.is_err());
                }
            }
            let _ = server.await;
        }
        Ok(())
    })
}

#[test]
fn ordinary_requests_fail_on_disconnect_and_eof_even_with_retained_handles() -> Result<(), TestError> {
    run_local(async {
        for disconnect in [true, false] {
            let (agent_transport, client_transport) = Channel::duplex();
            let (agent, mut requests) =
                FakeAgent::default().hold::<ListSessionsRequest>().hold::<PromptRequest>().capture();
            let server = spawn_local(agent.agent().connect_to(agent_transport));
            let mut client = connect_acp_client(client_transport, initialize_request()).await?;
            let retained = client.handle.clone();
            let handle = retained.clone();
            let request = spawn_local(async move { handle.request(ListSessionsRequest::new()).await });
            let (_, responder) = requests.held::<ListSessionsRequest>().recv().await.ok_or(TestError::Closed)?;
            let prompt = retained.request(PromptRequest::new("live", vec![]));
            let (_, prompt_responder) = requests.held::<PromptRequest>().recv().await.ok_or(TestError::Closed)?;

            if disconnect {
                client.handle.disconnect().await;
            } else {
                server.abort();
            }
            assert!(matches!(client.event_rx.recv().await, Some(AcpEvent::ConnectionClosed)));
            assert!(matches!(request.await?, Err(AcpClientError::Protocol(_))));
            assert!(matches!(prompt.await, Err(AcpClientError::Protocol(_))));
            assert!(client.event_rx.recv().await.is_none());
            assert!(retained.request(ListSessionsRequest::new()).await.is_err());
            retained.disconnect().await;
            drop((responder, prompt_responder));
            let _ = server.await;
        }
        Ok(())
    })
}

#[test]
fn disconnect_drops_connection_before_the_ui_releases_a_pending_approval() -> Result<(), TestError> {
    run_local(async {
        let (agent_transport, client_transport) = Channel::duplex();
        let (agent, mut requests) = FakeAgent::default().hold::<PromptRequest>().capture();
        let server = spawn_local(agent.agent().connect_to(agent_transport));
        let mut client = connect_acp_client(client_transport, initialize_request()).await?;
        let connection = requests.connection().await.ok_or(TestError::Closed)?;
        let prompt = client.handle.request(PromptRequest::new("live", vec![]));
        let (request, prompt_responder) = requests.held::<PromptRequest>().recv().await.ok_or(TestError::Closed)?;
        let approval = spawn_local(async move {
            connection
                .send_request(CreateElicitationRequest::new(
                    ElicitationFormMode::new(
                        ElicitationSessionScope::new(request.session_id),
                        ElicitationSchema::new(),
                    ),
                    "Continue?",
                ))
                .block_task()
                .await
        });
        let Some(AcpEvent::ElicitationRequest { responder, .. }) = client.event_rx.recv().await else {
            panic!("approval must be pending before detach");
        };
        client.handle.disconnect().await;
        assert!(matches!(client.event_rx.recv().await, Some(AcpEvent::ConnectionClosed)));
        assert!(prompt.await.is_err());
        client.handle.disconnect().await;
        assert!(client.event_rx.recv().await.is_none());
        drop(responder);
        assert!(approval.await?.is_err(), "detaching must not answer the approval");
        drop(prompt_responder);
        let _ = server.await?;
        assert!(
            requests.received::<CancelSessionNotification>().try_recv().is_err(),
            "disconnect must not send session/cancel"
        );
        assert!(
            requests.received::<CloseSessionRequest>().try_recv().is_err(),
            "disconnect must not send session/close"
        );
        Ok(())
    })
}

#[test]
fn disconnect_delivers_notifications_sent_before_it() -> Result<(), TestError> {
    run_local(async {
        let (agent_transport, client_transport) = Channel::duplex();
        let (agent, mut requests) = FakeAgent::default().capture();
        let server = spawn_local(agent.agent().connect_to(agent_transport));
        let client = connect_acp_client(client_transport, initialize_request()).await?;

        client.handle.notify(CancelSessionNotification::new("live"))?;
        client.handle.disconnect().await;

        assert_eq!(
            requests
                .received::<CancelSessionNotification>()
                .recv()
                .await
                .map(|cancel| cancel.session_id.to_string())
                .as_deref(),
            Some("live")
        );
        let _ = server.await;
        Ok(())
    })
}

#[test]
fn stdio_rejects_json_rpc_batches_without_running_their_entries() -> Result<(), TestError> {
    run_local(async {
        let (mut writer, reader) = duplex(4096);
        let (output, output_reader) = duplex(4096);
        let mut output_lines = BufReader::new(output_reader).lines();
        let stdio = ByteStreams::new(output.compat_write(), reader.compat());
        let connecting = spawn_local(connect_acp_client(stdio, initialize_request()));
        let request: Value = serde_json::from_str(&output_lines.next_line().await?.ok_or(TestError::Closed)?)?;
        let response = json!({"jsonrpc": "2.0", "id": request["id"], "result": initialize_response()});
        writer.write_all(format!("{response}\n").as_bytes()).await?;
        let mut client = connecting.await??;
        let batch = json!([
            {"jsonrpc": "2.0", "method": "session/update", "params": {
                "sessionId": "session", "update": {"sessionUpdate": "state_update", "state": "running"}
            }}
        ]);
        writer.write_all(format!("{batch}\n").as_bytes()).await?;
        writer.write_all(format!("{}\n", json!({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": "session", "update": {"sessionUpdate": "state_update", "state": "idle", "stopReason": "end_turn"}
        }})).as_bytes()).await?;

        let rejection: Value = serde_json::from_str(&output_lines.next_line().await?.ok_or(TestError::Closed)?)?;
        assert_eq!(rejection["error"]["code"], -32600);
        assert_eq!(rejection["id"], Value::Null);
        let Some(AcpEvent::SessionUpdate(update)) = client.event_rx.recv().await else {
            return Err(TestError::Unexpected("expected only the update sent on its own"));
        };
        assert_eq!(*update, idle_notification("session", Some(StopReason::EndTurn)));
        writer.shutdown().await?;
        Ok(())
    })
}

#[derive(Debug, thiserror::Error)]
enum TestError {
    #[error(transparent)]
    Client(#[from] AcpClientError),
    #[error(transparent)]
    Protocol(#[from] acp::Error),
    #[error(transparent)]
    Join(#[from] JoinError),
    #[error(transparent)]
    Receive(#[from] TryRecvError),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("a channel closed early")]
    Closed,
    #[error("{0}")]
    Unexpected(&'static str),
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

async fn connect_test_agent(agent: impl ConnectTo<Client> + 'static) -> Result<AcpClient, TestError> {
    let (agent_transport, client_transport) = Channel::duplex();
    spawn_local(async move {
        let _ = agent.connect_to(agent_transport).await;
    });
    Ok(connect_acp_client(client_transport, initialize_request()).await?)
}

fn message(session_id: &str, text: &str) -> UpdateSessionNotification {
    UpdateSessionNotification::new(
        SessionId::new(session_id.to_owned()),
        SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(TextContent::new(text)), "message")),
    )
}
