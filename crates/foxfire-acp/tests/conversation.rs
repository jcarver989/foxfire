use agent_client_protocol::{schema::IndexMap, schema::MaybeUndefined, v2::schema as acp};
use foxfire_acp::aether::ContextClearedParams;
use foxfire_acp::client::AcpEvent;
use foxfire_acp::conversation::{
    Activity, Conversation, ConversationContent, ConversationItem, ItemState, Notice, NoticeLevel, SubAgent, ToolCall,
    ToolStatus, TurnFinished, TurnPhase,
};
use foxfire_acp::testing::{
    self, announced, artifact_submitted, idle_notification, idle_state, message_chunk, on_session, plan_notification,
    running_notification, running_state, session_reference, spawned, sub_agent_tool_update,
};
use serde_json::{Map, from_slice, json, to_vec};
use std::borrow::Cow;

#[test]
fn a_streamed_patch_only_applies_to_its_exact_base() -> serde_json::Result<()> {
    let mut source = conversation();
    source.apply_event(&agent_chunk("reply", "hello"));
    let mut replica: Conversation = from_slice(&to_vec(&source)?)?;
    let before = (source.id(), source.revision());
    source.apply_event(&agent_chunk("reply", "λ"));
    let first = source.patch_since(Some(before));
    assert_eq!(first.items, []);
    assert!(Conversation::try_from(first.clone()).is_err());
    let mut incomplete = source.patch_since(None);
    incomplete.items.clear();
    assert!(!replica.apply_patch(incomplete));
    assert_eq!(text(&replica, 0), "hello");
    let middle = (source.id(), source.revision());
    source.apply_event(&agent_chunk("reply", "!"));
    let second = source.patch_since(Some(middle));
    assert!(!replica.apply_patch(second.clone()));
    assert_eq!(text(&replica, 0), "hello");
    assert!(replica.apply_patch(from_slice(&to_vec(&first)?)?));
    assert!(!replica.apply_patch(first.clone()));
    assert!(replica.apply_patch(second));
    assert!(!replica.apply_patch(first));
    assert_eq!(replica.items(), source.items());
    assert_eq!(source.patch_since(Some(before)).items, source.items());
    let current = (source.id(), source.revision());
    source.apply_event(&agent_message("reply", "replacement"));
    assert_eq!(source.patch_since(Some(current)).items, source.items());
    let snapshot: Conversation = from_slice(&to_vec(&replica)?)?;
    assert_eq!(replica, snapshot);
    Ok(())
}

#[test]
fn shared_history_and_edits_hide_tool_payloads_and_attachments_recursively() -> serde_json::Result<()> {
    let mut source = with_sub_agent(spawn().title("Explore").raw_input(json!("secret input")));
    let private =
        acp::ToolCallUpdate::new("read").title("Read").kind(acp::ToolKind::Read).raw_output(json!("secret output"));
    source.apply_event(&sub_agent_tool_update("child", private.clone()));
    let file = acp::EmbeddedResource::new(acp::EmbeddedResourceResource::TextResourceContents(
        acp::TextResourceContents::new("secret file", "file:///a"),
    ));
    let meta = || Map::from_iter([("private".into(), json!("secret metadata"))]);
    let visible = acp::TextContent::new("visible").annotations(acp::Annotations::new().meta(meta()));
    source.apply_event(&update(testing::user_message(
        "user",
        vec![acp::ContentBlock::Text(visible), acp::ContentBlock::Resource(file)],
    )));
    let cost = acp::Cost::new(0.5, "USD").meta(meta());
    source.apply_event(&update(acp::SessionUpdate::UsageUpdate(acp::UsageUpdate::new().cost(cost))));
    let patch = source.patch_since(None).for_sharing();
    assert!(!serde_json::to_string(&patch)?.contains("secret"));
    let mut replica = conversation();
    assert!(replica.apply_patch(patch));
    assert_eq!(tool(&replica, 0).raw_input(), "");
    assert_eq!(first_tool_call(sub_agent(&replica)).kind(), &acp::ToolKind::Read);
    assert_eq!(first_tool_call(sub_agent(&replica)).raw_output(), None);
    assert_eq!(text(&replica, 1), "visible\n[Resource: file:///a]");
    let previous = (source.id(), source.revision());
    source.apply_event(&sub_agent_tool_update("child", private.title("Updated")));
    let patch = source.patch_since(Some(previous)).for_sharing();
    assert!(!serde_json::to_string(&patch)?.contains("secret"));
    assert!(replica.apply_patch(from_slice(&to_vec(&patch)?)?));
    assert_eq!(first_tool_call(sub_agent(&replica)).title(), "Updated");
    assert_eq!(first_tool_call(sub_agent(&replica)).raw_output(), None);
    assert!(first_tool_call(sub_agent(&source)).raw_output().is_some());
    Ok(())
}

#[test]
fn oversized_items_are_shortened_to_their_limit_and_others_are_untouched() {
    let output = |length: usize| acp::ToolCallUpdate::new("read").title("Read").raw_output(json!("λ".repeat(length)));
    let mut source = with_sub_agent(spawn());
    source.apply_event(&sub_agent_tool_update("child", output(100_000)));
    source.apply_event(&tool_update(output(100_000)));
    source.apply_event(&tool_update(acp::ToolCallUpdate::new("small").title("Small").raw_output(json!("kept"))));
    let lines = vec!["x"; 50_000];
    source.apply_event(&tool_update(acp::ToolCallUpdate::new("lines").title("Lines").raw_output(json!(lines))));
    source.apply_event(&agent_message("reply", &"long ".repeat(30_000)));

    let patch = source.patch_since(None).shorten(100_000, 100_000);
    assert!(patch.items.iter().all(|item| item.encoded_len() <= 100_000));
    assert_eq!(patch.items[2], source.items()[2]);
    let replica = Conversation::try_from(patch).expect("a snapshot");
    let shown = |tool: &ToolCall| tool.raw_output().and_then(|output| output.as_str().map(str::to_owned));
    for tool in [first_tool_call(sub_agent(&replica)), tool(&replica, 1)] {
        assert!(shown(tool).is_some_and(|text| text.starts_with('λ') && text.ends_with("… [shortened]")));
    }
    assert_eq!((tool(&replica, 3).title(), tool(&replica, 3).raw_output()), ("Lines", None));
    assert!(text(&replica, 4).ends_with("… [shortened]"));
}

#[test]
fn a_replica_forwards_only_the_latest_edit_in_a_long_transcript() -> serde_json::Result<()> {
    let mut source = conversation();
    for index in 0..4096 {
        source.apply_event(&agent_message(&index.to_string(), "unchanged"));
    }
    let mut replica: Conversation = from_slice(&to_vec(&source)?)?;
    let previous = (source.id(), source.revision());
    source.apply_event(&agent_chunk("123", "!"));
    source.apply_event(&agent_chunk("123", "?"));
    replica.apply_patch(source.patch_since(Some(previous)));
    assert_eq!(replica.patch_since(Some(previous)).items, &source.items()[123..124]);
    assert_eq!(replica.patch_since(Some((source.id(), source.revision()))).items, []);
    Ok(())
}

