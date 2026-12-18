use crate::support::{
    RelayBuilder, SESSION, TestError, allow, asking_agent, permission, permission_options, prompt, resume, transcript,
};
use agent_client_protocol::v2::schema::{
    ContentBlock, ContentChunk, PromptRequest, RequestPermissionRequest, ResumeSessionRequest, ResumeSessionResponse,
    SessionUpdate, StopReason, SubagentUpdate, TextContent, UpdateSessionNotification, UserMessage,
};
use foxfire_acp::testing::{FakeAgent, announced, idle_notification, run_local, running_notification, user_message};
use serde_json::{Value, json};
use tokio::task::spawn_local;

#[test]
fn a_relay_nobody_has_connected_to_reports_its_session() -> Result<(), TestError> {
    run_local(async {
        let agent = FakeAgent::default();
        let mut relay =
            RelayBuilder::new(agent).saved_session("saved", "2026-03-01T00:00:00Z").events().build().await?;

        let first = relay.activity(|_| true).await?;
        let expected =
            json!({ "seq": 1, "sessionId": "saved", "stateUpdate": null, "messageId": null, "pendingRequests": 0 });
        assert_eq!(first, expected);
        Ok(())
    })
}

#[test]
fn a_turn_that_ends_after_every_client_left_is_reported_as_the_agent_reported_it() -> Result<(), TestError> {
    run_local(async {
        let mut relay = RelayBuilder::new(FakeAgent::new(SESSION)).events().build().await?;
        let client = relay.creator().await?;
        let accepted = client.handle.request(prompt("go")).await?;
        let prompted = relay.activity(|event| !event["messageId"].is_null()).await?;
        assert_eq!((&prompted["sessionId"], &prompted["messageId"]), (&json!(SESSION), &json!(accepted.message_id)));
        assert_eq!(prompted["stateUpdate"], json!({ "sessionUpdate": "state_update", "state": "running" }));

        client.handle.disconnect().await;
        relay.agent.turns.end(StopReason::Cancelled);
        let ended = relay.activity(is_idle).await?;
        let reported = json!({ "sessionUpdate": "state_update", "state": "idle", "stopReason": "cancelled" });
        assert_eq!((&ended["stateUpdate"], &ended["messageId"]), (&reported, &json!(accepted.message_id)));
        Ok(())
    })
}

#[test]
fn what_an_agent_replays_while_resuming_a_session_is_reported_only_as_its_current_state() -> Result<(), TestError> {
    run_local(async {
        let agent = FakeAgent::default().hold::<ResumeSessionRequest>();
        let mut relay = RelayBuilder::new(agent)
            .saved_session(SESSION, "2026-03-01T00:00:00Z")
            .events()
            .events_message_meta(KEY)
            .build()
            .await?;
        let client = relay.client().await?;
        let opening = spawn_local(client.handle.request(resume(&relay.cwd(), true)));
        let (_, resumed) = relay.agent.held::<ResumeSessionRequest>().recv().await.ok_or(TestError::Closed)?;
        let agent = relay.agent.connection().await.ok_or(TestError::Closed)?;
        agent.send_notification(running_notification(SESSION))?;
        let old = user_message("old", vec![sent_by("ada", "before")]);
        agent.send_notification(UpdateSessionNotification::new(SESSION, old))?;
        agent.send_notification(idle_notification(SESSION, Some(StopReason::EndTurn)))?;
        agent.send_notification(idle_notification(SESSION, None))?;
        resumed.respond(ResumeSessionResponse::new())?;
        opening.await.map_err(std::io::Error::other)??;

        let current = relay.activity(|event| event["seq"] == 2).await?;
        let snapshot = json!({ "sessionUpdate": "state_update", "state": "idle" });
        assert_eq!((&current["stateUpdate"], &current["messageId"]), (&snapshot, &Value::Null));
        assert_eq!(current["messageMeta"], Value::Null);
        agent.send_notification(running_notification(SESSION))?;
        agent.send_notification(idle_notification(SESSION, Some(StopReason::MaxTokens)))?;
        let live: Vec<Value> = vec![relay.activity(|_| true).await?, relay.activity(|_| true).await?];
        let states: Vec<&Value> = live.iter().map(|event| &event["stateUpdate"]["state"]).collect();
        assert_eq!(states, ["running", "idle"]);
        assert_eq!(live[1]["stateUpdate"]["stopReason"], "max_tokens");
        Ok(())
    })
}

