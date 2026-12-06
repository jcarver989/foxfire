use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v2::schema::{NewSessionRequest, UpdateSessionNotification};
use agent_client_protocol::{Channel, ConnectTo, Error, ErrorCode, RawJsonRpcMessage as Message, TransportFrame};
use foxfire_acp::client::{AcpClientError, connect_acp_client};
use foxfire_acp::testing::{FakeAgent, initialize_request, run_local, v1_agent};
use foxfire_acp::v1_adapter::V1Adapter;
use futures::StreamExt;
use serde_json::{Value, from_value, json, to_value};
use tokio::task::spawn_local;

#[test]
fn sdk_agents_negotiate_and_open_a_typed_v2_session() -> Result<(), TestError> {
    run_local(async {
        for (id, agent) in [("v1", v1_agent("v1")), ("v2", FakeAgent::new("v2").serve())] {
            let client = connect_acp_client(V1Adapter::new(agent), initialize_request()).await?;
            assert_eq!(client.initialize_response.protocol_version, ProtocolVersion::V2);
            if id == "v1" {
                let response = to_value(&client.initialize_response)?;
                assert_eq!(response["info"], json!({ "name": "fake-v1-agent", "version": "1.0.0" }));
                assert_eq!(response["capabilities"]["session"]["prompt"], json!({ "image": {}}));
                assert_eq!(response["capabilities"]["session"]["mcp"], json!({ "stdio": {}, "http": {}}));
                assert_eq!(
                    response["authMethods"],
                    json!([{"type": "agent", "methodId": "google", "name": "Log in with Google"}])
                );
            }
            assert_eq!(client.handle.request(NewSessionRequest::new("/work")).await?.session_id.to_string(), id);
        }
        Ok(())
    })
}

#[test]
fn legacy_modes_and_native_config_options_use_their_own_setters() -> Result<(), TestError> {
    run_local(async {
        let (mut client, mut agent) = negotiated().await?;
        let modes = json!({
            "currentModeId": "ask", "availableModes": [{"id": "ask", "name": "Ask"}, {"id": "code", "name": "Code"}]
        });
        let options = json!([{"id": "model", "category": "model", "name": "Model", "type": "select", "currentValue": "fast",
            "options": [{"group": "speed", "name": "Speed", "options": [{"value": "fast", "name": "Fast"}]}]}]);
        let open = to_value(NewSessionRequest::new("/work"))?;
        client.request(1, "session/new", open.clone())?;
        agent.expect_method("session/new").await?;
        agent.reply(1, json!({ "sessionId": "s", "modes": modes, "configOptions": options}))?;
        let result = client.next().await?;
        let offered = &result["result"]["configOptions"];
        assert_eq!(
            offered[0],
            json!({
                "configId": "model", "category": "model", "name": "Model", "type": "select", "currentValue": "fast",
                "options": [{"groupId": "speed", "name": "Speed", "options": [{"value": "fast", "name": "Fast"}]}]
            })
        );
        assert_eq!(
            offered[1],
            json!({ "configId": "mode", "name": "Mode", "category": "mode", "type": "select", "currentValue": "ask",
            "options": [{"value": "ask", "name": "Ask"}, {"value": "code", "name": "Code"}]})
        );
        let select = json!({ "sessionId": "s", "configId": "mode", "type": "id", "value": "code" });
        client.request(2, "session/set_config_option", select.clone())?;
        assert_eq!(agent.expect_method("session/set_mode").await?, json!({ "sessionId": "s", "modeId": "code" }));
        agent.update(&json!({ "sessionUpdate": "current_mode_update", "currentModeId": "code" }))?;
        agent.reply(2, json!({}))?;
        let update = client.next_update().await?;
        assert_eq!(update["sessionUpdate"], "config_option_update");
        assert_eq!(update["configOptions"][1]["currentValue"], "code");
        assert_eq!(client.next().await?["result"]["configOptions"], update["configOptions"]);

        let native = json!([{
            "id": "mode", "category": "mode", "name": "Native", "type": "select", "currentValue": "code",
            "options": [{"value": "code", "name": "Code"}]
        }]);
        client.request(3, "session/new", open)?;
        agent.expect_method("session/new").await?;
        agent.reply(3, json!({ "sessionId": "s", "modes": modes, "configOptions": native}))?;
        let result = client.next().await?;
        let [option] = result["result"]["configOptions"].as_array().map_or_default(Vec::as_slice) else {
            panic!("{result}")
        };
        assert_eq!(option["name"], "Native");
        client.request(4, "session/set_config_option", select)?;
        assert_eq!(
            agent.expect_method("session/set_config_option").await?,
            json!({ "sessionId": "s", "configId": "mode", "value": "code"})
        );
        agent.reply(4, json!({ "configOptions": native}))?;
        assert_eq!(client.next().await?["result"]["configOptions"], json!([option]));
        Ok(())
    })
}