#[test]
fn a_patch_carries_only_changed_items_and_replaces_old_generations() -> serde_json::Result<()> {
    let mut source = conversation();
    source.apply_event(&agent_message("first", "Hello"));
    source.apply_event(&agent_message("second", "Unchanged"));
    let mut replica: Conversation = from_slice(&to_vec(&source)?)?;
    source.apply_event(&agent_chunk("first", "!"));
    source.apply_event(&agent_message("third", "New"));
    let patch = source.patch_since(Some((replica.id(), replica.revision())));
    assert_eq!(patch.items.len(), 2);
    replica.apply_patch(from_slice(&to_vec(&patch)?)?);
    assert_eq!(text(&replica, 0), "Hello!");
    assert_eq!(text(&replica, 1), "Unchanged");
    assert_eq!(text(&replica, 2), "New");
    assert_eq!(source.patch_since(Some((replica.id(), replica.revision()))).items, []);
    source.clear();
    source.apply_event(&agent_message("first", "Replaced"));
    replica.apply_patch(source.patch_since(Some((replica.id(), replica.revision()))));
    assert_eq!(replica.items().len(), 1);
    assert_eq!(text(&replica, 0), "Replaced");
    Ok(())
}

#[test]
fn a_patch_orders_and_deduplicates_edits_and_keeps_all_items_sealed_together() {
    let mut source = conversation();
    source.apply_event(&running());
    source.apply_event(&agent_message("first", "A"));
    source.apply_event(&agent_message("second", "B"));
    let before = (source.id(), source.revision());
    source.apply_event(&agent_chunk("second", "2"));
    source.apply_event(&agent_chunk("first", "1"));
    source.apply_event(&agent_chunk("first", "!"));
    assert_eq!(source.patch_since(Some(before)).items, source.items());
    let before = (source.id(), source.revision());
    source.apply_event(&idle(None));
    assert!(source.items().iter().all(|item| !item.is_open()));
    let patch = source.patch_since(Some(before));
    assert_eq!(patch.items, source.items());
}

#[test]
fn a_replica_built_from_patches_still_takes_events_for_its_items() -> serde_json::Result<()> {
    let mut source = conversation();
    source.apply_event(&agent_message("first", "Hello"));
    source.apply_event(&tool_update(acp::ToolCallUpdate::new("read").title("Read")));
    let mut replica: Conversation = from_slice(&to_vec(&source)?)?;
    replica.apply_event(&agent_chunk("first", "!"));
    replica.apply_event(&tool_update(acp::ToolCallUpdate::new("read").title("Read file")));
    assert_eq!(replica.items().len(), 2);
    assert_eq!(text(&replica, 0), "Hello!");
    assert_eq!(tool(&replica, 1).title(), "Read file");
    Ok(())
}

#[test]
fn a_tool_call_with_a_sub_agent_keeps_its_wire_form_across_a_round_trip() -> serde_json::Result<()> {
    let mut source = with_sub_agent(spawn());
    source.apply_event(&sub_agent_tool_call("child", "early"));
    let sent = to_vec(&source)?;
    let replica: Conversation = from_slice(&sent)?;
    assert_eq!(to_vec(&replica)?, sent);
    assert_eq!(sub_agent(&replica).status(), sub_agent(&source).status());
    assert_eq!(first_tool_call(sub_agent(&replica)).id(), "early");
    Ok(())
}

#[test]
fn cancelling_a_wire_replica_seals_child_tools_at_a_new_revision() -> serde_json::Result<()> {
    let mut source = with_sub_agent(spawn());
    source.apply_event(&sub_agent_tool_call("child", "early"));
    let mut replica: Conversation = from_slice(&to_vec(&source)?)?;
    let before = sub_agent(&replica).items()[0].revision();
    replica.cancel_pending();
    let child = sub_agent(&replica);
    assert_eq!(first_tool_call(child).status, ToolStatus::Cancelled);
    assert!(!child.items()[0].is_open());
    assert!(child.items()[0].revision() > before);
    Ok(())
}

#[test]
fn message_ids_isolate_replacement_clearing_and_chunks() {
    let mut conversation = conversation();
    conversation.apply_event(&agent_message("a", "first"));
    conversation.apply_event(&agent_message("b", "second"));
    conversation.apply_event(&agent_chunk("a", "!"));
    assert_eq!(text(&conversation, 0), "first!");
    assert_eq!(text(&conversation, 1), "second");

    let revision = conversation.items()[0].revision();
    conversation.apply_event(&agent_message("a", "replacement"));
    assert!(conversation.items()[0].revision() > revision);
    conversation.apply_event(&update(acp::SessionUpdate::AgentMessage(acp::AgentMessage::new("a"))));
    assert_eq!(text(&conversation, 0), "replacement");
    conversation.apply_event(&update(acp::SessionUpdate::AgentMessage(
        acp::AgentMessage::new("a").content(MaybeUndefined::Null),
    )));
    assert_eq!(text(&conversation, 0), "");
    conversation.apply_event(&update(acp::SessionUpdate::AgentMessage(acp::AgentMessage::new("b").content(vec![]))));
    assert_eq!(text(&conversation, 1), "");
}

#[test]
fn a_later_version_of_an_artifact_takes_the_place_of_the_one_shown() {
    let mut conversation = conversation();
    conversation.apply_event(&artifact_submitted("session", 1));
    conversation.apply_event(&on_session("session", message_chunk("m1", "Done.")));
    conversation.apply_event(&artifact_submitted("session", 2));
    let replaced = conversation.revision();
    conversation.apply_event(&artifact_submitted("session", 2));

    let [artifact, message] = conversation.items() else { panic!("{:?}", conversation.items()) };
    let ConversationContent::Artifact(shown) = artifact.content() else { panic!("{artifact:?}") };
    assert_eq!(shown, &testing::pricing_artifact(2).into());
    assert_eq!((artifact.revision(), artifact.state()), (replaced, ItemState::Sealed));
    assert_eq!(conversation.revision(), replaced, "a version already shown changes nothing");
    assert!(message.revision() < replaced);
}

#[test]
fn streamed_text_merges_into_one_block_and_other_blocks_follow_it() {
    let mut conversation = conversation();
    conversation.apply_event(&agent_chunk("reply", "Hel"));
    let first_revision = conversation.items()[0].revision();
    conversation.apply_event(&agent_chunk("reply", "lo"));
    conversation.apply_event(&agent_chunk("reply", ""));

    assert_eq!(conversation.items().len(), 1);
    assert_eq!(conversation.items()[0].state(), ItemState::Open);
    assert!(conversation.items()[0].revision() > first_revision);
    assert_eq!(conversation.items()[0].content(), &ConversationContent::Assistant(vec!["Hello".into()]));

    let image = acp::ContentBlock::Image(acp::ImageContent::new("data", "image/png"));
    conversation
        .apply_event(&update(acp::SessionUpdate::AgentMessageChunk(acp::ContentChunk::new(image.clone(), "reply"))));
    conversation.apply_event(&agent_chunk("reply", "after"));
    assert_eq!(
        conversation.items()[0].content(),
        &ConversationContent::Assistant(vec!["Hello".into(), image, "after".into()])
    );
    assert_eq!(text(&conversation, 0), "Hello\n[Image content]\nafter");
}

