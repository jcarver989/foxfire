use crate::support::{LiveSession, TestError, deliver, notices, offline, receive, run_local};
use agent_client_protocol::v2::schema::{
    self as acp, ContentBlock, CreateElicitationRequest, CreateElicitationResponse, ElicitationAction,
    ElicitationFormMode, ElicitationSchema, ElicitationSessionScope, ImageContent, NewSessionResponse,
    SessionConfigOption, SessionId, SessionUpdate, StopReason,
};
use foxfire_acp::TurnOutcome;
use foxfire_acp::aether::{WorkspaceEntry, WorkspaceListResponse, WorkspaceMoveResponse, WorkspaceMoveTarget};
use foxfire_acp::client::AcpEvent;
use foxfire_acp::conversation::{ConversationItem, NoticeLevel};
use foxfire_acp::testing::{
    ExtensionMethod, FakeAgent, Question, idle_notification, message_chunk, mode_select, model_select, on_session,
    running_notification, test_connection, texts, user_message,
};
use foxfire_core::command::{AgentCommand, CommandResult, PromptRejection, Reply as CallerReply, RequestId};
use foxfire_core::composer::attachment::{AttachmentOutcome, PromptAttachment};
use foxfire_core::composer::submission::Submission;
use foxfire_core::elicitation::{Elicitation, ElicitationAnswer};
use foxfire_core::session_config_view::LocalConfigOption;
use foxfire_core::session_core::{AgentSession, Effect, ForegroundOperation, QueuedPrompt, SessionView};
use foxfire_core::session_model::{SessionSetting, WorkspaceAccess, initial_workspace_status};
use foxfire_core::testing::{SessionCoreConfigBuilder, TestWorkspace};
use std::iter::from_fn;
use std::path::{Path, PathBuf};
use tokio::sync::oneshot;
use tokio::task::spawn_local;

#[test]
fn queue_previews_are_bounded_without_truncating_native_drafts() {
    let mut agent = core();
    let mut view = SessionView::new(SessionCoreConfigBuilder::new().build());
    let text = "🦊".repeat(300);
    let id = submit(&mut agent, &text);
    let mut previous = Vec::new();
    view.on_input(agent.native_update(&mut previous, Vec::new()));
    assert_eq!(view.queued_prompts()[0].submission.text, text);
    let preview = &agent.controls().queued[0];
    assert_eq!(preview.preview, "🦊".repeat(256));
    assert_eq!(preview.idempotency_key, view.queued_prompts()[0].idempotency_key.as_ref());
    deliver(&mut agent, answered(id, Ok(())));
    view.on_input(agent.native_update(&mut previous, Vec::new()));
    assert_eq!(agent.controls().queued, []);
    assert_eq!(view.queued_prompts(), []);
}

#[test]
fn media_the_agent_cannot_take_gives_the_submission_back() {
    let mut core = core();
    let photo = PromptAttachment::new("/workspace/photo.png".into(), Path::new("/workspace"));
    let with_photo = Submission { media: vec![photo], ..Submission::from("what is this?") };
    core.submit(None, with_photo.clone());

    deliver(&mut core, prepared(vec![image()]));

    assert_eq!(restored(&mut core), Some(with_photo));
    assert_eq!(core.queued_prompts(), []);
    assert_eq!(
        texts(core.conversation()),
        ["ACP agent does not support image input."],
        "an unsent prompt stays out of the transcript"
    );
    assert_eq!(notices(&core, NoticeLevel::Error), ["ACP agent does not support image input."]);
}

#[test]
fn attachments_are_prepared_for_where_the_agent_runs() {
    for (config, expected) in [
        (SessionCoreConfigBuilder::new(), WorkspaceAccess::Local),
        (SessionCoreConfigBuilder::new().remote_workspace(), WorkspaceAccess::Remote),
    ] {
        let mut core = AgentSession::new(config.build());
        let notes = PromptAttachment::new("/workspace/notes.md".into(), Path::new("/workspace"));

        core.submit(None, Submission { mentions: vec![notes.clone()], ..Submission::from("read @notes.md") });

        let prepared = core.take_commands().into_iter().find_map(|command| match command {
            AgentCommand::PrepareSubmission { attachments, access } => Some((attachments, access)),
            _ => None,
        });
        assert_eq!(prepared, Some((vec![notes], expected)));
    }
}

#[test]
fn a_prompt_sends_its_text_before_its_attachments_and_leaves_blank_text_out() {
    let photo = PromptAttachment::new("/workspace/photo.png".into(), Path::new("/workspace"));
    for (text, expected) in
        [("describe this", vec![ContentBlock::from("describe this"), image()]), (" \n ", vec![image()])]
    {
        let images = acp::PromptCapabilities::new().image(acp::PromptImageCapabilities::new());
        let mut core = AgentSession::new(SessionCoreConfigBuilder::new().prompt_capabilities(images).build());
        core.submit(None, Submission { media: vec![photo.clone()], ..Submission::from(text) });

        deliver(&mut core, prepared(vec![image()]));

        assert_eq!(sent_prompts(&mut core), [expected], "{text:?}");
    }
}