#[test]
fn prompts_acknowledge_insertion_before_v1_streams_a_turn_and_reports_its_outcome() -> Result<(), TestError> {
    run_local(async {
        let (mut client, mut agent) = negotiated().await?;
        start_prompt(&mut client, &mut agent).await?;
        let chunk = |text| json!({ "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}});
        agent.update(&chunk("Hel"))?;
        agent.update(&chunk("lo"))?;
        agent.update(&json!({
            "sessionUpdate": "tool_call", "toolCallId": "edit", "title": "Edit a.txt", "kind": "edit", "status": "completed",
            "locations": [{"path": "/work/a.txt", "line": 0}],
            "content": [{"type": "diff", "path": "/work/a.txt", "oldText": "one\n", "newText": "two\n"}]
        }))?;
        let entries = json!([{"content": "Edit", "priority": "high", "status": "completed"}]);
        agent.update(&json!({ "sessionUpdate": "plan", "entries": entries}))?;
        agent.update(&chunk("Done"))?;
        agent.reply(1, json!({ "stopReason": "end_turn" }))?;
        let first = client.next_update().await?;
        assert!(first["messageId"].is_string());
        assert_eq!(client.next_update().await?["messageId"], first["messageId"]);
        let edit = client.next_update().await?;
        assert_eq!(edit["sessionUpdate"], "tool_call_update");
        assert_eq!(edit["locations"], json!([{"path": "/work/a.txt"}]));
        assert_eq!(
            edit["content"][0]["changes"],
            json!([{"operation": "modify", "path": "/work/a.txt", "fileType": "text"}])
        );
        let patch = edit["content"][0]["patch"]["text"].as_str().unwrap_or_default();
        assert!(patch.starts_with("diff --git /work/a.txt /work/a.txt\n--- /work/a.txt\n+++ /work/a.txt\n"));
        assert!(patch.contains("-one\n+two\n"));
        assert_eq!(
            client.next_update().await?,
            json!({ "sessionUpdate": "plan_update", "plan": {"type": "items", "planId": "plan", "entries": entries}})
        );
        assert_ne!(client.next_update().await?["messageId"], first["messageId"]);
        assert_eq!(
            client.next_update().await?,
            json!({ "sessionUpdate": "state_update", "state": "idle", "stopReason": "end_turn"})
        );
        Ok(())
    })
}

#[test]
fn a_failed_turn_reports_the_v1_error_as_an_idle_update() -> Result<(), TestError> {
    run_local(async {
        let (mut client, mut agent) = negotiated().await?;
        start_prompt(&mut client, &mut agent).await?;
        agent.send(Message::response(1, Err(Error::internal_error())))?;
        let idle = client.next_update().await?;
        assert_eq!(idle["state"], "idle");
        assert_eq!(idle["stopReason"], "error");
        assert_eq!(idle["error"]["code"], ErrorCode::INTERNAL_ERROR.value());
        Ok(())
    })
}

#[test]
fn replay_uses_load_and_marks_the_end_of_history_before_answering() -> Result<(), TestError> {
    run_local(async {
        let (mut client, mut agent) = negotiated().await?;
        client.request(
            1,
            "session/resume",
            json!({ "sessionId": "s", "cwd": "/work", "replayFrom": {"type": "start"}}),
        )?;
        assert_eq!(
            agent.expect_method("session/load").await?,
            json!({ "sessionId": "s", "cwd": "/work", "mcpServers": []})
        );
        let kinds = ["user_message_chunk", "agent_message_chunk"];
        for kind in kinds {
            agent.update(&json!({ "sessionUpdate": kind, "content": {"type": "text", "text": "before"}}))?;
        }
        agent.reply(1, json!({}))?;
        for kind in kinds.into_iter().chain(["replay_complete", "state_update"]) {
            assert_eq!(client.next_update().await?["sessionUpdate"], kind);
        }
        assert_eq!(client.next().await?["id"], 1);
        Ok(())
    })
}

#[test]
fn permissions_reach_the_client_and_return_the_selected_option_to_the_agent() -> Result<(), TestError> {
    run_local(async {
        let (mut client, mut agent) = negotiated().await?;
        let tool = json!({ "toolCallId": "rm", "title": "Run rm" });
        let options = json!([{"optionId": "allow", "name": "Allow", "kind": "allow_once"}]);
        agent.request(
            7,
            "session/request_permission",
            json!({ "sessionId": "s", "toolCall": tool, "options": options}),
        )?;
        let request = client.next().await?;
        assert_eq!(request["id"], 7);
        assert_eq!(request["method"], "session/request_permission");
        assert_eq!(
            request["params"],
            json!({ "sessionId": "s", "title": "Run rm", "subject": {"type": "tool_call", "toolCall": tool}, "options": options})
        );
        let answer = json!({ "outcome": {"outcome": "selected", "optionId": "allow"}});
        client.reply(7, answer.clone())?;
        assert_eq!(agent.next().await?, json!({ "jsonrpc": "2.0", "id":7, "result": answer}));
        Ok(())
    })
}

#[test]
fn pending_replies_distinguish_numeric_and_string_ids() -> Result<(), TestError> {
    run_local(async {
        let (mut client, mut agent) = negotiated().await?;
        start_prompt(&mut client, &mut agent).await?;
        client.send(Message::request("session/new".into(), json!({ "cwd": "/work" }), "1".to_owned())?)?;
        assert_eq!(agent.next().await?["id"], "1");
        agent.send(Message::response("1".to_owned(), Ok(json!({ "sessionId": "other" }))))?;
        assert_eq!(
            client.next().await?,
            json!({ "jsonrpc": "2.0", "id": "1", "result": { "sessionId": "other", "configOptions": [] } })
        );
        agent.reply(1, json!({ "stopReason": "end_turn" }))?;
        assert_eq!(client.next_update().await?["state"], "idle");
        Ok(())
    })
}

#[test]
fn cancel_never_forwards_a_queued_prompt() -> Result<(), TestError> {
    run_local(async {
        let (mut client, mut agent) = negotiated().await?;
        start_prompt(&mut client, &mut agent).await?;
        client.request(2, "session/prompt", json!({ "sessionId": "s", "prompt": []}))?;
        client.notify("session/cancel", json!({ "sessionId": "s" }))?;
        assert_eq!(agent.expect_method("session/cancel").await?, json!({ "sessionId": "s" }));
        let rejected = client.next().await?;
        assert_eq!(rejected["id"], 2);
        assert_eq!(rejected["error"]["code"], ErrorCode::REQUEST_CANCELLED.value());
        agent.reply(1, json!({ "stopReason": "cancelled" }))?;
        assert_eq!(client.next_update().await?["state"], "idle");
        client.request(3, "session/new", json!({ "cwd": "/work" }))?;
        agent.expect_method("session/new").await?;
        Ok(())
    })
}

#[test]
fn login_reaches_v1_as_authenticate_after_session_refusal() -> Result<(), TestError> {
    run_local(async {
        let (mut client, mut agent) = negotiated().await?;
        client.request(1, "session/new", json!({ "cwd": "/work" }))?;
        agent.expect_method("session/new").await?;
        agent.send(Message::response(1, Err(Error::auth_required())))?;
        assert_eq!(client.next().await?["error"]["code"], ErrorCode::AUTH_REQUIRED.value());
        client.request(2, "auth/login", json!({ "methodId": "google" }))?;
        assert_eq!(agent.expect_method("authenticate").await?, json!({ "methodId": "google" }));
        agent.reply(2, json!({}))?;
        assert_eq!(client.next().await?["id"], 2);
        client.request(3, "session/new", json!({ "cwd": "/work" }))?;
        agent.expect_method("session/new").await?;
        agent.reply(3, json!({ "sessionId": "s" }))?;
        assert_eq!(client.next().await?["result"]["sessionId"], "s");
        Ok(())
    })
}

async fn start_prompt(client: &mut Peer, agent: &mut Peer) -> Result<(), TestError> {
    let content = json!([{"type": "text", "text": "hi"}]);
    client.request(1, "session/prompt", json!({ "sessionId": "s", "prompt": content, "idempotencyKey": "key" }))?;
    assert_eq!(agent.expect_method("session/prompt").await?, json!({ "sessionId": "s", "prompt": content}));
    let inserted = client.next_update().await?;
    assert_eq!(inserted["sessionUpdate"], "user_message");
    assert_eq!(inserted["content"], content);
    assert_eq!(client.next_update().await?, json!({ "sessionUpdate": "state_update", "state": "running" }));
    assert_eq!(
        client.next().await?,
        json!({ "jsonrpc": "2.0", "id":1, "result": {"messageId": inserted["messageId"]}})
    );
    Ok(())
}

async fn negotiated() -> Result<(Peer, Peer), TestError> {
    let (client, downstream) = Channel::duplex();
    let (upstream, agent) = Channel::duplex();
    spawn_local(V1Adapter::new(upstream).connect_to(downstream));
    let (mut client, mut agent) = (Peer(client), Peer(agent));
    client.request(0, "initialize", to_value(initialize_request())?)?;
    agent.expect_method("initialize").await?;
    agent.reply(0, json!({ "protocolVersion":1, "agentCapabilities": {"loadSession": true}}))?;
    assert_eq!(client.next().await?["result"]["protocolVersion"], 2);
    Ok((client, agent))
}

struct Peer(Channel);

impl Peer {
    fn send(&self, message: Message) -> Result<(), TestError> {
        self.0.tx.unbounded_send(TransportFrame::Single(message)).map_err(|_| TestError::Closed)
    }

    fn request(&self, id: i64, method: &str, params: Value) -> Result<(), TestError> {
        self.send(Message::request(method.into(), params, id)?)
    }

    fn reply(&self, id: i64, result: Value) -> Result<(), TestError> {
        self.send(Message::response(id, Ok(result)))
    }

    fn notify(&self, method: &str, params: Value) -> Result<(), TestError> {
        self.send(Message::notification(method.into(), params)?)
    }

    fn update(&self, update: &Value) -> Result<(), TestError> {
        self.notify("session/update", json!({ "sessionId": "s", "update": update}))
    }

    async fn next(&mut self) -> Result<Value, TestError> {
        let Some(TransportFrame::Single(message)) = self.0.rx.next().await else { return Err(TestError::Closed) };
        Ok(to_value(message)?)
    }

    async fn expect_method(&mut self, method: &str) -> Result<Value, TestError> {
        let mut message = self.next().await?;
        assert_eq!(message["method"], method, "{message}");
        Ok(message["params"].take())
    }

    async fn next_update(&mut self) -> Result<Value, TestError> {
        let notification: UpdateSessionNotification = from_value(self.expect_method("session/update").await?)?;
        Ok(to_value(notification.update)?)
    }
}

#[derive(Debug, thiserror::Error)]
enum TestError {
    #[error("expected a message on the connection")]
    Closed,
    #[error(transparent)]
    Client(#[from] AcpClientError),
    #[error(transparent)]
    Acp(#[from] Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}