#[test]
fn remote_user_resources_render_as_references_but_keep_their_blocks() {
    let mut conversation = conversation();
    let resource =
        acp::ContentBlock::Resource(acp::EmbeddedResource::new(acp::EmbeddedResourceResource::TextResourceContents(
            acp::TextResourceContents::new("file-body-sentinel", "file:///large.rs"),
        )));
    conversation.apply_event(&update(acp::SessionUpdate::UserMessage(
        acp::UserMessage::new("user").content(vec![resource.clone()]),
    )));
    assert_eq!(text(&conversation, 0), "[Resource: file:///large.rs]");
    assert_eq!(conversation.items()[0].content(), &ConversationContent::User(vec![resource.clone()]));

    conversation
        .apply_event(&update(acp::SessionUpdate::UserMessageChunk(acp::ContentChunk::new(resource, "chunked"))));
    assert_eq!(text(&conversation, 1), "[Resource: file:///large.rs]");
}

#[test]
fn user_messages_appear_once_the_agent_inserts_them_and_are_keyed_by_message_id() {
    let mut conversation = conversation();
    conversation.apply_event(&running());
    assert_eq!(conversation.items(), []);

    conversation.apply_event(&user_message("user", "prompt"));
    conversation.apply_event(&user_message("user", "prompt"));
    conversation
        .apply_event(&update(acp::SessionUpdate::UserMessageChunk(acp::ContentChunk::new(" tail".into(), "user"))));
    assert_eq!(conversation.items().len(), 1);
    assert_eq!(text(&conversation, 0), "prompt tail");
    assert_eq!(conversation.items()[0].message_id(), Some(&acp::MessageId::new("user")));
}

#[test]
fn a_user_message_stays_open_until_its_turn_ends() {
    let mut conversation = conversation();
    conversation.apply_event(&running());
    conversation.apply_event(&user_message("user", "prompt"));
    assert!(conversation.items()[0].is_open());

    conversation.apply_event(&idle(None));
    assert!(!conversation.items()[0].is_open());
}

#[test]
fn first_tool_update_creates_and_later_patches_replace_or_clear() {
    let mut conversation = conversation();
    conversation.apply_event(&tool_update(
        acp::ToolCallUpdate::new("tool")
            .title("Bash")
            .raw_input(json!({"command":"first"}))
            .raw_output(json!({"exitCode": 0}))
            .status(acp::ToolCallStatus::Completed),
    ));
    conversation.apply_event(&tool_update(acp::ToolCallUpdate::new("tool")));
    assert_eq!(tool(&conversation, 0).title(), "Bash");

    conversation.apply_event(&tool_update(acp::ToolCallUpdate::new("tool").raw_input(json!({"command":"second"}))));
    assert_eq!(tool(&conversation, 0).bash_command(), Some("second"));
    assert_eq!(tool(&conversation, 0).raw_output(), Some(&json!({"exitCode": 0})));

    conversation.apply_event(&tool_update(
        acp::ToolCallUpdate::new("tool")
            .title(MaybeUndefined::Null)
            .raw_input(MaybeUndefined::Null)
            .raw_output(MaybeUndefined::Null),
    ));
    assert_eq!(conversation.items().len(), 1);
    assert_eq!(tool(&conversation, 0).title(), "");
    assert_eq!(tool(&conversation, 0).raw_input(), "");
    assert!(tool(&conversation, 0).raw_output().is_none());
}

#[test]
fn tool_content_chunks_append_but_updates_replace() {
    let mut conversation = conversation();
    let content = || acp::ToolCallContent::Content(Box::new(acp::Content::new("output")));
    conversation.apply_event(&tool_chunk("tool", content()));
    conversation.apply_event(&tool_chunk("tool", content()));
    assert_eq!(tool(&conversation, 0).content().len(), 2);

    conversation.apply_event(&tool_update(acp::ToolCallUpdate::new("tool").content(vec![content()])));
    assert_eq!(tool(&conversation, 0).content().len(), 1);

    conversation.apply_event(&tool_update(acp::ToolCallUpdate::new("tool").content(MaybeUndefined::Null)));
    assert_eq!(tool(&conversation, 0).content(), []);
}

#[test]
fn tool_kind_status_and_metadata_follow_patch_semantics() {
    let mut conversation = conversation();
    let update: acp::ToolCallUpdate = serde_json::from_value(json!({
        "toolCallId": "tool", "kind": "execute", "rawInput": {"command": "ls"},
        "status": "completed", "_meta": {"display_value": "done"}
    }))
    .unwrap();
    conversation.apply_event(&tool_update(update));
    conversation.apply_event(&tool_update(acp::ToolCallUpdate::new("tool")));
    assert_eq!(tool(&conversation, 0).kind(), &acp::ToolKind::Execute);
    assert_eq!(tool(&conversation, 0).bash_command(), None);
    assert_eq!(tool(&conversation, 0).display_value(), Some("done"));
    assert_eq!(tool(&conversation, 0).status, ToolStatus::Success);

    conversation.apply_event(&tool_update(
        acp::ToolCallUpdate::new("tool")
            .kind(MaybeUndefined::Null)
            .status(MaybeUndefined::Null)
            .meta(MaybeUndefined::Null),
    ));
    assert_eq!(tool(&conversation, 0).kind(), &acp::ToolKind::Other);
    assert_eq!(tool(&conversation, 0).bash_command(), None);
    assert_eq!(tool(&conversation, 0).display_value(), None);
    assert_eq!(tool(&conversation, 0).status, ToolStatus::Running);
}

#[test]
fn tool_items_seal_at_a_terminal_status_or_the_end_of_the_turn() {
    let mut conversation = conversation();
    conversation.apply_event(&running());
    let update = acp::ToolCallUpdate::new("read").title("Read file").raw_input(json!({"path": "src/lib.rs"}));
    conversation.apply_event(&tool_update(update.clone()));
    conversation.apply_event(&tool_update(update));
    conversation.apply_event(&tool_update(acp::ToolCallUpdate::new("edit").title("Edit file")));
    assert_eq!(conversation.items().len(), 2);
    assert!(conversation.items().iter().all(|item| item.state() == ItemState::Open));

    conversation.apply_event(&tool_update(acp::ToolCallUpdate::new("read").status(acp::ToolCallStatus::Completed)));
    assert_eq!(conversation.items()[0].state(), ItemState::Sealed);
    assert_eq!(conversation.items()[1].state(), ItemState::Open);

    conversation.apply_event(&idle(None));
    assert_eq!(conversation.items()[1].state(), ItemState::Sealed);
    assert_eq!(tool(&conversation, 1).status, ToolStatus::Success);
}