#[test]
fn a_rejected_prompt_gives_its_submission_back() {
    for (rejection, expected_errors) in [
        (PromptRejection::Cancelled, Vec::new()),
        (PromptRejection::Failed("offline".into()), vec!["Failed to send prompt: offline"]),
    ] {
        let mut core = core();
        let link = acp::ResourceLink::new("bug.png", "cb://files/1").mime_type("image/png").size(5);
        let submission = Submission { links: vec![link.clone()], ..Submission::from("retry me") };
        let caller = RequestId::next();
        core.submit(Some(caller), submission.clone());
        let request_id = core.queued_prompts()[0].request_id;
        assert_eq!(sent_prompts(&mut core), [vec!["retry me".into(), ContentBlock::ResourceLink(link)]]);

        deliver(&mut core, answered(request_id, Err(rejection)));

        let effects = core.take_effects();
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::Reply(origin, CallerReply::SubmissionRestored(restored))
                if *origin == Some(caller) && *restored == submission
        )));
        assert_eq!(core.queued_prompts(), []);
        assert_eq!(notices(&core, NoticeLevel::Error), expected_errors);
        assert_eq!(notices(&core, NoticeLevel::Info), Vec::<&str>::new());
    }
}

#[test]
fn known_skills_are_referenced_before_prompt_text_when_the_agent_takes_skill_references() {
    let takes_skills = acp::PromptCapabilities::new().skill(acp::PromptSkillCapabilities::new());
    let mut skilled = AgentSession::new(SessionCoreConfigBuilder::new().prompt_capabilities(takes_skills).build());
    let mut plain = core();
    for core in [&mut skilled, &mut plain] {
        receive(core, commands(vec![skill("review"), skill("open-pull-request"), command("compact")]));
    }

    for (takes_skills, text, expected) in [
        (
            true,
            "/review the parser",
            vec![ContentBlock::Skill(acp::SkillReference::new("review")), "the parser".into()],
        ),
        (true, "/review", vec![ContentBlock::Skill(acp::SkillReference::new("review"))]),
        (true, "/compact now", vec!["/compact now".into()]),
        (true, "/reviewer", vec!["/reviewer".into()]),
        (
            true,
            "lgtm - /review",
            vec![ContentBlock::Skill(acp::SkillReference::new("review")), "lgtm - /review".into()],
        ),
        (
            true,
            "lgtm /review /open-pull-request /review",
            vec![
                ContentBlock::Skill(acp::SkillReference::new("review")),
                ContentBlock::Skill(acp::SkillReference::new("open-pull-request")),
                "lgtm /review /open-pull-request /review".into(),
            ],
        ),
        (
            true,
            "lgtm /review. /open-pull-request,",
            vec![
                ContentBlock::Skill(acp::SkillReference::new("review")),
                ContentBlock::Skill(acp::SkillReference::new("open-pull-request")),
                "lgtm /review. /open-pull-request,".into(),
            ],
        ),
        (true, "lgtm /unknown /reviewer", vec!["lgtm /unknown /reviewer".into()]),
        (false, "/review the parser", vec!["/review the parser".into()]),
        (false, "lgtm - /review", vec!["lgtm - /review".into()]),
    ] {
        let core = if takes_skills { &mut skilled } else { &mut plain };
        core.submit(None, Submission::from(text));
        assert_eq!(sent_prompts(core), [expected], "{text}, takes skills: {takes_skills}");
    }
}

#[test]
fn skills_complete_like_commands_that_take_the_rest_of_the_prompt() {
    let mut core = core();
    receive(&mut core, commands(vec![skill("review")]));

    let entries: Vec<_> =
        core.available_commands().iter().map(|entry| (entry.name.as_str(), entry.has_input)).collect();

    assert_eq!(entries, [("review", true)]);
}

#[test]
fn the_latest_prompt_suggestions_are_offered_and_one_is_sent_exactly_as_the_agent_wrote_it() {
    let mut core = core();
    receive(&mut core, suggestions(&["Run the tests", "Explain the diff"]));
    let replaced: Vec<_> = core.prompt_suggestions().iter().map(|suggestion| suggestion.id).collect();
    receive(&mut core, suggestions(&["Commit the fix"]));
    let [offered] = core.prompt_suggestions() else { panic!("each update replaces the list") };
    let offered = offered.clone();
    assert_eq!(offered.label, "Commit the fix");

    for id in replaced {
        assert!(!core.send_suggestion(None, id, "stale".into()), "a replaced suggestion is never sent");
    }
    assert!(core.send_suggestion(None, offered.id, offered.label.as_str().into()));

    assert_eq!(sent_prompts(&mut core), [vec![ContentBlock::from("Commit the fix")]]);
    assert_eq!(texts_of(core.queued_prompts()), ["Commit the fix"]);
}

