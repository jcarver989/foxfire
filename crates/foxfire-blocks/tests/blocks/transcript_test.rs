use super::{AgentFixture, AgentFixtureBuilder, TestError, TestResult, agent_test::wait_for_items};
use agent_client_protocol::v2::schema::{
    ContentBlock, PlanEntry, PlanEntryPriority, PlanEntryStatus, SessionUpdate, ToolCallUpdate, ToolKind,
};
use foxfire_acp::conversation::ConversationContent;
use foxfire_acp::testing::{plan, thought_chunk};
use foxfire_blocks::agent::{AgentError, AgentExt, Attachment, TranscriptDelta, TranscriptSync};
use foxfire_runtime::{CallError, MAX_FRAME_BYTES};
use futures::TryStreamExt;
use serde_json::{Value, json};

#[tokio::test]
async fn a_paged_snapshot_and_live_edits_share_the_same_filtered_items() -> TestResult {
    let mut fixture = AgentFixture::open().await?;
    let agent = fixture.start("work").await?;
    let mut live = TranscriptSync::attach(&agent).await?;
    for index in 0..100 {
        fixture.requests.turns.update(thought_chunk(&index.to_string(), "thinking"));
    }
    fixture.requests.turns.update(read_tool("read", "private"));
    wait_for_items(&mut live, 102).await?;
    let snapshot = TranscriptSync::attach(&agent).await?;
    assert_eq!(snapshot.history_reads(), 2);
    assert_eq!(snapshot.conversation().items(), live.conversation().items());
    let ConversationContent::Tool(tool) = live.conversation().items()[101].content() else {
        return Err(TestError::Ended);
    };
    assert_eq!(tool.id(), "read");
    assert_eq!(tool.kind(), &ToolKind::Read);
    assert_eq!(tool.raw_input(), "");
    assert_eq!(tool.raw_output(), None);
    fixture.shutdown().await
}

#[tokio::test]
async fn a_full_transcript_keeps_tool_details_authors_and_links() -> TestResult {
    let mut fixture = AgentFixtureBuilder::default().full().build().await?;
    let agent = fixture.attach().await?;
    let mut live = TranscriptSync::attach(&agent).await?;
    let meta = json!({"author":"ada"}).as_object().cloned();
    let link = Attachment::Link { name: "bug".into(), uri: "cb://files/1".into(), mime_type: None, size: None };
    agent.submit("work".into(), vec![link], meta.clone(), None).await?;
    fixture.prompt().await?;
    fixture.requests.turns.update(read_tool("read", "contents"));
    wait_for_items(&mut live, 2).await?;
    let restored = TranscriptSync::attach(&agent).await?;
    for view in [&live, &restored] {
        let [prompt, tool] = view.conversation().items() else { return Err(TestError::Ended) };
        let ConversationContent::User(blocks) = prompt.content() else { return Err(TestError::Ended) };
        assert!(matches!(&blocks[..], [ContentBlock::Text(text), ContentBlock::ResourceLink(link)]
            if text.meta == meta && link.uri == "cb://files/1"));
        let ConversationContent::Tool(tool) = tool.content() else { return Err(TestError::Ended) };
        assert_eq!(tool.raw_output(), Some(&json!("contents")));
        assert!(tool.raw_input().contains("private"));
    }
    fixture.shutdown().await
}

#[tokio::test]
async fn oversized_stream_suffix_resyncs_through_bounded_history() -> TestResult {
    let mut fixture = AgentFixture::open().await?;
    let agent = fixture.start("work").await?;
    let mut live = TranscriptSync::attach(&agent).await?;
    fixture.requests.turns.reply("start");
    wait_for_items(&mut live, 2).await?;
    let mut edits = agent.events::<TranscriptDelta>().await?;
    fixture.requests.turns.reply(&"\n".repeat(MAX_FRAME_BYTES / 2));
    let delta = edits.try_next().await?.ok_or(TestError::Ended)?.data;
    assert!(serde_json::to_vec(&delta)?.len() <= MAX_FRAME_BYTES / 2);
    live.changed().await?;
    assert!(live.history_reads() > 1);
    let page = agent.history(None, None).await?;
    assert!(serde_json::to_vec(&page)?.len() <= MAX_FRAME_BYTES / 2);
    assert_eq!(live.conversation().items(), page.patch.items);
    fixture.shutdown().await
}

#[tokio::test]
async fn page_budget_includes_plan_and_cursor() -> TestResult {
    let mut fixture = AgentFixture::open().await?;
    let agent = fixture.start("work").await?;
    let mut live = TranscriptSync::attach(&agent).await?;
    let text = "x".repeat(MAX_FRAME_BYTES / 5);
    let entry = PlanEntry::new(text.clone(), PlanEntryPriority::Medium, PlanEntryStatus::Pending);
    fixture.requests.turns.update(plan("plan", vec![entry]));
    for id in ["one", "two"] {
        fixture.requests.turns.update(thought_chunk(id, &text));
    }
    wait_for_items(&mut live, 3).await?;
    let first = agent.history(None, None).await?;
    assert!(serde_json::to_vec(&first)?.len() <= MAX_FRAME_BYTES / 2);
    let second = agent.history(Some(first.next.ok_or(TestError::Ended)?), None).await?;
    assert!(serde_json::to_vec(&second)?.len() <= MAX_FRAME_BYTES / 2);
    assert!(second.next.is_none());
    assert_eq!([first.patch.items, second.patch.items].concat(), live.conversation().items());
    fixture.shutdown().await
}