#[test]
fn diffs_keep_their_patch_and_follow_patch_semantics() {
    let patch =
        "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1 @@\n-before\n+after\n";
    let change = || acp::DiffChange::modify(acp::AbsolutePath::new("/workspace/src/lib.rs"));
    let mut conversation = conversation();
    conversation.apply_event(&tool_update(
        acp::ToolCallUpdate::new("edit")
            .title("Edit files")
            .content(vec![acp::Diff::patch(patch, vec![change()]).into()]),
    ));
    let diff = tool(&conversation, 0).diffs().next().unwrap();
    assert_eq!(diff.patch.as_ref().unwrap().text, patch);
    assert_eq!(diff.changes, [change()]);

    conversation.apply_event(&tool_chunk("edit", acp::Diff::new(vec![change()]).into()));
    assert_eq!(tool(&conversation, 0).diffs().count(), 2);
    conversation.apply_event(&tool_update(acp::ToolCallUpdate::new("edit")));
    assert_eq!(tool(&conversation, 0).diffs().count(), 2);
    conversation.apply_event(&tool_update(acp::ToolCallUpdate::new("edit").content(vec![])));
    assert!(tool(&conversation, 0).diffs().next().is_none());
}

#[test]
fn a_turn_runs_from_a_running_state_to_the_next_idle_state() {
    let mut conversation = conversation();
    assert_eq!(conversation.turn(), TurnPhase::Idle);

    conversation.apply_event(&running());
    assert_eq!(conversation.turn(), TurnPhase::Running);
    conversation.apply_event(&running());
    assert_eq!(conversation.turn(), TurnPhase::Running);

    let finished = conversation.apply_event(&idle(Some(acp::StopReason::EndTurn)));
    assert_eq!(finished, Some(TurnFinished { stop_reason: Some(acp::StopReason::EndTurn) }));
    assert_eq!(conversation.turn(), TurnPhase::Idle);
    assert_eq!(conversation.apply_event(&idle(None)), None, "a second idle ends nothing");
}

#[test]
fn a_cancelled_turn_keeps_its_output_and_cancels_running_tools() {
    let mut conversation = conversation();
    conversation.apply_event(&running());
    conversation.apply_event(&tool_update(acp::ToolCallUpdate::new("tool").title("Bash")));
    conversation.apply_event(&agent_chunk("reply", "final output"));

    let finished = conversation.apply_event(&idle(Some(acp::StopReason::Cancelled)));

    assert_eq!(finished, Some(TurnFinished { stop_reason: Some(acp::StopReason::Cancelled) }));
    assert_eq!(tool(&conversation, 0).status, ToolStatus::Cancelled);
    assert_eq!(text(&conversation, 1), "final output");
}

#[test]
fn sub_agent_tool_calls_merge_upserts_like_top_level_tools() {
    let mut conversation = with_sub_agent(spawn());
    assert!(sub_agent(&conversation).tool_calls().next().is_none(), "a started sub-agent shows before its tools");

    let mut display = serde_json::Map::new();
    display.insert("display_value".into(), "ls (exit 0)".into());
    for update in [
        acp::ToolCallUpdate::new("bash").title("Bash").name("coding__bash").status(acp::ToolCallStatus::InProgress),
        acp::ToolCallUpdate::new("bash").raw_input(json!({"command": "ls"})),
        acp::ToolCallUpdate::new("bash").title("Ran").status(acp::ToolCallStatus::Completed).meta(display),
        acp::ToolCallUpdate::new("grep").title("Grep").name("coding__grep").status(acp::ToolCallStatus::InProgress),
    ] {
        conversation.apply_event(&sub_agent_tool_update("child", update));
    }

    let calls: Vec<_> = sub_agent(&conversation).tool_calls().collect();
    let [bash, grep] = calls.as_slice() else { panic!("two sub-agent tools") };
    assert_eq!((bash.title(), bash.status), ("Ran", ToolStatus::Success));
    assert_eq!((bash.bash_command(), bash.display_value()), (Some("ls"), Some("ls (exit 0)")));
    assert_eq!((grep.title(), grep.status), ("Grep", ToolStatus::Running));

    conversation.apply_event(&idle(Some(acp::StopReason::Cancelled)));

    assert_eq!(sub_agent(&conversation).status(), Some(ToolStatus::Cancelled));
    let statuses: Vec<_> = sub_agent(&conversation).tool_calls().map(|call| call.status).collect();
    assert_eq!(statuses, [ToolStatus::Success, ToolStatus::Cancelled]);
}

#[test]
fn sub_agent_sessions_are_tracked_once_a_tool_call_refers_to_them() {
    let mut conversation = conversation();
    conversation.apply_event(&running());
    conversation.apply_event(&tool_update(spawn()));
    conversation.apply_event(&announce(acp::SubagentUpdate::new("child").state(running_state())));
    conversation.apply_event(&sub_agent_tool_call("child", "early"));
    assert!(!tracks(&conversation, "child"), "a sub-agent no tool call refers to is not shown");

    conversation.apply_event(&session_reference("session", "spawn", "child").into());
    assert!(tracks(&conversation, "child"));
    assert_eq!(sub_agent(&conversation).title(), Some("explorer"));
    assert_eq!(first_tool_call(sub_agent(&conversation)).id(), "early", "it keeps what it did before the reference");

    let finished = conversation.apply_event(&idle_notification("child", Some(acp::StopReason::EndTurn)).into());
    assert_eq!(finished, None, "a sub-agent going idle does not finish the parent's turn");
    assert_eq!(conversation.turn(), TurnPhase::Running);
    assert_eq!(sub_agent(&conversation).status(), Some(ToolStatus::Success));
}

#[test]
fn a_reference_that_arrives_before_its_announcement_still_links_the_sub_agent() {
    let mut conversation = conversation();
    conversation.apply_event(&running());
    conversation.apply_event(&tool_update(spawn()));
    conversation.apply_event(&session_reference("session", "spawn", "child").into());
    assert!(!tracks(&conversation, "child"), "a reference alone does not invent a sub-agent");

    conversation.apply_event(&announce(acp::SubagentUpdate::new("child").state(running_state())));

    assert!(tracks(&conversation, "child"));
    assert_eq!(sub_agent(&conversation).status(), Some(ToolStatus::Running));
}

#[test]
fn sub_agent_stop_reasons_set_its_status() {
    for (stop_reason, expected) in [
        (acp::StopReason::EndTurn, ToolStatus::Success),
        (acp::StopReason::Cancelled, ToolStatus::Cancelled),
        (acp::ErrorStopReason::new().into(), ToolStatus::Failed),
        (acp::StopReason::Refusal, ToolStatus::Failed),
    ] {
        let mut conversation = with_sub_agent(spawn());
        conversation.apply_event(&announce(acp::SubagentUpdate::new("child").state(idle_state(stop_reason))));

        assert_eq!(sub_agent(&conversation).status(), Some(expected));
    }
}

