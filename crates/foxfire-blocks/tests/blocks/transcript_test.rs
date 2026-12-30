use super::{TestError, TestResult, agent_test::AgentFixture};
use foxfire_blocks::agent::{AgentError, AgentExt, MessageContent, TranscriptChange, TranscriptDelta, TranscriptSync};
use foxfire_runtime::CallError;
use futures::TryStreamExt;

#[tokio::test]
async fn concurrent_reads_pin_their_revision_until_eviction() -> TestResult {
    let mut fixture = AgentFixture::open().await?;
    let agent = fixture.attach().await?;
    let other = fixture.attach().await?;
    agent.prompt("work".into()).await?;
    fixture.requests.prompt.recv().await.ok_or(TestError::Ended)?;
    let mut view = TranscriptSync::attach(&agent).await?;
    fixture.requests.turns.reply("start");
    while view.messages().len() < 2 {
        view.changed().await?;
    }
    let (a, b) = tokio::try_join!(agent.history(None, Some(1)), other.history(None, Some(1)))?;
    assert_eq!(a, b);
    assert!(a.next.is_some());
    fixture.requests.turns.reply("more");
    view.changed().await?;
    let rest = other.history(b.next, None).await?;
    assert_eq!(rest.revision, a.revision);
    assert_eq!(rest.messages[0].content, MessageContent::Assistant { text: "start".into() });
    let fresh = other.history(None, Some(1)).await?;
    assert_eq!(fresh.revision, view.revision());
    assert!(matches!(agent.history(a.next, None).await, Err(CallError::Domain(AgentError::StaleCursor))));
    assert!(matches!(agent.history(None, Some(0)).await, Err(CallError::Domain(AgentError::InvalidInput))));
    Ok(fixture.host.shutdown().await?)
}

#[tokio::test]
async fn long_turn_appends_without_refetching_and_lagged_reader_recovers() -> TestResult {
    let mut fixture = AgentFixture::open().await?;
    let agent = fixture.attach().await?;
    agent.prompt("work".into()).await?;
    fixture.requests.prompt.recv().await.ok_or(TestError::Ended)?;
    let mut live = TranscriptSync::attach(&agent).await?;
    fixture.requests.turns.reply("start");
    while live.messages().len() < 2 {
        live.changed().await?;
    }
    // The local ring overflows independently of transport flow control.
    let local = fixture.host.client().attach(*agent.id()).await?;
    let mut slow = TranscriptSync::attach(&local).await?;
    let mut edits = agent.events::<TranscriptDelta>().await?;
    for _ in 0..1000 {
        fixture.requests.turns.reply("λ");
        let delta = edits.try_next().await?.ok_or(TestError::Ended)?.data;
        assert!(matches!(&delta.changes[..], [TranscriptChange::Append { index: 1, text }] if text == "λ"));
        live.changed().await?;
        assert_eq!(live.revision(), delta.to);
    }
    assert_eq!(live.history_reads(), 1);
    slow.changed().await?;
    assert_eq!(slow.history_reads(), 2);
    assert_eq!(slow.messages(), live.messages());
    assert_eq!(live.messages(), agent.history(None, None).await?.messages);
    Ok(fixture.host.shutdown().await?)
}