#[test]
fn a_turn_that_runs_while_another_client_joins_is_reported_in_full() -> Result<(), TestError> {
    run_local(async {
        let agent = FakeAgent::new(SESSION).hold::<ResumeSessionRequest>();
        let mut relay = RelayBuilder::new(agent).events().build().await?;
        let first = relay.creator().await?;
        let second = relay.client().await?;
        let joining = spawn_local(second.handle.request(resume(&relay.cwd(), true)));
        let (_, resumed) = relay.agent.held::<ResumeSessionRequest>().recv().await.ok_or(TestError::Closed)?;

        let accepted = first.handle.request(prompt("go")).await?;
        relay.agent.turns.end(StopReason::EndTurn);
        resumed.respond(ResumeSessionResponse::new())?;
        joining.await.map_err(std::io::Error::other)??;
        let prompted = relay.activity(|event| !event["messageId"].is_null()).await?;
        assert_eq!(prompted["stateUpdate"]["state"], "running");
        let ended = relay.activity(|_| true).await?;
        assert_eq!(
            (&ended["stateUpdate"]["state"], &ended["messageId"]),
            (&json!("idle"), &json!(accepted.message_id))
        );
        Ok(())
    })
}

#[test]
fn a_question_is_reported_once_however_many_clients_are_asked_until_one_answers() -> Result<(), TestError> {
    run_local(async {
        let mut relay = RelayBuilder::new(asking_agent()).events().build().await?;
        let mut first = relay.creator().await?;
        let mut second = relay.joiner(false).await?;
        first.handle.request(prompt("go")).await?;
        let (_, first_responder) = permission(&mut first).await?;
        let (_, second_responder) = permission(&mut second).await?;
        let asked = relay.activity(|event| event["pendingRequests"] != 0).await?;
        assert_eq!((&asked["stateUpdate"]["state"], &asked["pendingRequests"]), (&json!("running"), &json!(1)));

        first_responder.respond(allow())?;
        second_responder.cancellation().cancelled().await;
        let answered = relay.activity(|_| true).await?;
        assert_eq!((&answered["stateUpdate"]["state"], &answered["pendingRequests"]), (&json!("running"), &json!(0)));
        let ended = relay.activity(|_| true).await?;
        assert_eq!(ended["stateUpdate"]["stopReason"], "end_turn");
        Ok(())
    })
}

#[test]
fn a_question_the_agent_withdraws_after_every_client_left_stops_being_reported() -> Result<(), TestError> {
    run_local(async {
        let mut relay = RelayBuilder::new(FakeAgent::new(SESSION)).events().build().await?;
        let client = relay.creator().await?;
        client.handle.request(prompt("go")).await?;
        client.handle.disconnect().await;

        let _unanswered =
            relay.agent.turns.ask(RequestPermissionRequest::new(SESSION, "Run it?", permission_options()));
        relay.activity(|event| event["pendingRequests"] == 1).await?;
        relay.agent.turns.withdraw();
        let withdrawn = relay.activity(|_| true).await?;
        assert_eq!((&withdrawn["stateUpdate"]["state"], &withdrawn["pendingRequests"]), (&json!("running"), &json!(0)));
        Ok(())
    })
}

#[test]
fn a_subagents_question_is_reported_for_its_parent_but_its_state_is_not() -> Result<(), TestError> {
    run_local(async {
        let mut relay = RelayBuilder::new(FakeAgent::new(SESSION)).events().build().await?;
        let client = relay.creator().await?;
        client.handle.request(prompt("go")).await?;
        let agent = relay.agent.connection().await.ok_or(TestError::Closed)?;
        agent.send_notification(announced(SESSION, SubagentUpdate::new("child")))?;

        let _unanswered =
            relay.agent.turns.ask(RequestPermissionRequest::new("child", "Run it?", permission_options()));
        let asked = relay.activity(|event| event["pendingRequests"] == 1).await?;
        assert_eq!(asked["sessionId"], SESSION);

        agent.send_notification(idle_notification("child", Some(StopReason::Refusal)))?;
        relay.agent.turns.withdraw();
        relay.agent.turns.end(StopReason::Cancelled);
        let ended = relay.activity(is_idle).await?;
        assert_eq!(ended["stateUpdate"]["stopReason"], "cancelled");
        Ok(())
    })
}