#[test]
fn a_sub_agent_follows_its_latest_report_from_either_session() {
    let mut conversation = conversation();
    conversation.apply_event(&running());
    conversation.apply_event(&tool_update(spawn()));
    spawn_sub_agent(&mut conversation, "spawn", acp::SubagentUpdate::new("child").state(idle_state(None)));
    assert_eq!(sub_agent(&conversation).status(), Some(ToolStatus::Success), "a child may be announced already idle");

    conversation.apply_event(&idle_notification("child", Some(acp::StopReason::Cancelled)).into());
    assert_eq!(sub_agent(&conversation).status(), Some(ToolStatus::Cancelled));

    let patch = acp::SubagentUpdate::new("child").title("reviewer").state(running_state());
    conversation.apply_event(&update(acp::SessionUpdate::SubagentUpdate(patch)));
    let agent = sub_agent(&conversation);
    assert_eq!(
        (agent.title(), agent.status()),
        (Some("reviewer"), Some(ToolStatus::Running)),
        "only the first names its tool"
    );
}

#[test]
fn a_withdrawn_sub_agent_report_leaves_its_work_unconfirmed() {
    let mut conversation = with_sub_agent(spawn());
    conversation.apply_event(&announce(acp::SubagentUpdate::new("child").state(idle_state(None))));

    conversation.apply_event(&announce(acp::SubagentUpdate::new("child").state(MaybeUndefined::Null)));

    assert_eq!(sub_agent(&conversation).status(), None, "a cleared report is not a finished outcome");
}

#[test]
fn a_sub_agent_in_an_unknown_state_is_not_presented_as_running() {
    let mut conversation = with_sub_agent(background_spawn());

    conversation.apply_event(&on_session(
        "child",
        acp::SessionUpdate::StateUpdate(acp::StateUpdate::Unknown(acp::UnknownStateUpdate::new())),
    ));

    assert_eq!(sub_agent(&conversation).status(), None);
    assert!(!conversation.any_running());
}

#[test]
fn losing_the_connection_unconfirms_running_sub_agents() {
    let mut conversation = with_sub_agent(background_spawn());
    conversation.apply_event(&idle(Some(acp::StopReason::EndTurn)));

    conversation.apply_event(&AcpEvent::ConnectionClosed);

    assert_eq!(sub_agent(&conversation).status(), None);
    assert!(!conversation.any_running());
    assert_eq!(conversation.items()[0].state(), ItemState::Open, "a fresh report after reconnecting may still land");
}

#[test]
fn resuming_unconfirms_replayed_sub_agent_work_until_a_fresh_report() {
    let mut conversation = with_sub_agent(background_spawn());
    start_sub_agent(&mut conversation, "spawn", "finished");
    conversation.apply_event(&idle_notification("finished", Some(acp::StopReason::EndTurn)).into());
    conversation.apply_event(&idle(Some(acp::StopReason::EndTurn)));

    conversation.unconfirm_sub_agents();

    let statuses: Vec<_> = tool(&conversation, 0).sub_agents.iter().map(SubAgent::status).collect();
    assert_eq!(statuses, [None, Some(ToolStatus::Success)], "recorded outcomes stay visible");
    assert_eq!(conversation.items()[0].state(), ItemState::Open);

    conversation.apply_event(&running_notification("child").into());
    assert_eq!(sub_agent(&conversation).status(), Some(ToolStatus::Running));
}

#[test]
fn a_sub_agent_announced_without_state_keeps_its_spawn_open_past_the_turn() {
    let mut conversation = conversation();
    conversation.apply_event(&running());
    conversation.apply_event(&tool_update(background_spawn()));
    spawn_sub_agent(&mut conversation, "spawn", acp::SubagentUpdate::new("child"));

    conversation.apply_event(&idle(Some(acp::StopReason::EndTurn)));

    assert_eq!(sub_agent(&conversation).status(), None, "announcing a child does not imply it is running");
    assert_eq!(conversation.items()[0].state(), ItemState::Open);
}

#[test]
fn events_for_other_sessions_are_ignored() {
    let mut conversation = conversation();
    let revision = conversation.revision();

    conversation.apply_event(&agent_message_on("other", "a", "elsewhere"));
    conversation.apply_event(&running_notification("other").into());

    assert_eq!((conversation.items(), conversation.turn()), ([].as_slice(), TurnPhase::Idle));
    assert_eq!(conversation.revision(), revision);
}

#[test]
fn reset_starts_over_as_another_sessions_conversation() {
    let mut conversation = conversation();
    conversation.apply_event(&agent_message("a", "before"));

    conversation.reset("next");
    conversation.apply_event(&agent_message("b", "stale"));
    conversation.apply_event(&agent_message_on("next", "c", "after"));

    assert_eq!(conversation.session_id(), &acp::SessionId::new("next"));
    assert_eq!(conversation.items().len(), 1);
    assert_eq!(text(&conversation, 0), "after");
}

#[test]
fn a_sub_agent_repeating_its_idle_state_changes_nothing() {
    let mut conversation = with_sub_agent(background_spawn());
    start_sub_agent(&mut conversation, "spawn", "second");

    let announced_idle = announce(acp::SubagentUpdate::new("child").state(idle_state(acp::StopReason::EndTurn)));
    assert!(changes(&mut conversation, &announced_idle));
    assert!(!changes(&mut conversation, &idle_notification("child", Some(acp::StopReason::EndTurn)).into()));
    assert!(!changes(&mut conversation, &announced_idle));

    assert_eq!(sub_agent(&conversation).status(), Some(ToolStatus::Success));
    assert_eq!(conversation.items()[0].state(), ItemState::Open, "the second sub-agent keeps the spawn open");
}

#[test]
fn nested_sub_agents_attach_to_the_tool_call_that_spawned_them() {
    let mut conversation = with_sub_agent(spawn());
    conversation.apply_event(&sub_agent_tool_update("child", acp::ToolCallUpdate::new("child-spawn")));
    conversation.apply_event(&announced("child", acp::SubagentUpdate::new("grandchild").state(running_state())).into());
    conversation.apply_event(&sub_agent_tool_update("grandchild", acp::ToolCallUpdate::new("grep").title("Grep")));
    conversation.apply_event(&session_reference("child", "child-spawn", "grandchild").into());

    let grandchild = &first_tool_call(sub_agent(&conversation)).sub_agents[0];
    assert_eq!(*grandchild.session_id(), acp::SessionId::new("grandchild"));
    assert_eq!(first_tool_call(grandchild).title(), "Grep");
    assert!(tracks(&conversation, "grandchild"));

    conversation.apply_event(&announced("child", acp::SubagentUpdate::new("orphan").state(running_state())).into());
    assert!(!tracks(&conversation, "orphan"), "a nested sub-agent of an unknown tool is not tracked");
}

#[test]
fn a_sub_agent_keeps_its_own_transcript() {
    let mut conversation = with_sub_agent(spawn());
    conversation.apply_event(&on_session(
        "child",
        acp::SessionUpdate::SessionMessage(
            acp::SessionMessage::new("task")
                .sender_session_id(acp::SessionId::new("session"))
                .content(vec!["Find the bug".into()]),
        ),
    ));
    conversation.apply_event(&on_session(
        "child",
        acp::SessionUpdate::AgentMessage(acp::AgentMessage::new("reply").content(vec!["Found it".into()])),
    ));
    conversation.apply_event(&sub_agent_tool_call("child", "grep"));

    let items = sub_agent(&conversation).items();
    let transcript: Vec<_> = items.iter().map(|item| item.text().map(Cow::into_owned)).collect();
    assert_eq!(transcript, [Some("Find the bug".to_string()), Some("Found it".to_string()), None]);
    assert_eq!(conversation.items().len(), 1, "the sub-agent's transcript stays out of the parent's");
}

