use agent_client_protocol::v2::schema::{ContentBlock, EmbeddedResource, EmbeddedResourceResource, SessionId};
use foxfire_acp::artifact::comment::{
    Anchor, ArtifactComment, Author, CommentStatus, CommentThread, Target, ThreadEntry, Threads, comment_number,
};
use foxfire_acp::artifact::{ArtifactPayload, ArtifactSet, ArtifactSlot};
use foxfire_acp::client::AcpEvent;
use foxfire_acp::conversation::Conversation;
use foxfire_acp::testing::{artifact_submitted, pricing_artifact, pricing_comment};
use std::slice;

#[test]
fn comment_blocks_round_trip_describe_and_survive_stripped_metadata() {
    let anchor = Anchor { target: Target::Region { region: [0.25, 0.1, 0.5, 0.9] }, ..pricing_comment(3, "").anchor };
    let comment = ArtifactComment { anchor, ..pricing_comment(3, "Start the line in August") };
    let mut block = comment.to_block();
    assert_eq!((ArtifactComment::from_block(&block), comment_number(&block)), (Some(comment.clone()), Some(3)));
    let read = comment.describe();
    for words in ["Comment 3 on the artifact pricing.html (v1)", "`body > h1`", "25% to 50% across", "in August"] {
        assert!(read.contains(words), "{words:?} in {read:?}");
    }

    let follow_up = ArtifactComment { follow_up: true, ..pricing_comment(2, "") }.describe();
    assert!(follow_up.starts_with("Follow-up on comment 2") && follow_up.ends_with("pointing at it.)"), "{follow_up}");

    if let ContentBlock::Resource(EmbeddedResource {
        resource: EmbeddedResourceResource::TextResourceContents(resource),
        ..
    }) = &mut block
    {
        resource.meta = None;
    }
    assert_eq!((comment_number(&block), ArtifactComment::from_block(&block)), (Some(3), None));
    assert_eq!(comment_number(&ContentBlock::from("[comment 3]")), None);
}

#[test]
fn a_conversation_keeps_each_artifacts_threads_and_the_next_number() {
    let mut conversation = Conversation::new("session");
    conversation.apply_event(&artifact_submitted("session", 1));
    assert_eq!(conversation.next_comment(), 1);
    let shown = conversation.items()[0].revision();
    let event = commented(vec![CommentThread {
        number: 4,
        version: 1,
        anchor: pricing_comment(4, "").anchor,
        status: CommentStatus::Question,
        entries: vec![ThreadEntry { author: Author::User, version: 1, note: "Keep the chart?".into() }],
    }]);
    conversation.apply_event(&event);
    assert_eq!(conversation.next_comment(), 5);
    assert_eq!(
        conversation.thread(4).map(|(slot, t)| (slot, t.status)),
        Some((&ArtifactSlot::new("pricing"), CommentStatus::Question))
    );
    assert!(conversation.items()[0].revision() > shown);

    let settled = conversation.revision();
    conversation.apply_event(&event);
    assert_eq!(conversation.revision(), settled);
}

#[test]
fn follow_ups_reopen_only_the_thread_on_the_same_artifact() {
    let mut threads = Threads::default();
    let comment = pricing_comment(1, "Original");
    let reply = ArtifactComment { follow_up: true, note: "Again".into(), ..comment.clone() };
    let other = ArtifactComment { slot: ArtifactSlot::new("compact"), ..reply.clone() };
    assert_eq!(threads.record(&mut [comment.to_block()], |_| true), slice::from_ref(&comment.slot));
    threads.answer([(1, CommentStatus::Question, "Which?".into())], |_| 2);
    assert_eq!(threads.record(&mut [reply.to_block()], |_| true), slice::from_ref(&comment.slot));
    assert_eq!(threads.record(&mut [other.to_block()], |_| true), [other.slot]);

    let mut set = ArtifactSet::from(pricing_artifact(1));
    threads.attach(&mut set);
    let thread = &set.first.comments[0];
    let said: Vec<_> = thread.entries.iter().map(|e| (e.author, e.version, e.note.as_str())).collect();
    assert_eq!((set.first.comments.len(), thread.number, thread.status), (1, 1, CommentStatus::Sent));
    assert_eq!(said, [(Author::User, 1, "Original"), (Author::Agent, 2, "Which?"), (Author::User, 1, "Again")]);
}

fn commented(comments: Vec<CommentThread>) -> AcpEvent {
    let mut set = ArtifactSet::from(pricing_artifact(1));
    set.first.comments = comments;
    AcpEvent::Artifact(ArtifactPayload { session_id: SessionId::new("session"), set })
}
