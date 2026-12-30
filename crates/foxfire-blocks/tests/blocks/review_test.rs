use super::{Fixture, TestError, TestResult, agent_test::AgentFixture};
use agent_client_protocol::v2::schema::{
    CreateElicitationRequest, ElicitationFormMode, ElicitationSchema, ElicitationSessionScope,
};
use foxfire_acp::artifact_review::ArtifactReviewElicitationMeta;
use foxfire_blocks::agent::{AgentError, AgentExt};
use foxfire_blocks::review::{
    Anchor, Comment, DeliveryError, Review, ReviewConfig, ReviewError, ReviewExt, ReviewSubmitted, deliver,
};
use foxfire_core::testing::TestWorkspace;
use foxfire_runtime::CallError;
use futures::TryStreamExt;

#[tokio::test]
async fn retained_until_current_claim_is_acknowledged() -> TestResult {
    let fixture = Fixture::open(TestWorkspace::new()).await?;
    let review = fixture.client.create::<Review>(resource()).await?;
    assert_eq!(review.state().await?.state.target, resource());
    let mut events = review.events::<ReviewSubmitted>().await?;
    review.edit(comments()).await?;
    let id = review.submit().await?;
    let event = events.try_next().await?.ok_or(TestError::Ended)?.data;
    assert_eq!(event.comments, comments());
    assert_eq!(event.target, resource());
    let other = fixture.client.attach::<Review>(*review.id()).await?;
    assert_eq!(other.state().await?.state.pending, Some(event.clone()));
    assert!(matches!(other.submit().await, Err(CallError::Domain(ReviewError::Busy))));
    assert!(matches!(other.edit(vec![]).await, Err(CallError::Domain(ReviewError::Busy))));
    let receipt = match tokio::join!(review.claim(id), other.claim(id)) {
        (Ok(token), Err(CallError::Domain(ReviewError::Busy)))
        | (Err(CallError::Domain(ReviewError::Busy)), Ok(token)) => token,
        result => panic!("expected exactly one claimant: {result:?}"),
    };
    review.release(receipt.clone()).await?;
    let current = other.claim(id).await?;
    assert!(matches!(review.ack(receipt).await, Err(CallError::Domain(ReviewError::Stale))));
    let state = review.state().await?.state;
    assert!(state.claimed);
    assert_eq!(state.pending, Some(event));
    other.ack(current.clone()).await?;
    assert!(review.state().await?.state.pending.is_none());
    assert_ne!(review.submit().await?, id);
    assert!(matches!(other.claim(id).await, Err(CallError::Domain(ReviewError::Stale))));
    assert!(matches!(other.ack(current).await, Err(CallError::Domain(ReviewError::Stale))));
    fixture.shutdown().await
}

#[tokio::test]
async fn delivery_enqueues_once_and_answers_only_the_bound_question() -> TestResult {
    let fixture = Fixture::open(TestWorkspace::new()).await?;
    let review = fixture.client.create::<Review>(resource()).await?;
    let mut upstream = AgentFixture::open().await?;
    let agent = upstream.attach().await?;
    agent.prompt("start".into()).await?;
    upstream.requests.prompt.recv().await.ok_or(TestError::Ended)?;
    review.edit(comments()).await?;
    let id = review.submit().await?;
    deliver(&review, id, &agent).await?;
    upstream.requests.prompt.recv().await.ok_or(TestError::Ended)?;
    assert!(matches!(
        deliver(&review, id, &agent).await,
        Err(DeliveryError::Review(CallError::Domain(ReviewError::Stale)))
    ));
    let request = CreateElicitationRequest::new(
        ElicitationFormMode::new(ElicitationSessionScope::new("root"), ElicitationSchema::new()),
        "Review",
    )
    .meta(ArtifactReviewElicitationMeta::new(None, "Plan", "# Plan").to_meta());
    let wrong = AgentFixture::open().await?;
    for draft in [comments(), vec![]] {
        let response = upstream.requests.turns.ask(request.clone());
        let mut watch = agent.watch().await?;
        while watch.current().state.pending.is_empty() {
            watch.changed().await?;
        }
        let request_id = watch.current().state.pending[0].id;
        let review = fixture.client.create::<Review>(ReviewConfig::Request { source: *agent.id(), request_id }).await?;
        let approved = draft.is_empty();
        review.edit(draft).await?;
        let id = review.submit().await?;
        assert!(matches!(deliver(&review, id, &wrong.attach().await?).await, Err(DeliveryError::WrongAgent)));
        deliver(&review, id, &agent).await?;
        let answer = serde_json::to_value(response.await??)?;
        if approved {
            assert_eq!(answer["content"]["decision"], "approved");
        } else {
            assert_eq!(answer["content"]["feedback"], "Add tests");
        }
        assert!(review.state().await?.state.pending.is_none());
        let id = review.submit().await?;
        assert!(matches!(deliver(&review, id, &agent).await, Err(DeliveryError::Rejected(AgentError::UnknownRequest))));
        let state = review.state().await?.state;
        assert!(!state.claimed);
        assert_eq!(state.pending.map(|p| p.id), Some(id));
    }
    wrong.host.shutdown().await?;
    upstream.host.shutdown().await?;
    fixture.shutdown().await
}

#[tokio::test]
async fn transport_failure_keeps_the_claim_until_reconciled() -> TestResult {
    let fixture = Fixture::open(TestWorkspace::new()).await?;
    let review = fixture.client.create::<Review>(resource()).await?;
    let upstream = AgentFixture::open().await?;
    let agent = upstream.attach().await?;
    upstream.host.shutdown().await?;

    let id = review.submit().await?;
    let Err(DeliveryError::Uncertain { receipt, .. }) = deliver(&review, id, &agent).await else {
        panic!("expected an uncertain delivery");
    };
    assert!(matches!(review.claim(id).await, Err(CallError::Domain(ReviewError::Busy))));
    assert_eq!(review.state().await?.state.pending.map(|p| p.id), Some(id));
    review.release(receipt).await?;
    fixture.shutdown().await
}

fn resource() -> ReviewConfig {
    ReviewConfig::Resource { name: "Patch".into(), revision: "123".into() }
}

fn comments() -> Vec<Comment> {
    vec![Comment { anchor: Anchor::Document, text: "Add tests".into() }]
}
