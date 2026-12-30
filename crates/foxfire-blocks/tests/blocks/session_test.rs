use super::{
    AttachedSession, Fixture, TestError, TestResult,
    agent_test::{AgentFixture, AgentFixtureBuilder, permission, suggestions, wait},
    wait_for_review,
};
use agent_client_protocol::Error;
use agent_client_protocol::v2::schema::{
    AvailableCommand, AvailableCommandsUpdate, Command, ContentBlock, EmbeddedResourceResource, PromptRequest,
    RequestPermissionOutcome, RequestPermissionResponse, ResourceLink, SessionConfigOptionCategory, SessionUpdate,
    StopReason, SubagentUpdate, ToolCallStatus, UpdateSessionNotification, UsageUpdate,
};
use foxfire_acp::conversation::{ConversationContent, ConversationItem, ToolStatus};
use foxfire_acp::testing::{plan_notification, running_state, spawned, thought_chunk, tool_call};
use foxfire_blocks::agent::{Activity, AgentExt, SettingValue};
use foxfire_blocks::diff::Diff;
use foxfire_blocks::session::BlockSession;
use foxfire_blocks::workspace::{Workspace, WorkspaceConfig};
use foxfire_core::command::{GitReviewCommand, Reply, RequestId, ReviewSource};
use foxfire_core::composer::{attachment::PromptAttachment, submission::Submission};
use foxfire_core::elicitation::{ElicitationAnswer, ElicitationId};
use foxfire_core::session_config_view::LocalConfigView;
use foxfire_core::session_core::{Effect, Intent, SessionView, ViewInput};
use foxfire_core::testing::TestWorkspace;
use foxfire_runtime::testing::link;
use foxfire_runtime::{Block, BlockId, BlockKey, Client, RuntimeError};
use foxfire_runtime::{FrameTransport, Remote, RpcServer};
use futures::StreamExt;
use serde_json::json;
use std::future::ready;
use std::time::Duration;
use tokio::sync::oneshot;

#[tokio::test]
async fn setting_categories_survive_attach_and_changes() -> TestResult {
    let (fixture, mut view) = AgentFixture::session().await?;
    let current = |core: &SessionView| {
        LocalConfigView::new(core.session().config_options()).current_display_name(&SessionConfigOptionCategory::Model)
    };
    assert_eq!(current(&view.core).as_deref(), Some("Base"));
    fixture.attach().await?.configure("model".into(), SettingValue::Selection("fast".into())).await?;
    view.until(|core| current(core).as_deref() == Some("Fast")).await;
    fixture.shutdown_view(view).await
}

#[tokio::test]
async fn questions_do_not_wait_for_transcript_delivery() -> TestResult {
    let mut fixture = AgentFixture::open().await?;
    let (client, _, _policy) = link(&RpcServer::new(&fixture.host, Duration::ZERO), "delayed");
    let incoming = client.incoming.filter(|frame| ready(!frame.as_ref().is_ok_and(|s| s.contains("block.event"))));
    let remote = Remote::connect_once(FrameTransport::new(incoming, client.outgoing)).await?;
    let mut view = AttachedSession::open(&remote.client(), None).await?;
    let agent = fixture.start("work").await?;
    let mut state = agent.watch().await?;
    let _answer = fixture.requests.turns.ask(permission("root"));
    wait(&mut state, |s| !s.pending.is_empty()).await?;
    view.list_sessions().await;
    assert_eq!(view.core.conversation().items(), []);
    assert!(view.core.elicitation().is_some());
    fixture.shutdown_view(view).await
}