#[tokio::test]
async fn an_indivisible_id_causes_a_bounded_gap_then_a_history_error() -> TestResult {
    let mut fixture = AgentFixture::open().await?;
    let agent = fixture.start("work").await?;
    let mut edits = agent.events::<TranscriptDelta>().await?;
    fixture.requests.turns.update(thought_chunk(&"a".repeat(MAX_FRAME_BYTES / 2), "thought"));
    let delta = edits.try_next().await?.ok_or(TestError::Ended)?.data;
    assert_eq!(delta.patch.from, Some(delta.patch.revision()));
    assert!(serde_json::to_vec(&delta)?.len() <= MAX_FRAME_BYTES / 2);
    let first = agent.history(None, None).await?;
    let cursor = first.next.ok_or(TestError::Ended)?;
    assert!(matches!(agent.history(Some(cursor), None).await, Err(CallError::Domain(AgentError::InvalidInput))));
    fixture.shutdown().await
}

#[tokio::test]
async fn a_history_larger_than_a_frame_loads_in_pages() -> TestResult {
    let mut fixture = AgentFixtureBuilder::default().full().build().await?;
    let agent = fixture.start("work").await?;
    let mut live = TranscriptSync::attach(&agent).await?;
    let output = "x".repeat(MAX_FRAME_BYTES / 6);
    for index in 0..8 {
        fixture.requests.turns.update(read_tool(&index.to_string(), &output));
        wait_for_items(&mut live, index + 2).await?;
    }
    fixture.requests.turns.update(read_tool("huge", &"x".repeat(MAX_FRAME_BYTES * 2)));
    wait_for_items(&mut live, 10).await?;
    let restored = TranscriptSync::attach(&agent).await?;
    assert!(restored.history_reads() > 2);
    assert_eq!(restored.conversation().items(), live.conversation().items());
    let output_of = |index: usize| match restored.conversation().items()[index].content() {
        ConversationContent::Tool(tool) => tool.raw_output().and_then(Value::as_str),
        _ => None,
    };
    assert_eq!(output_of(8), Some(output.as_str()));
    assert!(output_of(9).is_some_and(|text| text.ends_with("… [shortened]")));
    fixture.shutdown().await
}

#[tokio::test]
async fn concurrent_reads_pin_their_revision_until_eviction() -> TestResult {
    let mut fixture = AgentFixture::open().await?;
    let agent = fixture.start("work").await?;
    let other = fixture.attach().await?;
    let mut view = TranscriptSync::attach(&agent).await?;
    fixture.requests.turns.reply("start");
    wait_for_items(&mut view, 2).await?;
    let (a, b) = tokio::try_join!(agent.history(None, Some(1)), other.history(None, Some(1)))?;
    assert_eq!(a, b);
    assert!(a.next.is_some());
    fixture.requests.turns.reply("more");
    view.changed().await?;
    let rest = other.history(b.next, None).await?;
    assert_eq!(rest.patch.revision(), a.patch.revision());
    assert_eq!(rest.patch.items[0].text().as_deref(), Some("start"));
    let fresh = other.history(None, Some(1)).await?;
    assert_eq!(fresh.patch.revision(), view.conversation().revision());
    assert!(matches!(agent.history(a.next, None).await, Err(CallError::Domain(AgentError::StaleCursor))));
    assert!(matches!(agent.history(None, Some(0)).await, Err(CallError::Domain(AgentError::InvalidInput))));
    fixture.shutdown().await
}

#[tokio::test]
async fn long_turn_appends_without_refetching_and_lagged_reader_recovers() -> TestResult {
    let mut fixture = AgentFixture::open().await?;
    let agent = fixture.start("work").await?;
    let mut live = TranscriptSync::attach(&agent).await?;
    fixture.requests.turns.reply("start");
    wait_for_items(&mut live, 2).await?;
    // The local ring overflows independently of transport flow control.
    let local = fixture.host.client().attach(*agent.id()).await?;
    let mut slow = TranscriptSync::attach(&local).await?;
    let mut edits = agent.events::<TranscriptDelta>().await?;
    let published = agent.state().await?.revision;
    for _ in 0..1000 {
        fixture.requests.turns.reply("λ");
        let delta = edits.try_next().await?.ok_or(TestError::Ended)?.data;
        assert_eq!(delta.patch.items, []);
        let chunk = delta.patch.append.as_ref().ok_or(TestError::Ended)?;
        assert_eq!(chunk.message_id, *live.conversation().items()[1].message_id().ok_or(TestError::Ended)?);
        assert!(matches!(&chunk.content, ContentBlock::Text(text) if text.text == "λ"));
        live.changed().await?;
        assert_eq!(live.conversation().revision(), delta.patch.revision());
    }
    assert_eq!(agent.state().await?.revision, published, "streamed text does not republish the agent's state");
    assert_eq!(live.history_reads(), 1);
    slow.changed().await?;
    assert_eq!(slow.history_reads(), 2);
    assert_eq!(slow.conversation().items(), live.conversation().items());
    assert_eq!(live.conversation().items(), agent.history(None, None).await?.patch.items);
    fixture.shutdown().await
}

fn read_tool(id: &str, output: &str) -> SessionUpdate {
    let tool = ToolCallUpdate::new(id.to_owned())
        .title("Read")
        .kind(ToolKind::Read)
        .raw_input(json!({"path":"private"}))
        .raw_output(json!(output));
    SessionUpdate::ToolCallUpdate(tool)
}