#[test]
fn every_live_turn_reports_how_it_ended_and_a_replayed_one_reports_nothing() {
    for (stop_reason, expected) in [
        (StopReason::EndTurn, TurnOutcome::Completed),
        (StopReason::Cancelled, TurnOutcome::Cancelled),
        (StopReason::Refusal, TurnOutcome::Failed),
    ] {
        let mut core = core();
        started_turn(&mut core, "work");
        receive(&mut core, idle_notification("test-session", Some(stop_reason.clone())));
        assert_eq!(outcomes(&mut core), [expected]);

        core.resume_session(&SessionId::new("saved"), Path::new("/workspace"));
        receive(&mut core, running_notification("saved"));
        receive(&mut core, idle_notification("saved", Some(stop_reason)));
        assert_eq!(outcomes(&mut core), []);
    }
}

#[test]
fn an_answered_prompt_settles_under_its_key() {
    for (result, accepted) in [(Ok(()), true), (Err(PromptRejection::Cancelled), false)] {
        let mut core = core();
        let id = submit(&mut core, "first");
        let key = core.queued_prompts()[0].idempotency_key.clone();
        deliver(&mut core, answered(id, result));
        assert!(core.take_effects().iter().any(|effect| matches!(
            effect,
            Effect::PromptSettled { idempotency_key, accepted: settled } if (idempotency_key, *settled) == (&key, accepted)
        )));
    }
}

#[test]
fn a_prompt_interrupted_by_disconnect_is_restored_not_requeued() {
    for config in [SessionCoreConfigBuilder::new(), SessionCoreConfigBuilder::new().without_session_capabilities()] {
        let mut core = AgentSession::new(config.build());
        let id = submit(&mut core, "first");
        deliver(&mut core, answered(id, Err(PromptRejection::Interrupted)));
        assert_eq!(core.queued_prompts(), []);
        assert_eq!(restored(&mut core), Some(Submission::from("first")));
        assert!(
            notices(&core, NoticeLevel::Error)
                .contains(&"Failed to send prompt: the connection closed before the agent answered")
        );
    }
}

#[test]
fn only_a_finished_turn_is_announced_whether_it_goes_idle_before_or_after_its_prompt_is_answered() {
    let cancelled = || Reply::Answered(Err(PromptRejection::Cancelled));
    for (idle, answered, announced) in [
        (Reply::Idle(StopReason::EndTurn), Reply::Answered(Ok(())), 1),
        (Reply::Idle(StopReason::Cancelled), Reply::Answered(Ok(())), 0),
        (Reply::Idle(StopReason::Cancelled), cancelled(), 0),
        (Reply::Idle(StopReason::EndTurn), cancelled(), 0),
    ] {
        for replies in [[idle.clone(), answered.clone()], [answered, idle]] {
            let mut core = core();
            let request_id = started_turn(&mut core, "hello");

            assert_eq!(reply(&mut core, request_id, replies.clone()), announced, "{replies:?}");
        }
    }
}

#[test]
fn a_turn_is_announced_only_once_the_prompt_queued_behind_it_finishes_too() {
    let mut core = core();
    let first = started_turn(&mut core, "first");
    let second = submit(&mut core, "second");

    let first_replies = [Reply::Answered(Ok(())), Reply::Idle(StopReason::EndTurn)];
    assert_eq!(reply(&mut core, first, first_replies), 0, "the second prompt is still queued");

    receive(&mut core, running_notification("test-session"));
    let second_replies = [Reply::Idle(StopReason::EndTurn), Reply::Answered(Ok(()))];
    assert_eq!(reply(&mut core, second, second_replies), 1);
}

#[test]
fn a_new_session_starts_empty_and_keeps_the_previous_selections() {
    let mut core = AgentSession::new(SessionCoreConfigBuilder::new().config_options(vec![model("slow")]).build());
    receive(&mut core, on_session("test-session", message_chunk("old", "old message")));
    core.new_session();
    assert_eq!(core.conversation().items(), []);

    let created = NewSessionResponse::new("fresh").config_options(vec![model("fast")]);
    deliver(&mut core, CommandResult::NewSession(Ok(created)));

    assert_eq!(core.session_id(), &SessionId::new("fresh"));
    assert!(core.foreground().is_idle());
    assert!(core.take_commands().iter().any(|command| matches!(
        command,
        AgentCommand::SetConfigOption { request, .. }
            if request.session_id == SessionId::new("fresh") && request.config_id == acp::SessionConfigId::new("model") && request.value == "slow".into()
    )));
}