#[test]
fn a_reader_that_falls_behind_holds_up_no_turn_and_misses_no_event() -> Result<(), TestError> {
    run_local(async {
        let mut relay = RelayBuilder::new(FakeAgent::new(SESSION).prompt_reply("hi")).events().build().await?;
        let mut client = relay.creator().await?;
        for _ in 0..3 {
            client.handle.request(prompt("go")).await?;
            assert_eq!(transcript(&mut client).await?, ["go", "hi"]);
        }

        for turn in 1..=3 {
            let ended = relay.activity(is_idle).await?;
            assert_eq!(ended["messageId"], format!("user-message-{turn}"));
        }
        Ok(())
    })
}

#[test]
fn a_reader_that_goes_away_does_not_stop_the_relay() -> Result<(), TestError> {
    run_local(async {
        let mut relay = RelayBuilder::new(FakeAgent::new(SESSION).prompt_reply("hi")).events().build().await?;
        relay.events.close();
        let mut client = relay.creator().await?;
        for _ in 0..2 {
            client.handle.request(prompt("go")).await?;
            assert_eq!(transcript(&mut client).await?, ["go", "hi"]);
        }
        Ok(())
    })
}

#[test]
fn a_user_message_is_reported_with_only_the_metadata_asked_for() -> Result<(), TestError> {
    run_local(async {
        let mut relay = RelayBuilder::new(FakeAgent::new(SESSION)).events().events_message_meta(KEY).build().await?;
        let started = relay.activity(|_| true).await?;
        assert_eq!(started.get("messageMeta"), Some(&Value::Null));

        let client = relay.creator().await?;
        let blocks = vec![sent_by("ada", "the words"), sent_by("bob", "more words")];
        client.handle.request(PromptRequest::new(SESSION, blocks)).await?;
        let prompted = relay.activity(|event| !event["messageId"].is_null()).await?;
        assert_eq!(prompted["messageMeta"], sender("ada"));
        let line = prompted.to_string();
        assert!(!line.contains("words") && !line.contains("app/other"), "{line}");
        Ok(())
    })
}

#[test]
fn metadata_stays_with_its_message_after_the_client_that_sent_it_left() -> Result<(), TestError> {
    run_local(async {
        let mut relay = RelayBuilder::new(FakeAgent::new(SESSION)).events().events_message_meta(KEY).build().await?;
        let client = relay.creator().await?;
        let accepted = client.handle.request(PromptRequest::new(SESSION, vec![sent_by("ada", "go")])).await?;
        client.handle.disconnect().await;

        relay.agent.turns.end(StopReason::EndTurn);
        let ended = relay.activity(is_idle).await?;
        assert_eq!((&ended["messageId"], &ended["messageMeta"]), (&json!(accepted.message_id), &sender("ada")));
        Ok(())
    })
}

#[test]
fn each_message_of_a_turn_is_reported_with_its_own_metadata() -> Result<(), TestError> {
    run_local(async {
        let mut relay = RelayBuilder::new(FakeAgent::new(SESSION)).events().events_message_meta(KEY).build().await?;
        let client = relay.creator().await?;
        client.handle.request(PromptRequest::new(SESSION, vec![sent_by("ada", "go")])).await?;
        let prompted = relay.activity(|event| !event["messageId"].is_null()).await?;
        assert_eq!(prompted["messageMeta"], sender("ada"));

        relay.agent.turns.update(user_message("steered", vec![sent_by("bob", "left a bit")]));
        let steered = relay.activity(|_| true).await?;
        assert_eq!(steered["stateUpdate"]["state"], "running");
        assert_eq!((&steered["messageId"], &steered["messageMeta"]), (&json!("steered"), &sender("bob")));

        relay.agent.turns.end(StopReason::EndTurn);
        let ended = relay.activity(is_idle).await?;
        assert_eq!((&ended["messageId"], &ended["messageMeta"]), (&json!("steered"), &sender("bob")));
        Ok(())
    })
}