#[tokio::test]
async fn local_notices_keep_their_slots_across_edits_and_clear_on_session_switch() -> TestResult {
    let (mut fixture, mut view) = AgentFixture::session().await?;
    let agent = fixture.start("work").await?;
    fixture.requests.turns.update(thought_chunk("real", "hello"));
    view.until(|core| core.conversation().items().len() == 2).await;
    assert_eq!(view.core.conversation().activity(), Activity::Thinking);
    let first = view.core.conversation().items()[1].id();
    view.core.notify("local");
    view.dispatch();
    view.until(|core| core.conversation().items().len() == 3).await;
    let before = view.core.conversation().revision();
    fixture.requests.turns.update(thought_chunk("real", "!"));
    fixture.requests.turns.reply("done");
    view.until(|core| core.conversation().items().len() == 4).await;
    assert_eq!(view.core.conversation().changed_indices(before), [1, 3]);
    let before = view.core.conversation().revision();
    fixture.requests.turns.end(StopReason::EndTurn);
    view.until(|core| !core.is_agent_busy()).await;
    let items = view.core.conversation().items();
    assert_eq!(items[1].id(), first);
    assert_eq!(items[1].protocol_id(), Some("real"));
    assert_eq!(items[1].text().as_deref(), Some("hello!"));
    assert_eq!(items[2].text().as_deref(), Some("local"));
    assert_eq!(items[3].text().as_deref(), Some("done"));
    assert!(items.iter().all(|item| !item.is_open()));
    assert_eq!(view.core.conversation().changed_indices(before), [0, 1, 3]);
    assert_eq!(agent.history(None, None).await?.patch.items.len(), 3);
    view.core.take_effects();
    let before = view.core.conversation().revision();
    agent.configure("model".into(), SettingValue::Selection("fast".into())).await?;
    view.effect(|effect| matches!(effect, Effect::SessionSettingsChanged(_))).await;
    assert_eq!(view.core.conversation().changed_indices(before).len(), 0);
    assert_eq!(view.core.session().config_options().len(), 1);
    let generation = view.core.conversation().id();
    agent.new_session().await?;
    view.until(|core| core.conversation().id() != generation).await;
    assert_eq!(view.core.conversation().items(), []);
    fixture.shutdown_view(view).await
}

#[tokio::test]
async fn repeated_session_lists_arrive_on_the_existing_watch() -> TestResult {
    let (fixture, mut view) = AgentFixture::session().await?;
    for _ in 0..2 {
        view.list_sessions().await;
    }
    fixture.shutdown_view(view).await
}

#[tokio::test]
async fn a_wrong_agent_contract_is_not_an_agent_free_workspace() -> TestResult {
    let fixture = Fixture::open(TestWorkspace::new()).await?;
    let client = fixture.client.clone();
    client.ensure::<Workspace>(BlockKey::parse("agent/default")?, WorkspaceConfig {}).await?;
    assert!(matches!(BlockSession::open(client, None).await, Err(RuntimeError::WrongType)));
    fixture.shutdown().await
}

#[tokio::test]
async fn agent_failure_withdraws_open_questions_but_keeps_the_link() -> TestResult {
    let (mut fixture, mut view) = AgentFixture::session().await?;
    let agent = fixture.start("work").await?;
    fixture.requests.turns.update(tool_call("task", "Run child", ToolCallStatus::InProgress));
    for notice in spawned::<UpdateSessionNotification>(
        "root",
        "task",
        SubagentUpdate::new("child").title("Explore").state(running_state()),
    ) {
        fixture.requests.turns.update(notice.update);
    }
    view.until(|core| {
        matches!(core.conversation().items().get(1).map(ConversationItem::content),
            Some(ConversationContent::Tool(tool)) if !tool.sub_agents.is_empty())
    })
    .await;
    let before = view.core.conversation().revision();
    let _response = fixture.requests.turns.ask(permission("child"));
    view.until(|core| core.elicitation().is_some()).await;
    assert_eq!(view.core.conversation().activity(), Activity::RequiresAction);
    assert!(view.core.conversation().revision() > before);
    assert_eq!(view.core.conversation().changed_indices(before).len(), 0);
    let ConversationContent::Tool(tool) = view.core.conversation().items()[1].content() else {
        return Err(TestError::Ended);
    };
    assert_eq!(tool.sub_agents.len(), 1);
    assert_eq!(tool.sub_agents[0].title(), Some("Explore"));
    agent.close().await?;
    while view.session.agent_error().is_none() {
        view.next().await;
    }
    assert!(view.core.elicitation().is_none());
    assert!(!view.core.is_agent_busy());
    let items = view.core.conversation().items();
    assert!(items.iter().all(|item| !item.is_open()));
    let ConversationContent::Tool(tool) = items[1].content() else { return Err(TestError::Ended) };
    assert_eq!(tool.id(), "task");
    assert_eq!(tool.status, ToolStatus::Cancelled);
    assert_eq!(tool.sub_agents[0].status(), Some(ToolStatus::Cancelled));
    assert!(items.last().and_then(ConversationItem::text).is_some_and(|text| text.starts_with("Agent unavailable:")));
    fixture.shutdown_view(view).await
}