#[test]
fn a_new_session_starts_with_the_previous_selections_when_the_agent_takes_initial_options() {
    let config = SessionCoreConfigBuilder::new().config_options(vec![model("slow")]).session_options().build();
    let mut core = AgentSession::new(config);
    core.new_session();

    let requested = core.take_commands().into_iter().find_map(|command| match command {
        AgentCommand::NewSession { config_options, .. } => Some(config_options),
        _ => None,
    });
    assert_eq!(requested, Some(vec![acp::InitialSessionConfigOption::new("model", "slow")]));

    let created = NewSessionResponse::new("fresh").config_options(vec![model("slow")]);
    deliver(&mut core, CommandResult::NewSession(Ok(created)));
    let changes: Vec<_> = core
        .take_commands()
        .into_iter()
        .filter(|command| matches!(command, AgentCommand::SetConfigOption { .. }))
        .collect();
    assert!(changes.is_empty(), "the session already started with them: {changes:?}");
}

#[test]
fn a_new_session_that_rejoins_the_current_one_keeps_its_replay() {
    for replayed_first in [true, false] {
        let mut core = AgentSession::new(SessionCoreConfigBuilder::new().build());
        receive(&mut core, on_session("test-session", message_chunk("old", "old message")));
        core.new_session();

        let replay = on_session("test-session", user_message("replayed", vec!["replayed message".into()]));
        let rejoined = CommandResult::NewSession(Ok(NewSessionResponse::new("test-session")));
        if replayed_first {
            receive(&mut core, replay);
            deliver(&mut core, rejoined);
        } else {
            deliver(&mut core, rejoined);
            receive(&mut core, replay);
        }

        assert!(core.foreground().is_idle());
        let texts: Vec<_> = core.conversation().items().iter().filter_map(ConversationItem::text).collect();
        assert_eq!(texts, ["replayed message"], "replayed first: {replayed_first}");
    }
}

#[test]
fn resuming_a_session_replays_its_history_into_an_empty_conversation() -> Result<(), TestError> {
    run_local(async {
        let (agent, mut requests) = FakeAgent::new("current").replay_message("saved", "replayed answer").capture();
        let mut live = LiveSession::connect(agent, "/workspace", None).await?;
        receive(&mut live.core, on_session("current", message_chunk("old", "from the old session")));
        live.core.resume_session(&SessionId::new("saved"), Path::new("/saved"));
        live.run_until(|core| core.foreground().is_idle() && !core.conversation().items().is_empty()).await;

        let created = from_fn(|| requests.received::<acp::NewSessionRequest>().try_recv().ok()).count();
        assert_eq!(created, 1, "resuming never creates a session");
        assert_eq!(live.core.session_id(), &SessionId::new("saved"));
        assert_eq!(live.core.session().working_dir(), Path::new("/saved"));
        assert_eq!(texts(live.core.conversation()), ["replayed answer"]);
        assert!(!live.core.conversation().is_running());
        live.shutdown().await;
        Ok(())
    })
}

#[test]
fn a_cancelled_turn_keeps_its_final_output_and_ignores_a_stale_prompt_result() {
    let mut core = core();
    let request_id = started_turn(&mut core, "hello");

    deliver(&mut core, CommandResult::Notified(Ok(())));
    assert!(core.waiting_for_response(), "cancelling is not finishing");
    receive(&mut core, on_session("test-session", message_chunk("reply", "final output")));
    reply(&mut core, request_id, [Reply::Idle(StopReason::Cancelled), Reply::Answered(Ok(()))]);
    assert!(!core.waiting_for_response());

    deliver(&mut core, answered(RequestId::next(), Ok(())));

    assert!(!core.waiting_for_response(), "a result for no queued prompt changes nothing");
    assert_eq!(texts(core.conversation()).iter().filter(|text| *text == "final output").count(), 1);
}

#[test]
fn a_config_result_for_a_replaced_conversation_is_ignored() {
    let mut core = core();
    let stale = core.conversation().id();
    core.resume_session(&SessionId::new("restored"), Path::new("/workspace"));
    let resumed = acp::ResumeSessionResponse::new().config_options(vec![model("slow")]);
    deliver(&mut core, CommandResult::ResumeSession { session_id: SessionId::new("restored"), result: Ok(resumed) });

    let result = Ok(acp::SetSessionConfigOptionResponse::new(vec![]));
    deliver(&mut core, CommandResult::ConfigOptionsUpdated { conversation_id: stale, result });

    assert_eq!(core.session().config_options(), [LocalConfigOption::from_acp(model("slow"))]);
}

