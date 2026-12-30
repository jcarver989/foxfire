use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v2::schema::{
    ContentBlock, ContentChunk, InitializeRequest, PlanEntry, PlanEntryPriority, PlanEntryStatus, SessionUpdate,
    StopReason, TextContent, UpdateSessionNotification,
};
use agent_client_protocol::{self as acp, Agent, ByteStreams, Channel, Client};
use foxfire_acp::aether::{McpNotification, McpServerStatus, McpServerStatusEntry};
use foxfire_acp::testing::{
    TestPeer, idle_notification, initialize_request, initialize_response, plan_notification, run_local,
    running_notification, test_connection,
};
use serde_json::{Value, json};
use std::io;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::oneshot::{self, error::RecvError};
use tokio::task::{JoinError, spawn_local};
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};

#[test]
fn duplex_initialization_uses_v2_info() -> Result<(), TestError> {
    run_local(async {
        let (agent_transport, client_transport) = Channel::duplex();
        let server = spawn_local(
            Agent
                .v2()
                .on_receive_request(
                    async |request: InitializeRequest, responder, _cx| {
                        assert_eq!(request.protocol_version, ProtocolVersion::V2);
                        assert_eq!(request.info.name, "test-client");
                        responder.respond(initialize_response())
                    },
                    acp::on_receive_request!(),
                )
                .connect_to(agent_transport),
        );
        Client
            .v2()
            .connect_with(client_transport, async |cx| {
                let response = cx.send_request(initialize_request()).block_task().await?;
                assert_eq!(response.protocol_version, ProtocolVersion::V2);
                assert_eq!(response.info.name, "test-agent");
                Ok(())
            })
            .await?;
        let _ = server.await?;
        Ok(())
    })
}

#[test]
fn test_peer_roundtrips_v2_updates_and_extensions() -> Result<(), TestError> {
    run_local(async {
        let (cx, mut peer) = test_connection().await;
        let updates = [
            running_notification("session"),
            UpdateSessionNotification::new(
                "session",
                SessionUpdate::AgentMessageChunk(ContentChunk::new(
                    ContentBlock::Text(TextContent::new("hello")),
                    "message-1",
                )),
            ),
            plan_notification(
                "session",
                "plan-1",
                vec![PlanEntry::new("Implement v2", PlanEntryPriority::High, PlanEntryStatus::InProgress)],
            ),
            idle_notification("session", Some(StopReason::EndTurn)),
            idle_notification("session", None),
        ];
        for update in updates {
            cx.send_notification(update.clone())?;
            assert_eq!(peer.next_session_notification().await, update);
        }
        let notification = McpNotification::ServerStatus {
            servers: vec![McpServerStatusEntry::new("tools", McpServerStatus::Connected { tool_count: 2 })],
        };
        cx.send_notification(notification.clone())?;
        assert_eq!(peer.next_mcp_notification().await, notification);
        Ok(())
    })
}

#[test]
fn stdio_rejects_json_rpc_batches_without_running_their_entries() -> Result<(), TestError> {
    run_local(async {
        let (mut writer, reader) = tokio::io::duplex(4096);
        let (output, output_reader) = tokio::io::duplex(4096);
        let mut output_lines = BufReader::new(output_reader).lines();
        let (mut peer, builder) = TestPeer::new();
        let (initialized, ready) = oneshot::channel();
        let connection = spawn_local(builder.connect_with(
            ByteStreams::new(output.compat_write(), reader.compat()),
            async move |cx| {
                cx.send_request(initialize_request()).block_task().await?;
                let _ = initialized.send(());
                cx.incoming_closed().await;
                Ok(())
            },
        ));
        let request: Value = serde_json::from_str(&output_lines.next_line().await?.ok_or(TestError::Closed)?)?;
        let response = json!({"jsonrpc": "2.0", "id": request["id"], "result": initialize_response()});
        writer.write_all(format!("{response}\n").as_bytes()).await?;
        ready.await?;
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
        assert_eq!(peer.next_session_notification().await, idle_notification("session", Some(StopReason::EndTurn)));
        writer.shutdown().await?;
        let _ = connection.await?;
        Ok(())
    })
}

#[derive(Debug, thiserror::Error)]
enum TestError {
    #[error(transparent)]
    Protocol(#[from] acp::Error),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Join(#[from] JoinError),
    #[error(transparent)]
    Receive(#[from] RecvError),
    #[error("the output closed early")]
    Closed,
}