#[tokio::test]
async fn remote_uploads_use_client_bytes_without_disclosing_client_paths() -> TestResult {
    let (mut fixture, mut view) = AgentFixture::session().await?;
    let local = TestWorkspace::new();
    let note = local.write("notes.txt", "client text");
    let image = local.write("photo.png", b"\x89PNG\r\n\x1a\n");
    let draft = Submission {
        mentions: vec![PromptAttachment::new(note, local.root())],
        media: vec![PromptAttachment::new(image, local.root())],
        ..Submission::default()
    };
    view.session.dispatch(Intent::Submit(None, draft));
    let request = view.drive(fixture.prompt()).await?;
    let [ContentBlock::Resource(note), ContentBlock::Image(image)] = request.prompt.as_slice() else {
        panic!("missing uploads")
    };
    assert!(
        matches!(&note.resource, EmbeddedResourceResource::TextResourceContents(t) if t.text == "client text" && t.uri == "attachment:///notes.txt")
    );
    assert_eq!(image.data, "iVBORw0KGgo=");
    fixture.shutdown_view(view).await
}

#[tokio::test]
async fn shared_history_reattaches_without_replaying_a_prompt() -> TestResult {
    let (mut fixture, mut view) = AgentFixture::session().await?;
    assert_eq!(view.session.agent_error(), None);
    assert_eq!(view.core.session_id().to_string(), "root");
    view.core.submit(None, "hello".into());
    view.dispatch();
    view.drive(fixture.prompt()).await?;
    fixture.requests.turns.reply("response");
    view.until(|core| core.conversation().items().len() >= 2).await;
    let mut restored = AttachedSession::open(&fixture.client, Some(view.session.detach())).await?;
    assert_eq!(restored.core.conversation().items().len(), 2);
    assert!(fixture.requests.received::<PromptRequest>().try_recv().is_err());
    let answer = fixture.requests.turns.ask(permission("root"));
    restored.until(|core| core.elicitation().is_some()).await;
    let (id, _) = restored.core.elicitation().ok_or(TestError::Ended)?;
    restored.allow(id, answer).await?;
    fixture.shutdown_view(restored).await
}

#[tokio::test]
async fn every_client_sees_the_same_commands_suggestions_and_queue() -> TestResult {
    let mut fixture = AgentFixtureBuilder::default().full().build().await?;
    fixture.start("work").await?;
    let command = AvailableCommand::Command(Command::new("compact", "Shrink the context"));
    let commands = AvailableCommandsUpdate::new(vec![command]);
    fixture.requests.turns.update(SessionUpdate::AvailableCommandsUpdate(commands));
    fixture.requests.turns.update(suggestions(&["Run the tests"]));
    let mut first = fixture.view().await?;
    let author = json!({"author":"ada"}).as_object().cloned();
    first.core.set_prompt_meta(author.clone());
    first.core.submit(None, "queued".into());
    first.dispatch();
    first.drive(fixture.prompt()).await?;
    let mut second = fixture.view().await?;
    for view in [&mut first, &mut second] {
        view.until(|core| core.queued_prompts().len() == 1).await;
        assert_eq!(view.core.available_commands()[0].name, "compact");
        assert_eq!(view.core.prompt_suggestions()[0].label, "Run the tests");
        let queued = &view.core.queued_prompts()[0].submission;
        assert_eq!((queued.text.as_str(), &queued.meta), ("queued", &author));
    }
    second.core.send_suggestion(None, 0);
    second.dispatch();
    let suggested = second.drive(fixture.prompt()).await?;
    assert!(matches!(&suggested.prompt[..], [ContentBlock::Text(text)] if text.text == "Run the tests"));
    let shown = first.core.queued_prompts()[0].clone();
    first.until(|core| core.queued_prompts().len() == 2).await;
    assert_eq!(first.core.queued_prompts()[0], shown, "an entry keeps its identity as the queue grows");
    fixture.requests.turns.insert_waiting();
    first.until(|core| core.queued_prompts().is_empty()).await;
    first.session.shutdown().await;
    fixture.shutdown_view(second).await
}