#[test]
fn a_resume_result_for_a_resume_no_longer_under_way_is_ignored() {
    let mut abandoned = core();
    abandoned.resume_session(&SessionId::new("wanted"), Path::new("/workspace"));
    let mut prompting = core();
    submit(&mut prompting, "current");

    for (mut core, resumed) in [(abandoned, "abandoned"), (prompting, "test-session")] {
        let foreground = format!("{:?}", core.foreground());
        let queued = core.queued_prompts().len();

        let result = Ok(acp::ResumeSessionResponse::new().config_options(vec![model("slow")]));
        deliver(&mut core, CommandResult::ResumeSession { session_id: SessionId::new(resumed), result });

        assert_eq!(format!("{:?}", core.foreground()), foreground, "{resumed}");
        assert_eq!(core.queued_prompts().len(), queued, "{resumed}");
        assert!(core.session().config_options().is_empty(), "{resumed}");
    }
}

#[test]
fn an_agent_config_update_replaces_the_session_selections() {
    let mode = mode_select("plan", &[("plan", "Plan"), ("code", "Code")]);
    let mut core = AgentSession::new(SessionCoreConfigBuilder::new().config_options(vec![model("slow"), mode]).build());
    assert_eq!(selections(&core), [("model", "slow"), ("mode", "plan")]);

    let update = SessionUpdate::ConfigOptionUpdate(acp::ConfigOptionUpdate::new(vec![model("fast")]));
    receive(&mut core, on_session("test-session", update));

    assert_eq!(selections(&core), [("model", "fast")]);
    assert!(matches!(core.take_effects()[..], [Effect::SessionSettingsChanged(SessionSetting::ConfigOptions)]));
}

#[test]
fn an_auth_status_update_replaces_the_reported_status() {
    let mut core = core();
    let accounts = vec![acp::AuthAccount::new("Codex")];

    receive(
        &mut core,
        AcpEvent::AuthStatusUpdated(
            acp::AuthStatusUpdateNotification::new(acp::AuthState::Authenticated).accounts(accounts.clone()),
        ),
    );

    let expected = acp::AuthStatusResponse::new(acp::AuthState::Authenticated).accounts(accounts);
    assert_eq!(core.session().auth_status(), Some(&expected));
    assert!(matches!(core.take_effects()[..], [Effect::SessionSettingsChanged(SessionSetting::AuthStatus)]));
}

#[test]
fn an_agent_with_auth_status_reports_who_is_signed_in() -> Result<(), TestError> {
    run_local(async {
        let status = acp::AuthStatusResponse::new(acp::AuthState::Authenticated)
            .accounts(vec![acp::AuthAccount::new("Anthropic API key")]);
        let agent = FakeAgent::new("signed-in").auth_status(status.clone());
        let mut live = LiveSession::connect(agent, "/workspace", None).await?;

        live.core.fetch_auth_status();
        live.run_until(|core| core.session().auth_status().is_some()).await;

        assert_eq!(live.core.session().auth_status(), Some(&status));
        live.shutdown().await;
        Ok(())
    })
}

#[test]
fn answering_the_question_the_agent_waits_on_sends_the_answer() -> Result<(), TestError> {
    run_local(async {
        let mut core = core();
        let answer = ask(&mut core).await;
        let (id, _) = core.elicitation().ok_or("a waiting question")?;

        core.answer_elicitation(id, ElicitationAnswer::Decline);

        assert!(core.elicitation().is_none());
        assert!(matches!(answer.await?.action, ElicitationAction::Decline));
        Ok(())
    })
}

#[test]
fn a_question_no_client_can_answer_is_declined_without_asking_the_user() -> Result<(), TestError> {
    run_local(async {
        let mut core = core();
        let params: CreateElicitationRequest = serde_json::from_value(serde_json::json!({
            "mode": "form",
            "sessionId": "test-session",
            "message": "Mixed schema",
            "requestedSchema": {
                "type": "object",
                "properties": { "name": { "type": "string" }, "future": { "type": "future_widget" } },
                "required": ["future"]
            }
        }))?;
        let (event, answer) = elicitation_event(params).await;

        receive(&mut core, event);

        assert!(core.elicitation().is_none());
        assert!(core.take_effects().is_empty());
        assert!(matches!(answer.await?.action, ElicitationAction::Decline));
        Ok(())
    })
}

#[test]
fn cancelling_the_turn_withdraws_the_question() -> Result<(), TestError> {
    run_local(async {
        let mut core = core();
        let answer = ask(&mut core).await;

        core.cancel();

        assert!(core.elicitation().is_none());
        assert!(matches!(answer.await?.action, ElicitationAction::Cancel));
        Ok(())
    })
}

