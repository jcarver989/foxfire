use acp::v2::schema::{
    CreateElicitationRequest, ElicitationFormMode, ElicitationSchema, ElicitationSessionScope, InitializeRequest,
    PromptRequest,
};
use agent_client_protocol::v2::schema::{CancelSessionNotification, CloseSessionRequest};
use agent_client_protocol::{self as acp, Agent, Channel};
use foxfire_acp::client::{AcpClientError, AcpEvent, connect_acp_client};
use foxfire_acp::testing::{FakeAgent, initialize_request, run_local};
use tokio::sync::mpsc::unbounded_channel;
use tokio::task::{JoinError, spawn_local};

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
    use acp::v2::schema::ListSessionsRequest;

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
    use acp::v2::schema::CancelSessionNotification;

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