#[test]
fn a_sub_agent_context_clear_leaves_the_parent_alone() {
    let mut conversation = with_sub_agent(spawn());
    conversation.apply_event(&sub_agent_tool_call("child", "grep"));

    conversation.apply_event(&AcpEvent::ContextCleared(ContextClearedParams { session_id: "child".into() }));
    assert_eq!(conversation.items().len(), 1);
    assert_eq!(sub_agent(&conversation).items(), [], "the child's own transcript is cleared");
    assert!(tracks(&conversation, "child"));

    conversation.apply_event(&AcpEvent::ContextCleared(ContextClearedParams { session_id: "session".into() }));
    assert_eq!(conversation.items(), []);
    assert!(!tracks(&conversation, "child"));
}

#[test]
fn background_sub_agents_outlive_the_turn_that_spawned_them() {
    let mut conversation = with_sub_agent(background_spawn());
    conversation.apply_event(&idle(Some(acp::StopReason::EndTurn)));

    assert_eq!(conversation.items()[0].state(), ItemState::Open, "the spawn stays live for its running sub-agent");
    assert_eq!(sub_agent(&conversation).status(), Some(ToolStatus::Running));

    conversation.apply_event(&sub_agent_tool_call("child", "grep"));
    conversation.apply_event(&idle_notification("child", Some(acp::StopReason::EndTurn)).into());
    conversation.apply_event(&sub_agent_tool_update(
        "child",
        acp::ToolCallUpdate::new("grep").status(acp::ToolCallStatus::Completed),
    ));

    assert_eq!(sub_agent(&conversation).status(), Some(ToolStatus::Success));
    assert_eq!(sub_agent(&conversation).tool_calls().count(), 1);
    assert_eq!(conversation.items()[0].state(), ItemState::Sealed);
}

#[test]
fn cancelling_while_idle_stops_background_sub_agents() {
    let mut conversation = with_sub_agent(background_spawn());
    conversation.apply_event(&idle(Some(acp::StopReason::EndTurn)));

    let finished = conversation.apply_event(&idle(Some(acp::StopReason::Cancelled)));

    assert_eq!(finished, None, "no turn was running");
    assert_eq!(sub_agent(&conversation).status(), Some(ToolStatus::Cancelled));
    assert_eq!(conversation.items()[0].state(), ItemState::Sealed);
}

#[test]
fn a_running_state_while_idle_starts_a_turn_that_thinks_until_it_responds() {
    let mut conversation = conversation();
    conversation.apply_event(&running());
    assert_eq!(conversation.turn(), TurnPhase::Running);
    assert_eq!(conversation.activity(), Activity::Thinking);

    conversation.apply_event(&update(acp::SessionUpdate::StateUpdate(acp::StateUpdate::RequiresAction(
        acp::RequiresActionStateUpdate::new(),
    ))));
    conversation.apply_event(&running());
    assert_eq!(conversation.activity(), Activity::Responding, "running again resumes a turn already underway");

    assert!(conversation.apply_event(&idle(None)).is_some());
    assert!(conversation.turn().is_idle());
    assert_eq!(conversation.activity(), Activity::Idle);
}

#[test]
fn replayed_history_does_not_start_activity() {
    let mut conversation = conversation();
    conversation.apply_event(&idle(None));
    conversation.apply_event(&agent_message("history", "saved response"));
    conversation.apply_event(&agent_chunk("history", " tail"));

    assert!(conversation.turn().is_idle());
    assert_eq!(conversation.activity(), Activity::Idle);
    assert_eq!(text(&conversation, 0), "saved response tail");
}

#[test]
fn thoughts_are_items_keyed_by_message_id_and_drive_thinking() {
    let mut conversation = conversation();
    conversation.apply_event(&running());
    conversation.apply_event(&thought_chunk("thought", "first\n"));
    conversation.apply_event(&thought_chunk("thought", "second"));
    assert_eq!(conversation.activity(), Activity::Thinking);
    assert_eq!(conversation.items()[0].content(), &ConversationContent::Thought(vec!["first\nsecond".into()]));

    conversation.apply_event(&thought_chunk("next", "fresh"));
    assert_eq!(text(&conversation, 1), "fresh", "a new thought is a new item");

    conversation.apply_event(&agent_chunk("reply", "answer"));
    assert_eq!(conversation.activity(), Activity::Responding);
    conversation.apply_event(&tool_update(acp::ToolCallUpdate::new("tool")));
    assert_eq!(conversation.activity(), Activity::Working);

    conversation.apply_event(&update(acp::SessionUpdate::AgentThought(
        acp::AgentThought::new("next").content(MaybeUndefined::Null),
    )));
    assert_eq!(text(&conversation, 1), "", "an upsert replaces the thought");
    conversation.apply_event(&update(acp::SessionUpdate::AgentThought(
        acp::AgentThought::new("unseen").content(MaybeUndefined::Null),
    )));
    assert_eq!(conversation.items().len(), 4, "clearing a thought that never arrived adds nothing");
}

#[test]
fn activity_after_the_turn_ends_is_ignored_until_the_next_turn() {
    let mut conversation = conversation();
    conversation.apply_event(&running());
    conversation.apply_event(&tool_update(acp::ToolCallUpdate::new("spawn").title("spawn_subagent")));
    conversation.apply_event(&idle(None));

    conversation.apply_event(&thought_chunk("late", "stray thought"));
    start_sub_agent(&mut conversation, "spawn", "late-child");
    conversation.apply_event(&compaction(acp::CompactionStatus::InProgress));

    assert_eq!(conversation.activity(), Activity::Idle);
    assert_eq!(tool(&conversation, 0).sub_agents, []);

    conversation.apply_event(&running());
    conversation.apply_event(&tool_update(acp::ToolCallUpdate::new("next-spawn").title("spawn_subagent")));
    start_sub_agent(&mut conversation, "next-spawn", "child");
    conversation.apply_event(&sub_agent_tool_call("child", "call"));
    assert_eq!(tool(&conversation, 0).sub_agents, [], "a sealed tool never changes");
    let next_spawn = tool(&conversation, conversation.items().len() - 1);
    assert_eq!(first_tool_call(&next_spawn.sub_agents[0]).id(), "call");
}

#[test]
fn compaction_is_tracked_until_it_completes_or_the_turn_ends() {
    let mut conversation = conversation();
    conversation.apply_event(&running());
    conversation.apply_event(&compaction(acp::CompactionStatus::InProgress));
    assert_eq!(conversation.activity(), Activity::Compacting);
    conversation.apply_event(&compaction(acp::CompactionStatus::Completed));
    assert_ne!(conversation.activity(), Activity::Compacting);

    conversation.apply_event(&compaction(acp::CompactionStatus::InProgress));
    conversation.apply_event(&idle(None));
    assert_ne!(conversation.activity(), Activity::Compacting);
}