#[test]
fn a_message_without_the_metadata_asked_for_does_not_keep_the_last_ones() -> Result<(), TestError> {
    run_local(async {
        let agent = FakeAgent::new(SESSION).prompt_reply("hi");
        let mut relay = RelayBuilder::new(agent).events().events_message_meta(KEY).build().await?;
        let mut client = relay.creator().await?;
        client.handle.request(PromptRequest::new(SESSION, vec![sent_by("ada", "go")])).await?;
        assert_eq!(transcript(&mut client).await?, ["go", "hi"]);
        let unsigned = client.handle.request(prompt("again")).await?;

        let prompted = relay.activity(|event| event["messageId"] == json!(unsigned.message_id)).await?;
        assert_eq!(prompted.get("messageMeta"), Some(&Value::Null));
        Ok(())
    })
}

#[test]
fn chunks_of_a_message_add_to_its_metadata_and_take_none_away() -> Result<(), TestError> {
    run_local(async {
        let mut relay = RelayBuilder::new(FakeAgent::new(SESSION)).events().events_message_meta(KEY).build().await?;
        let client = relay.creator().await?;
        client.handle.request(prompt("go")).await?;

        relay.agent.turns.update(chunk("typed", "one".into()));
        let begun = relay.activity(|event| event["messageId"] == "typed").await?;
        assert_eq!(begun["messageMeta"], Value::Null);
        relay.agent.turns.update(chunk("typed", sent_by("ada", "two")));
        assert_eq!(relay.activity(|_| true).await?["messageMeta"], sender("ada"));

        relay.agent.turns.update(chunk("typed", sent_by("bob", "three")));
        relay.agent.turns.update(chunk("typed", "four".into()));
        relay.agent.turns.update(chunk("other", "five".into()));
        let other = relay.activity(|_| true).await?;
        assert_eq!((&other["messageId"], &other["messageMeta"]), (&json!("other"), &Value::Null));
        Ok(())
    })
}

#[test]
fn a_message_sent_again_with_content_is_reported_with_the_metadata_of_that_content() -> Result<(), TestError> {
    run_local(async {
        let mut relay = RelayBuilder::new(FakeAgent::new(SESSION)).events().events_message_meta(KEY).build().await?;
        let client = relay.creator().await?;
        client.handle.request(prompt("go")).await?;
        relay.agent.turns.update(user_message("typed", vec![sent_by("ada", "one")]));
        let typed = relay.activity(|event| event["messageId"] == "typed").await?;
        assert_eq!(typed["messageMeta"], sender("ada"));

        relay.agent.turns.update(SessionUpdate::UserMessage(UserMessage::new("typed")));
        relay.agent.turns.update(user_message("typed", vec![sent_by("bob", "two")]));
        assert_eq!(relay.activity(|_| true).await?["messageMeta"], sender("bob"));
        relay.agent.turns.update(user_message("typed", vec!["three".into()]));
        assert_eq!(relay.activity(|_| true).await?["messageMeta"], Value::Null);
        Ok(())
    })
}

#[test]
fn a_subagents_message_is_not_reported_for_its_parent() -> Result<(), TestError> {
    run_local(async {
        let mut relay = RelayBuilder::new(FakeAgent::new(SESSION)).events().events_message_meta(KEY).build().await?;
        let client = relay.creator().await?;
        let accepted = client.handle.request(PromptRequest::new(SESSION, vec![sent_by("ada", "go")])).await?;
        let agent = relay.agent.connection().await.ok_or(TestError::Closed)?;
        agent.send_notification(announced(SESSION, SubagentUpdate::new("child")))?;
        let task = user_message("task", vec![sent_by("eve", "look into it")]);
        agent.send_notification(UpdateSessionNotification::new("child", task))?;

        relay.agent.turns.end(StopReason::EndTurn);
        let ended = relay.activity(is_idle).await?;
        assert_eq!((&ended["messageId"], &ended["messageMeta"]), (&json!(accepted.message_id), &sender("ada")));
        Ok(())
    })
}

const KEY: &str = "app/prompt";

fn sent_by(sender: &str, text: &str) -> ContentBlock {
    let meta = json!({ KEY: { "sender": sender }, "app/other": true });
    ContentBlock::Text(TextContent::new(text).meta(meta.as_object().cloned()))
}

fn sender(sender: &str) -> Value {
    json!({ KEY: { "sender": sender } })
}

fn chunk(message_id: &str, content: ContentBlock) -> SessionUpdate {
    SessionUpdate::UserMessageChunk(ContentChunk::new(content, message_id.to_owned()))
}

fn is_idle(event: &Value) -> bool {
    event["stateUpdate"]["state"] == "idle"
}
