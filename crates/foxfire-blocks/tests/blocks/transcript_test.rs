use super::{
    TestError, TestResult,
    agent_test::{AgentFixture, wait_for_items},
};
use agent_client_protocol::v2::schema::{ContentBlock, SessionUpdate, ToolCallUpdate, ToolKind};
use foxfire_acp::conversation::ConversationContent;
use foxfire_acp::testing::thought_chunk;
use foxfire_blocks::agent::{AgentError, AgentExt, TranscriptDelta, TranscriptSync};
use foxfire_runtime::CallError;
use futures::TryStreamExt;
use serde_json::json;

#[tokio::test]
async fn a_paged_snapshot_and_live_edits_share_the_same_filtered_items() -> TestResult {
    let mut fixture = AgentFixture::open().await?;
    let agent = fixture.start("work").await?;
    let mut live = TranscriptSync::attach(&agent).await?;
    for index in 0..100 {
        fixture.requests.turns.update(thought_chunk(&index.to_string(), "thinking"));
    }
    let tool = ToolCallUpdate::new("read")
        .title("Read")
        .kind(ToolKind::Read)
        .raw_input(json!({"path":"private"}))
        .raw_output(json!("private"));
    fixture.requests.turns.update(SessionUpdate::ToolCallUpdate(tool));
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