#[test]
fn compaction_status_is_a_patch_and_a_new_compaction_starts_in_progress() {
    let mut conversation = conversation();
    conversation.apply_event(&running());
    conversation.apply_event(&compaction_patch(acp::CompactionUpdate::new("compaction")));
    assert_eq!(conversation.activity(), Activity::Compacting, "a new compaction starts in progress");

    conversation.apply_event(&compaction_patch(acp::CompactionUpdate::new("compaction").summary(vec!["done".into()])));
    assert_eq!(conversation.activity(), Activity::Compacting, "omitting the status leaves it unchanged");

    conversation.apply_event(&compaction(acp::CompactionStatus::Completed));
    conversation.apply_event(&compaction_patch(acp::CompactionUpdate::new("compaction").summary(vec!["more".into()])));
    assert_ne!(conversation.activity(), Activity::Compacting, "a finished compaction stays finished");

    conversation
        .apply_event(&compaction_patch(acp::CompactionUpdate::new("compaction").status(None::<acp::CompactionStatus>)));
    assert_eq!(conversation.activity(), Activity::Compacting, "null resets the status to in progress");
}

#[test]
fn plan_and_usage_updates_replace_the_previous_ones() {
    let mut conversation = conversation();
    let entry =
        |content: &str| acp::PlanEntry::new(content, acp::PlanEntryPriority::Medium, acp::PlanEntryStatus::Pending);
    conversation.apply_event(&plan_notification("session", "a", vec![entry("one")]).into());
    conversation.apply_event(&plan_notification("session", "b", vec![entry("two")]).into());
    conversation.apply_event(&update(acp::SessionUpdate::PlanUpdate(acp::PlanUpdate::new(
        acp::PlanUpdateContent::Other(acp::OtherPlanUpdateContent::new("future", "b", IndexMap::new())),
    ))));
    let plan = conversation.plan().unwrap();
    assert_eq!(plan.plan_id, acp::PlanId::new("b"));
    assert_eq!(plan.entries, [entry("two")]);

    conversation
        .apply_event(&update(acp::SessionUpdate::UsageUpdate(acp::UsageUpdate::new().used(10_u64).size(100_u64))));
    conversation
        .apply_event(&update(acp::SessionUpdate::UsageUpdate(acp::UsageUpdate::new().used(20_u64).size(100_u64))));
    assert_eq!(conversation.context_usage().and_then(|usage| usage.used.value()), Some(&20));
}

#[test]
fn a_usage_update_without_a_cost_keeps_the_last_one_until_an_update_clears_it() {
    let mut conversation = conversation();
    let usage = |used: u64| acp::UsageUpdate::new().used(used).size(100_u64);
    let spent = |conversation: &Conversation| {
        conversation.context_usage().and_then(|usage| usage.cost.value()).map(|cost| cost.amount)
    };

    conversation.apply_event(&update(acp::SessionUpdate::UsageUpdate(usage(10).cost(acp::Cost::new(2.5, "USD")))));
    conversation.apply_event(&update(acp::SessionUpdate::UsageUpdate(usage(20))));
    assert_eq!(conversation.context_usage().and_then(|usage| usage.used.value()), Some(&20));
    assert_eq!(spent(&conversation), Some(2.5), "an omitted cost is unchanged");
    assert!(!changes(&mut conversation, &update(acp::SessionUpdate::UsageUpdate(usage(20)))));

    conversation.apply_event(&update(acp::SessionUpdate::UsageUpdate(usage(20).cost(MaybeUndefined::Null))));
    assert_eq!(spent(&conversation), None, "a null cost clears it");
    conversation.apply_event(&update(acp::SessionUpdate::UsageUpdate(usage(30))));
    assert_eq!(spent(&conversation), None);
}

#[test]
fn partial_usage_updates_keep_omitted_counts_and_clear_null_counts() {
    let mut conversation = conversation();
    let usage = |usage| update(acp::SessionUpdate::UsageUpdate(usage));

    conversation.apply_event(&usage(acp::UsageUpdate::new().used(10_u64).size(100_u64)));
    conversation.apply_event(&usage(acp::UsageUpdate::new().used(20_u64)));
    assert_eq!(conversation.context_usage(), Some(&acp::UsageUpdate::new().used(20_u64).size(100_u64)));
    conversation.apply_event(&usage(acp::UsageUpdate::new().size(200_u64)));
    assert_eq!(conversation.context_usage(), Some(&acp::UsageUpdate::new().used(20_u64).size(200_u64)));
    assert!(!changes(&mut conversation, &usage(acp::UsageUpdate::new())));

    conversation.apply_event(&usage(acp::UsageUpdate::new().used(MaybeUndefined::Null)));
    assert_eq!(conversation.context_usage(), Some(&acp::UsageUpdate::new().used(MaybeUndefined::Null).size(200_u64)));

    conversation.apply_event(&usage(acp::UsageUpdate::new().size(MaybeUndefined::Null)));
    assert_eq!(
        conversation.context_usage(),
        Some(&acp::UsageUpdate::new().used(MaybeUndefined::Null).size(MaybeUndefined::Null))
    );
}

#[test]
fn clear_replaces_identity_and_resets_everything() {
    let mut conversation = conversation();
    let previous_id = conversation.id();
    conversation.apply_event(&running());
    conversation.apply_event(&user_message("user", "before"));
    conversation
        .apply_event(&update(acp::SessionUpdate::UsageUpdate(acp::UsageUpdate::new().used(10_u64).size(100_u64))));
    conversation.apply_event(&plan_notification("session", "a", vec![]).into());

    conversation.clear();

    assert_ne!(conversation.id(), previous_id);
    assert_eq!(conversation.items(), []);
    assert!(conversation.turn().is_idle(), "a running turn ends with the conversation");
    assert!(conversation.plan().is_none());
    assert!(conversation.context_usage().is_none());
}

#[test]
fn a_closed_connection_ends_the_turn() {
    let mut conversation = conversation();
    conversation.apply_event(&running());
    conversation.apply_event(&thought_chunk("thought", "pondering"));

    conversation.apply_event(&AcpEvent::ConnectionClosed);

    assert!(conversation.turn().is_idle());
    assert_eq!(conversation.activity(), Activity::Idle);
}

#[test]
fn notices_are_distinct_from_user_content() {
    let mut conversation = conversation();
    conversation.apply_event(&user_message("user", "prompt"));
    conversation.append_notice(NoticeLevel::Info, "Context cleared");

    assert!(matches!(conversation.items()[0].content(), ConversationContent::User(_)));
    assert_eq!(
        conversation.items()[1].content(),
        &ConversationContent::Notice(Notice { level: NoticeLevel::Info, text: "Context cleared".into() })
    );
}