#[tokio::test]
async fn a_rejected_prompt_returns_whole_to_its_sender_only() -> TestResult {
    let mut fixture = AgentFixture::open().await?;
    fixture.start("work").await?;
    let mut sender = fixture.view().await?;
    let mut other = fixture.view().await?;
    let local = TestWorkspace::new();
    let draft = Submission {
        mentions: vec![PromptAttachment::new(local.write("notes.txt", "client text"), local.root())],
        links: vec![ResourceLink::new("bug", "cb://files/1")],
        ..Submission::from("read this")
    };
    let origin = RequestId::next();
    sender.core.submit(Some(origin), draft.clone());
    sender.dispatch();
    sender.drive(fixture.prompt()).await?;
    other.until(|core| core.queued_prompts().len() == 1).await;
    fixture.requests.turns.reject_waiting(&Error::internal_error());
    sender
        .effect(|effect| matches!(effect, Effect::Reply(to, Reply::SubmissionRestored(restored)) if *to == Some(origin) && *restored == draft))
        .await;
    other.until(|core| core.queued_prompts().is_empty()).await;
    other.list_sessions().await;
    sender.session.shutdown().await;
    fixture.shutdown_view(other).await
}

#[tokio::test]
async fn a_submission_survives_a_dropped_connection_exactly_once() -> TestResult {
    for delivered in [false, true] {
        let mut fixture = AgentFixture::open().await?;
        let mut view = fixture.view().await?;
        view.core.submit(None, "hello".into());
        view.dispatch();
        if delivered {
            // Send the request without reading its reply.
            while let Some(input) = view.session.try_next() {
                view.core.on_input(input);
            }
            fixture.prompt().await?;
        }
        let mut restored = AttachedSession::open(&fixture.client, Some(view.session.detach())).await?;
        if !delivered {
            restored.drive(fixture.prompt()).await?;
        }
        restored.list_sessions().await;
        assert!(fixture.requests.received::<PromptRequest>().try_recv().is_err(), "delivered: {delivered}");
        assert!(!restored.core.take_effects().iter().any(|effect| matches!(effect, Effect::Reply(..))));
        fixture.shutdown_view(restored).await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_submission_to_an_agent_that_was_replaced_goes_back_to_the_user() -> TestResult {
    let (first, mut view) = AgentFixture::session().await?;
    let mut second = AgentFixture::open().await?;
    let draft = Submission { links: vec![ResourceLink::new("bug", "cb://files/1")], ..Submission::from("hello") };
    view.core.submit(None, draft.clone());
    view.dispatch();
    let mut moved = AttachedSession::open(&second.client, Some(view.session.detach())).await?;
    let restored = moved.session.next().await;
    assert!(matches!(restored, ViewInput::Reply(None, Reply::SubmissionRestored(restored)) if restored == draft));
    assert!(matches!(moved.session.next().await, ViewInput::Failed(message) if message.contains("restarted")));
    moved.list_sessions().await;
    assert!(second.requests.received::<PromptRequest>().try_recv().is_err());
    first.shutdown().await?;
    second.shutdown_view(moved).await
}

#[tokio::test]
async fn an_agent_that_exits_gives_back_the_prompts_it_held() -> TestResult {
    let (mut fixture, mut view) = AgentFixture::session().await?;
    let agent = fixture.start("work").await?;
    view.core.submit(None, "queued".into());
    view.dispatch();
    view.drive(fixture.prompt()).await?;
    view.until(|core| core.queued_prompts().len() == 1).await;
    agent.close().await?;
    view.effect(
        |effect| matches!(effect, Effect::Reply(None, Reply::SubmissionRestored(draft)) if draft.text == "queued"),
    )
    .await;
    assert_eq!(view.core.queued_prompts(), []);
    fixture.shutdown_view(view).await
}

#[tokio::test]
async fn workspace_only_restores_drafts_and_rebinds_only_its_own_review() -> TestResult {
    let repo = TestWorkspace::new().git_init().file("a", "before\n");
    repo.commit("initial");
    repo.write("a", "after\n");
    let fixture = Fixture::open(repo).await?;
    let client = &fixture.client;
    let (_, mut first) = BlockSession::open(client.clone(), None).await?;
    assert!(first.agent_error().is_some());
    first.dispatch(Intent::Submit(None, "draft".into()));
    first.next().await;
    assert!(
        matches!(first.next().await,ViewInput::Reply(None, Reply::SubmissionRestored(draft)) if draft.text=="draft")
    );
    first.dispatch(Intent::GitReview(GitReviewCommand::Open(ReviewSource::Unavailable("no ACP".into()))));
    let original = document(&mut first, client).await?;
    let lease = first.detach();
    let (_, mut resumed) = BlockSession::open(client.clone(), Some(lease.clone())).await?;
    assert_eq!(document(&mut resumed, client).await?, original);
    resumed.shutdown().await;
    let fresh = crate::client(&fixture.host).await?;
    let (_, mut replacement) = BlockSession::open(fresh.clone(), Some(lease)).await?;
    assert_ne!(document(&mut replacement, &fresh).await?, original);
    replacement.shutdown().await;
    fixture.shutdown().await
}

#[tokio::test]
async fn session_history_and_live_edits_retain_plan_and_usage() -> TestResult {
    let (mut fixture, mut view) = AgentFixture::session().await?;
    fixture.start("work").await?;
    let usage = UsageUpdate::new().used(10_u64).size(100_u64);
    fixture.requests.turns.update(SessionUpdate::UsageUpdate(usage.clone()));
    fixture.requests.turns.update(plan_notification("root", "plan", vec![]).update);
    fixture.requests.turns.reply("done");
    view.until(|core| core.conversation().items().len() == 2).await;
    let restored = fixture.view().await?;
    for session in [view, restored] {
        assert_eq!(session.core.conversation().context_usage(), Some(&usage));
        assert!(session.core.conversation().plan().is_some());
        session.session.shutdown().await;
    }
    fixture.shutdown().await
}

#[tokio::test]
async fn coalesced_updates_count_both_turns_and_refresh_once() -> TestResult {
    let (mut fixture, mut view) = AgentFixture::session().await?;
    let agent = fixture.start("first").await?;
    let mut state = agent.watch().await?;
    view.until(|core| core.is_agent_busy()).await;
    view.core.take_effects();
    // Pause the view across both completions so it cannot rely on observing each idle transition.
    for (index, reply) in ["one", "two"].into_iter().enumerate() {
        if index == 1 {
            fixture.start("second").await?;
        }
        fixture.requests.turns.reply(reply);
        fixture.requests.turns.end(StopReason::EndTurn);
        wait(&mut state, |s| s.activity == Activity::Idle && s.completed_turns == index as u64 + 1).await?;
    }
    view.until(|core| core.conversation().items().len() == 4 && !core.is_agent_busy()).await;
    assert_eq!(state.current().state.completed_turns, 2);
    let effects = view.core.take_effects();
    assert_eq!(effects.iter().filter(|e| matches!(e, Effect::TurnFinished)).count(), 1);
    assert_eq!(effects.iter().filter(|e| matches!(e, Effect::Dispatch(Intent::RefreshWorkspace { .. }))).count(), 1);
    let mut reopened = AttachedSession::open(&fixture.client, Some(view.session.detach())).await?;
    assert!(!reopened.core.take_effects().iter().any(|e| matches!(e, Effect::TurnFinished)));
    fixture.shutdown_view(reopened).await
}

#[tokio::test]
async fn concurrent_questions_keep_their_session_and_independent_answers() -> TestResult {
    let mut fixture = AgentFixture::open().await?;
    let agent = fixture.start("work").await?;
    let mut state = agent.watch().await?;
    let child = fixture.requests.turns.ask(permission("child"));
    let root = fixture.requests.turns.ask(permission("root"));
    wait(&mut state, |s| s.pending.len() == 2).await?;
    let mut view = fixture.view().await?;
    let questions: Vec<_> = view.core.questions().map(|(id, session, _)| (id, session)).collect();
    let [(child_id, Some("child")), (root_id, Some("root"))] = questions.as_slice() else {
        panic!("unexpected questions: {questions:?}");
    };
    let (child_id, root_id) = (*child_id, *root_id);
    view.allow(child_id, child).await?;
    wait(&mut state, |s| s.pending.len() == 1).await?;
    assert_eq!(state.current().state.pending[0].session_id.as_deref(), Some("root"));
    assert_eq!(view.core.elicitation().map(|(id, _)| id), Some(root_id));
    view.allow(root_id, root).await?;
    wait(&mut state, |s| s.pending.is_empty()).await?;
    fixture.shutdown_view(view).await
}

impl AttachedSession {
    pub(super) fn dispatch(&mut self) {
        for effect in self.core.take_effects() {
            if let Effect::Dispatch(intent) = effect {
                self.session.dispatch(intent);
            }
        }
    }

    async fn next(&mut self) {
        let input = self.session.next().await;
        assert!(!matches!(input, ViewInput::Failed(_)));
        self.core.on_input(input);
    }

    pub(super) async fn list_sessions(&mut self) {
        self.core.list_sessions();
        self.dispatch();
        self.effect(|effect| {
            let Effect::Reply(None, Reply::SessionsListed(sessions)) = effect else { return false };
            assert_eq!(sessions.len(), 1);
            assert_eq!(sessions[0].session_id.to_string(), "saved");
            true
        })
        .await;
    }

    async fn effect(&mut self, matches: impl Fn(&Effect) -> bool) {
        self.next().await;
        self.until(|core| core.take_effects().iter().any(&matches)).await;
    }

    pub(super) async fn until(&mut self, ready: impl Fn(&mut SessionView) -> bool) {
        while !ready(&mut self.core) {
            self.next().await;
        }
    }

    async fn allow(
        &mut self,
        id: ElicitationId,
        answer: oneshot::Receiver<Result<RequestPermissionResponse, agent_client_protocol::Error>>,
    ) -> TestResult {
        self.core.answer_elicitation(id, ElicitationAnswer::Choose("allow".into()));
        self.dispatch();
        assert!(matches!(self.drive(answer).await??.outcome, RequestPermissionOutcome::Selected(_)));
        Ok(())
    }

    async fn drive<T>(&mut self, pending: impl Future<Output = T>) -> T {
        tokio::pin!(pending);
        loop {
            tokio::select! {
                () = self.next() => {},
                result = &mut pending => return result,
            }
        }
    }
}

async fn document(session: &mut BlockSession, client: &Client) -> TestResult<BlockId> {
    wait_for_review(session).await;
    let mut diffs = client.list().await?.into_iter().filter(|b| b.kind == Diff::NAME);
    let id = diffs.next().ok_or(TestError::Ended)?.id;
    assert!(diffs.next().is_none());
    Ok(id)
}