#[test]
fn a_permission_request_waits_for_the_user_and_sends_the_option_they_chose() {
    run_local(async {
        let mut live = asked_permission().await;
        let Some((id, Elicitation::Permission { title, options, .. })) = live.core.elicitation() else {
            panic!("the permission request waits for the user");
        };
        assert_eq!(title, "Run rm?");
        let names: Vec<_> = options.iter().map(|option| option.name.as_str()).collect();
        assert_eq!(names, ["Allow once", "Reject"]);

        live.core.answer_elicitation(id, ElicitationAnswer::Choose("reject".into()));
        let answer = turn_answer(&mut live).await;

        assert!(answer.contains(r#""optionId":"reject""#), "{answer}");
        live.shutdown().await;
    });
}

#[test]
fn a_dismissed_permission_request_is_cancelled() -> Result<(), TestError> {
    run_local(async {
        let mut live = asked_permission().await;
        let (id, _) = live.core.elicitation().ok_or("a waiting question")?;

        live.core.answer_elicitation(id, ElicitationAnswer::Decline);
        let answer = turn_answer(&mut live).await;

        assert!(answer.contains("cancelled"), "{answer}");
        live.shutdown().await;
        Ok(())
    })
}

#[test]
fn a_question_the_agent_withdraws_stops_waiting_for_the_user() -> Result<(), TestError> {
    run_local(async {
        let options = vec![acp::PermissionOption::new("allow", "Allow once", acp::PermissionOptionKind::AllowOnce)];
        let agent = FakeAgent::new("asking").prompt_asks("Run rm?", Question::Permission(options));
        let (agent, requests) = agent.capture();
        let mut live = LiveSession::connect(agent, "/workspace", None).await?;
        live.core.submit(None, Submission::from("clean up"));
        live.run_until(|core| core.elicitation().is_some()).await;

        let option = acp::PermissionOption::new("allow", "Allow", acp::PermissionOptionKind::AllowOnce);
        let _answer = requests.turns.ask(acp::RequestPermissionRequest::new("child", "Continue?", vec![option]));
        live.run_until(|core| matches!(core.elicitation(), Some((_, Elicitation::Permission { title, .. })) if title == "Continue?")).await;
        let sources = live.core.questions().map(|(_, source, _)| source).collect::<Vec<_>>();
        assert_eq!(sources, [Some("asking"), Some("child")]);

        requests.turns.withdraw();

        live.run_until(|core| core.questions().len() == 1).await;
        assert_eq!(live.core.questions().next().and_then(|(_, source, _)| source), Some("asking"));
        live.shutdown().await;
        Ok(())
    })
}

#[test]
fn views_learn_the_branch_of_the_local_checkout_the_session_works_in() -> Result<(), TestError> {
    run_local(async {
        let repo = TestWorkspace::new().file("README.md", "hi").git_init();
        repo.commit("first");
        let (agent, mut requests) = FakeAgent::new("plain").capture();
        let mut live = LiveSession::connect(agent, repo.root(), None).await?;
        let unread = initial_workspace_status(repo.root());
        let mut view = SessionView::new(SessionCoreConfigBuilder::new().workspace_status(unread).build());

        live.core.refresh_workspace_status();
        while view.session().workspace_status().git_ref.is_none() {
            live.dispatch();
            let input = live.runtime.next().await;
            live.receive(input);
            view.on_input(live.core.native_update(&mut Vec::new(), Vec::new()));
        }

        assert_eq!(view.session().working_dir(), repo.root());
        assert_eq!(view.session().workspace_status().git_ref.as_deref(), Some("main"));
        assert!(requests.received::<ExtensionMethod>().try_recv().is_err(), "no Aether extension is asked for");
        live.shutdown().await;
        Ok(())
    })
}

#[test]
fn remote_workspace_status_never_reads_a_local_checkout_or_queries_the_agent() {
    let mut core = AgentSession::new(SessionCoreConfigBuilder::new().remote_workspace().build());
    core.refresh_workspace_status();
    assert!(core.take_commands().is_empty());
}

#[test]
fn a_workspace_move_cannot_start_while_a_prompt_runs_or_another_move_is_under_way() {
    let mut running = workspace_core();
    submit(&mut running, "hello");
    let mut listing = workspace_core();
    listing.begin_workspace_move();
    assert_eq!(listing.take_commands().len(), 1);

    for mut core in [running, listing] {
        let before = format!("{:?}", core.foreground());

        core.begin_workspace_move();

        assert_eq!(core.take_commands().len(), 0, "no second listing is asked for");
        assert_eq!(format!("{:?}", core.foreground()), before);
        assert_eq!(
            notices(&core, NoticeLevel::Info),
            ["Cannot move workspace while a prompt or session transition is in progress"]
        );
    }
}

#[test]
fn a_failed_session_transition_reports_why_and_leaves_the_session_usable() {
    type Start = fn(&mut AgentSession);
    type Failure = fn() -> CommandResult;
    let cases: [(Start, Failure, &str); 6] = [
        (AgentSession::new_session, || CommandResult::NewSession(Err(offline())), "Failed to create new session"),
        (AgentSession::list_sessions, || CommandResult::SessionsListed(Err(offline())), "Failed to list sessions"),
        (
            |core| core.resume_session(&SessionId::new("saved"), Path::new("/saved")),
            || CommandResult::ResumeSession { session_id: SessionId::new("saved"), result: Err(offline()) },
            "Failed to resume session",
        ),
        (
            AgentSession::begin_workspace_move,
            || CommandResult::WorkspacesListed(Err(offline())),
            "Failed to list workspaces",
        ),
        (pick_other_workspace, || CommandResult::WorkspaceMoved(Err(offline())), "Workspace move failed"),
        (
            |core| move_to(core, "/other"),
            || CommandResult::ResumeSession { session_id: SessionId::new("test-session"), result: Err(offline()) },
            "Failed to resume session",
        ),
    ];
    for (start, failure, expected) in cases {
        let mut core = workspace_core();
        start(&mut core);

        deliver(&mut core, failure());

        assert!(core.foreground().is_idle(), "{expected}");
        assert_eq!(notices(&core, NoticeLevel::Error), [format!("{expected}: ACP protocol error: offline")]);
        submit(&mut core, "retry");
    }
}

#[test]
fn a_moved_session_reloads_in_its_new_workspace_before_it_takes_new_work() {
    let mut core = workspace_core();
    receive(&mut core, on_session("test-session", message_chunk("old", "from before the move")));

    move_to(&mut core, "/other");

    assert!(matches!(core.foreground(), ForegroundOperation::ResumingSession { moved: true, .. }));
    assert_eq!(core.session().working_dir(), Path::new("/other"));
    assert_eq!(core.conversation().items(), [], "the old transcript is replaced by the replay");
    assert!(core.take_commands().iter().any(|command| matches!(
        command,
        AgentCommand::ResumeSession { session_id, cwd } if session_id.0.as_ref() == "test-session" && cwd == Path::new("/other")
    )));

    core.new_session();
    core.submit(None, Submission::from("too early"));
    assert!(core.take_commands().is_empty());
    assert_eq!(restored(&mut core), Some(Submission::from("too early")));

    receive(&mut core, on_session("test-session", user_message("replayed", vec!["replayed message".into()])));
    let result = Ok(acp::ResumeSessionResponse::new());
    deliver(&mut core, CommandResult::ResumeSession { session_id: SessionId::new("test-session"), result });

    assert!(core.foreground().is_idle());
    assert_eq!(
        notices(&core, NoticeLevel::Info),
        ["Cannot clear while a prompt or session transition is in progress", "Moved to /other"]
    );
    assert!(core.conversation().items().iter().any(|item| item.text().is_some_and(|text| text == "replayed message")));

    core.resume_session(&SessionId::new("another"), Path::new("/tmp"));
    assert_eq!(core.conversation().items(), [], "resuming elsewhere leaves the move behind");
}

#[derive(Debug, Clone)]
enum Reply {
    Idle(StopReason),
    Answered(Result<(), PromptRejection>),
}

fn core() -> AgentSession {
    AgentSession::new(SessionCoreConfigBuilder::new().build())
}

fn workspace_core() -> AgentSession {
    AgentSession::new(SessionCoreConfigBuilder::new().workspace_move().build())
}

fn pick_other_workspace(core: &mut AgentSession) {
    core.begin_workspace_move();
    deliver(core, CommandResult::WorkspacesListed(Ok(WorkspaceListResponse { workspaces: other_workspace() })));
    core.move_workspace(WorkspaceMoveTarget::Existing { path: "/other".into() });
}

fn move_to(core: &mut AgentSession, new_cwd: &str) {
    pick_other_workspace(core);
    deliver(core, CommandResult::WorkspaceMoved(Ok(WorkspaceMoveResponse { new_cwd: PathBuf::from(new_cwd) })));
}

fn other_workspace() -> Vec<WorkspaceEntry> {
    vec![
        WorkspaceEntry { path: "/workspace".into(), is_current: true },
        WorkspaceEntry { path: "/other".into(), is_current: false },
    ]
}

fn outcomes(core: &mut AgentSession) -> Vec<TurnOutcome> {
    core.take_effects()
        .into_iter()
        .filter_map(|effect| match effect {
            Effect::TurnEnded(outcome) => Some(outcome),
            _ => None,
        })
        .collect()
}

fn answered(request_id: RequestId, result: Result<(), PromptRejection>) -> CommandResult {
    CommandResult::Prompt { request_id, result }
}

fn submit(core: &mut AgentSession, text: &str) -> RequestId {
    core.submit(None, Submission::from(text));
    let prompts: Vec<_> = core
        .take_commands()
        .into_iter()
        .filter_map(|command| match command {
            AgentCommand::Prompt { request_id, request }
                if matches!(request.prompt.first(), Some(ContentBlock::Text(sent)) if sent.text == text) =>
            {
                Some(request_id)
            }
            _ => None,
        })
        .collect();
    let [request_id] = prompts[..] else { panic!("expected one prompt for {text:?}") };
    request_id
}

fn started_turn(core: &mut AgentSession, text: &str) -> RequestId {
    let request_id = submit(core, text);
    receive(core, running_notification("test-session"));
    request_id
}

fn reply(core: &mut AgentSession, request_id: RequestId, replies: impl IntoIterator<Item = Reply>) -> usize {
    for reply in replies {
        match reply {
            Reply::Idle(stop_reason) => receive(core, idle_notification("test-session", Some(stop_reason))),
            Reply::Answered(result) => deliver(core, answered(request_id, result)),
        }
    }
    core.take_effects().iter().filter(|effect| matches!(effect, Effect::TurnFinished)).count()
}

fn commands(commands: Vec<acp::AvailableCommand>) -> acp::UpdateSessionNotification {
    let update = SessionUpdate::AvailableCommandsUpdate(acp::AvailableCommandsUpdate::new(commands));
    acp::UpdateSessionNotification::new("test-session", update)
}

fn suggestions(texts: &[&str]) -> acp::UpdateSessionNotification {
    let suggestions = texts.iter().map(|text| acp::PromptSuggestion::new(vec![(*text).into()])).collect();
    let update = SessionUpdate::PromptSuggestionsUpdate(acp::PromptSuggestionsUpdate::new(suggestions));
    acp::UpdateSessionNotification::new("test-session", update)
}

fn skill(name: &str) -> acp::AvailableCommand {
    acp::AvailableCommand::Skill(acp::Skill::new(name, "a skill"))
}

fn command(name: &str) -> acp::AvailableCommand {
    acp::AvailableCommand::Command(acp::Command::new(name, "a command"))
}

fn sent_prompts(core: &mut AgentSession) -> Vec<Vec<ContentBlock>> {
    core.take_commands()
        .into_iter()
        .filter_map(|command| match command {
            AgentCommand::Prompt { request, .. } => Some(request.prompt),
            _ => None,
        })
        .collect()
}

fn texts_of(prompts: &[QueuedPrompt]) -> Vec<&str> {
    prompts.iter().map(|prompt| prompt.submission.text.as_str()).collect()
}

fn restored(core: &mut AgentSession) -> Option<Submission> {
    core.take_effects().into_iter().find_map(|effect| match effect {
        Effect::Reply(_, CallerReply::SubmissionRestored(submission)) => Some(submission),
        _ => None,
    })
}

fn prepared(blocks: Vec<ContentBlock>) -> CommandResult {
    CommandResult::SubmissionPrepared(AttachmentOutcome { blocks, warnings: vec![] })
}

fn image() -> ContentBlock {
    ContentBlock::Image(ImageContent::new("aGk=", "image/png"))
}

fn model(current: &str) -> SessionConfigOption {
    model_select(current, &[("fast", "Fast"), ("slow", "Slow")])
}

fn selections(core: &AgentSession) -> Vec<(&str, &str)> {
    core.session()
        .config_options()
        .iter()
        .filter_map(|option| Some((option.id.as_str(), option.current_value()?)))
        .collect()
}

async fn asked_permission() -> LiveSession {
    let options = vec![
        acp::PermissionOption::new("allow", "Allow once", acp::PermissionOptionKind::AllowOnce),
        acp::PermissionOption::new("reject", "Reject", acp::PermissionOptionKind::RejectOnce),
    ];
    let agent = FakeAgent::new("asking").prompt_asks("Run rm?", Question::Permission(options));
    let mut live = LiveSession::connect(agent, "/workspace", None).await.unwrap();
    live.core.submit(None, Submission::from("clean up"));
    live.run_until(|core| core.elicitation().is_some()).await;
    live
}

async fn turn_answer(live: &mut LiveSession) -> String {
    live.run_until(|core| !core.conversation().is_running() && texts(core.conversation()).len() == 2).await;
    texts(live.core.conversation()).pop().unwrap_or_default()
}

async fn ask(core: &mut AgentSession) -> oneshot::Receiver<CreateElicitationResponse> {
    let params = CreateElicitationRequest::new(
        ElicitationFormMode::new(ElicitationSessionScope::new("test-session"), ElicitationSchema::new()),
        "Continue?",
    );
    let (event, answer) = elicitation_event(params).await;
    receive(core, event);
    answer
}

async fn elicitation_event(
    params: CreateElicitationRequest,
) -> (AcpEvent, oneshot::Receiver<CreateElicitationResponse>) {
    let (cx, peer) = test_connection().await;
    let (captured, (sent, answer)) = (peer.capture_next_elicitation(), oneshot::channel());
    let asked = cx.send_request(params.clone());
    spawn_local(async move {
        if let Ok(response) = asked.block_task().await {
            let _ = sent.send(response);
        }
    });
    let responder = captured.await.expect("the client captures the request");
    (AcpEvent::ElicitationRequest { params: Box::new(params), responder }, answer)
}