#[test]
fn items_serialize_with_their_kind_and_protocol_content() -> serde_json::Result<()> {
    let mut conversation = conversation();
    conversation.apply_event(&running());
    conversation.apply_event(&agent_chunk("reply", "hello"));
    conversation.apply_event(&tool_update(acp::ToolCallUpdate::new("tool").title("Bash")));
    conversation.apply_event(&idle(Some(acp::StopReason::Cancelled)));
    conversation.append_notice(NoticeLevel::Error, "note");

    let items = serde_json::to_value(conversation.items())?;

    assert_eq!(
        items,
        json!([
            {
                "id": 0, "messageId": "reply", "revision": 8, "replacementRevision": 3, "state": "sealed",
                "kind": "assistant", "content": [{"type": "text", "text": "hello"}]
            },
            {
                "id": 1, "messageId": null, "revision": 8, "replacementRevision": 6, "state": "sealed", "kind": "tool",
                "content": {
                    "status": "cancelled",
                    "subAgents": [],
                    "toolCall": {"toolCallId": "tool", "title": "Bash"}
                }
            },
            {"id": 2, "messageId": null, "revision": 9, "replacementRevision": 9, "state": "sealed", "kind": "notice",
             "content": {"level": "error", "text": "note"}}
        ])
    );
    assert_eq!(serde_json::to_value(conversation.activity())?, json!("idle"));
    assert_eq!(serde_json::to_value(conversation.turn())?, json!("idle"));
    Ok(())
}

#[test]
fn revision_advances_only_when_something_observable_changes() {
    let mut conversation = conversation();
    let commands = update(acp::SessionUpdate::AvailableCommandsUpdate(acp::AvailableCommandsUpdate::new(vec![])));
    let usage = update(acp::SessionUpdate::UsageUpdate(acp::UsageUpdate::new().used(10_u64).size(100_u64)));

    assert!(!changes(&mut conversation, &commands));
    assert!(changes(&mut conversation, &agent_chunk("reply", "hello")));
    assert!(!changes(&mut conversation, &agent_chunk("reply", "")));
    assert!(changes(&mut conversation, &usage));
    assert!(!changes(&mut conversation, &usage));
    assert!(changes(&mut conversation, &running()));
    assert!(changes(&mut conversation, &tool_update(acp::ToolCallUpdate::new("tool"))));
    assert!(!changes(&mut conversation, &tool_update(acp::ToolCallUpdate::new("tool"))));

    let revision = conversation.revision();
    conversation.apply_event(&announce(acp::SubagentUpdate::new("child").state(running_state())));
    assert_eq!(conversation.revision(), revision, "a sub-agent no tool call refers to changes nothing");

    conversation.clear();
    assert!(conversation.revision() > revision, "a clear advances the revision with the new identity");
}

#[test]
fn item_revisions_come_from_the_conversation_clock() {
    let mut conversation = conversation();
    conversation.apply_event(&agent_chunk("first", "one"));
    conversation.apply_event(&agent_chunk("second", "two"));
    let seen = conversation.revision();

    conversation.apply_event(&agent_chunk("first", " more"));

    let changed: Vec<_> = conversation.items().iter().filter(|item| item.revision() > seen).collect();
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].text().as_deref(), Some("one more"));
    assert_eq!(changed[0].revision(), conversation.revision());
}

fn changes(conversation: &mut Conversation, event: &AcpEvent) -> bool {
    let revision = conversation.revision();
    conversation.apply_event(event);
    conversation.revision() != revision
}

fn text(conversation: &Conversation, index: usize) -> String {
    conversation.items()[index].text().expect("a message or notice").into_owned()
}

fn tool(conversation: &Conversation, index: usize) -> &ToolCall {
    let ConversationContent::Tool(tool) = conversation.items()[index].content() else { panic!("tool item") };
    tool
}

fn agent_message(id: &str, text: &str) -> AcpEvent {
    agent_message_on("session", id, text)
}

fn agent_message_on(session: &str, id: &str, text: &str) -> AcpEvent {
    on_session(session, acp::SessionUpdate::AgentMessage(acp::AgentMessage::new(id).content(vec![text.into()])))
}

fn agent_chunk(id: &str, text: &str) -> AcpEvent {
    update(message_chunk(id, text))
}

fn thought_chunk(id: &str, text: &str) -> AcpEvent {
    update(testing::thought_chunk(id, text))
}

fn user_message(id: &str, text: &str) -> AcpEvent {
    update(testing::user_message(id, vec![text.into()]))
}

fn tool_update(tool_call: acp::ToolCallUpdate) -> AcpEvent {
    update(acp::SessionUpdate::ToolCallUpdate(tool_call))
}

fn tool_chunk(id: &str, content: acp::ToolCallContent) -> AcpEvent {
    update(acp::SessionUpdate::ToolCallContentChunk(acp::ToolCallContentChunk::new(id, content)))
}

fn compaction(status: acp::CompactionStatus) -> AcpEvent {
    compaction_patch(acp::CompactionUpdate::new("compaction").status(status))
}

fn compaction_patch(patch: acp::CompactionUpdate) -> AcpEvent {
    update(acp::SessionUpdate::CompactionUpdate(patch))
}

fn running() -> AcpEvent {
    running_notification("session").into()
}

fn idle(stop_reason: Option<acp::StopReason>) -> AcpEvent {
    idle_notification("session", stop_reason).into()
}

fn update(update: acp::SessionUpdate) -> AcpEvent {
    on_session("session", update)
}

fn announce(update: acp::SubagentUpdate) -> AcpEvent {
    announced("session", update.title("explorer")).into()
}

fn spawn_sub_agent(conversation: &mut Conversation, spawning_tool_id: &str, update: acp::SubagentUpdate) {
    for event in spawned::<AcpEvent>("session", spawning_tool_id, update.title("explorer")) {
        conversation.apply_event(&event);
    }
}

fn start_sub_agent(conversation: &mut Conversation, spawning_tool_id: &str, session: &str) {
    spawn_sub_agent(conversation, spawning_tool_id, acp::SubagentUpdate::new(session).state(running_state()));
}

fn sub_agent_tool_call(session: &str, id: &str) -> AcpEvent {
    sub_agent_tool_update(session, acp::ToolCallUpdate::new(id.to_string()).title("Grep").name("coding__grep"))
}

fn first_tool_call(agent: &SubAgent) -> &ToolCall {
    agent.tool_calls().next().expect("the sub-agent has a tool call")
}

fn sub_agent(conversation: &Conversation) -> &SubAgent {
    &tool(conversation, 0).sub_agents[0]
}

fn conversation() -> Conversation {
    Conversation::new("session")
}

fn tracks(conversation: &Conversation, session: &str) -> bool {
    shows(conversation.items(), &session.into())
}

fn shows(items: &[ConversationItem], session: &acp::SessionId) -> bool {
    items.iter().any(|item| {
        matches!(item.content(), ConversationContent::Tool(tool)
            if tool.sub_agents.iter().any(|agent| agent.session_id() == session || shows(agent.items(), session)))
    })
}

fn with_sub_agent(spawn: acp::ToolCallUpdate) -> Conversation {
    let mut conversation = conversation();
    conversation.apply_event(&running());
    conversation.apply_event(&tool_update(spawn));
    start_sub_agent(&mut conversation, "spawn", "child");
    conversation
}

fn spawn() -> acp::ToolCallUpdate {
    acp::ToolCallUpdate::new("spawn").name("subagents__spawn_subagent")
}

fn background_spawn() -> acp::ToolCallUpdate {
    spawn().status(acp::ToolCallStatus::Completed)
}
