use crate::support::{LiveSession, TestError, deliver, notices, offline, receive, run_local};
use agent_client_protocol::v2::schema::{
    self as acp, ContentBlock, CreateElicitationRequest, CreateElicitationResponse, ElicitationAction,
    ElicitationFormMode, ElicitationSchema, ElicitationSessionScope, ImageContent, NewSessionResponse,
    SessionConfigOption, SessionId, SessionUpdate, StopReason,
};
use clankerdiff_client::{ClientState, ConnectionState};
use clankerdiff_core::{BaseSelection, DiffReviewEvent, RepoPath, testing::DocumentBuilder};
use foxfire_acp::aether::{WorkspaceEntry, WorkspaceListResponse, WorkspaceMoveResponse, WorkspaceMoveTarget};
use foxfire_acp::client::AcpEvent;
use foxfire_acp::conversation::{ConversationItem, NoticeLevel};
use foxfire_acp::testing::{
    FakeAgent, Question, idle_notification, message_chunk, mode_select, model_select, on_session, pricing_content,
    running_notification, test_connection, texts, user_message,
};
use foxfire_core::command::{
    AgentCommand, Command, CommandResult, GitReviewCommand, PromptRejection, Reply as CallerReply, RequestId,
    ReviewSource,
};
use foxfire_core::composer::attachment::{AttachmentOutcome, PromptAttachment};
use foxfire_core::composer::file_listing::FileListing;
use foxfire_core::composer::submission::Submission;
use foxfire_core::elicitation::{Elicitation, ElicitationAnswer};
use foxfire_core::session_config_view::LocalConfigOption;
use foxfire_core::session_core::{Effect, ForegroundOperation, QueuedPrompt, SessionCore, prompt_suggestion_text};
use foxfire_core::session_model::{SessionSetting, WorkspaceAccess, WorkspaceStatus};
use foxfire_core::testing::TestWorkspace;
use foxfire_core::testing::{FakeGit, SessionCoreConfigBuilder};
use std::path::{Path, PathBuf};
use tokio::sync::oneshot;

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
        let mut core = SessionCore::new(config.build());
        let notes = PromptAttachment::new("/workspace/notes.md".into(), Path::new("/workspace"));

        core.submit(None, Submission { mentions: vec![notes.clone()], ..Submission::from("read @notes.md") });

        let prepared = core.take_effects().into_iter().find_map(|effect| match effect {
            Effect::Dispatch(Command::PrepareSubmission { attachments, access }) => Some((attachments, access)),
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
        let mut core = SessionCore::new(SessionCoreConfigBuilder::new().prompt_capabilities(images).build());
        core.submit(None, Submission { media: vec![photo.clone()], ..Submission::from(text) });

        deliver(&mut core, prepared(vec![image()]));

        let sent: Vec<_> = agent_commands(&mut core)
            .into_iter()
            .filter_map(|command| match command {
                AgentCommand::Prompt { request, .. } => Some(request.prompt),
                _ => None,
            })
            .collect();
        assert_eq!(sent, [expected], "{text:?}");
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
    let mut skilled = SessionCore::new(SessionCoreConfigBuilder::new().prompt_capabilities(takes_skills).build());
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
    receive(&mut core, suggestions(&["Commit the fix"]));
    let offered: Vec<_> = core.prompt_suggestions().iter().map(prompt_suggestion_text).collect();
    assert_eq!(offered, ["Commit the fix"], "each update replaces the list");

    core.send_suggestion(None, 0);

    assert_eq!(sent_prompts(&mut core), [vec![ContentBlock::from("Commit the fix")]]);
    assert_eq!(texts_of(core.queued_prompts()), ["Commit the fix"]);
}

#[test]
fn a_prompt_the_connection_drops_is_kept_to_retry_only_by_an_agent_with_session_capabilities() {
    for retries in [true, false] {
        let config = SessionCoreConfigBuilder::new();
        let mut core = SessionCore::new(if retries { config } else { config.without_session_capabilities() }.build());
        let request_ids = [submit(&mut core, "first"), submit(&mut core, "second")];

        for request_id in request_ids {
            deliver(&mut core, answered(request_id, Err(PromptRejection::Interrupted)));
        }

        let case = format!("retries: {retries}");
        let kept = core.take_interrupted_prompts();
        assert_eq!(core.queued_prompts(), [], "{case}");
        if retries {
            assert_eq!(texts_of(&kept), ["first", "second"], "{case}");
            assert_ne!(kept[0].idempotency_key, kept[1].idempotency_key, "each submission has its own key");
            assert_eq!(restored(&mut core), None, "{case}");
            assert_eq!(notices(&core, NoticeLevel::Error), Vec::<&str>::new(), "{case}");
        } else {
            assert_eq!(kept, [], "{case}");
            assert_eq!(restored(&mut core), Some(Submission::from("first")), "{case}");
            assert!(
                notices(&core, NoticeLevel::Error)
                    .contains(&"Failed to send prompt: the connection closed before the agent answered"),
                "{case}"
            );
        }
    }
}

#[test]
fn a_finished_turn_is_announced_once_whether_it_goes_idle_before_or_after_its_prompt_is_answered() {
    for replies in [
        [Reply::Idle(StopReason::EndTurn), Reply::Answered(Ok(()))],
        [Reply::Answered(Ok(())), Reply::Idle(StopReason::EndTurn)],
    ] {
        let mut core = core();
        let request_id = started_turn(&mut core, "hello");

        assert_eq!(reply(&mut core, request_id, replies.clone()), 1, "{replies:?}");
    }
}

#[test]
fn a_cancelled_turn_is_never_announced() {
    let cancelled = [
        [Reply::Idle(StopReason::Cancelled), Reply::Answered(Ok(()))],
        [Reply::Answered(Ok(())), Reply::Idle(StopReason::Cancelled)],
        [Reply::Idle(StopReason::Cancelled), Reply::Answered(Err(PromptRejection::Cancelled))],
        [Reply::Answered(Err(PromptRejection::Cancelled)), Reply::Idle(StopReason::Cancelled)],
        [Reply::Idle(StopReason::EndTurn), Reply::Answered(Err(PromptRejection::Cancelled))],
        [Reply::Answered(Err(PromptRejection::Cancelled)), Reply::Idle(StopReason::EndTurn)],
    ];
    for replies in cancelled {
        let mut core = core();
        let request_id = started_turn(&mut core, "hello");

        assert_eq!(reply(&mut core, request_id, replies.clone()), 0, "{replies:?}");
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
fn a_loaded_artifact_is_handed_to_whoever_asked_for_it_and_not_kept() {
    let mut core = SessionCore::new(SessionCoreConfigBuilder::new().build());
    let page = pricing_content(1);
    let caller = RequestId::next();
    core.load_artifact(Some(caller), page.id());
    assert!(matches!(
        &core.take_effects()[..],
        [Effect::Dispatch(Command::LoadArtifact { session_id, id })] if session_id == core.session_id() && *id == page.id()
    ));

    deliver(&mut core, CommandResult::ArtifactLoaded { id: page.id(), result: Ok(page.clone()) });
    assert!(matches!(
        &core.take_effects()[..],
        [Effect::Reply(origin, CallerReply::ArtifactLoaded(loaded))] if *origin == Some(caller) && *loaded == page
    ));
    deliver(&mut core, CommandResult::ArtifactLoaded { id: page.id(), result: Ok(page) });
    assert!(core.take_effects().is_empty());
    assert_eq!(core.conversation().items(), []);
}

#[test]
fn a_new_session_starts_empty_and_keeps_the_previous_selections() {
    let mut core = SessionCore::new(SessionCoreConfigBuilder::new().config_options(vec![model("slow")]).build());
    core.notify("old notice");
    core.new_session();
    assert_eq!(core.conversation().items(), []);

    let created = NewSessionResponse::new("fresh").config_options(vec![model("fast")]);
    deliver(&mut core, CommandResult::NewSession(Ok(created)));

    assert_eq!(core.session_id(), &SessionId::new("fresh"));
    assert!(core.foreground().is_idle());
    assert!(core.take_effects().iter().any(|effect| matches!(
        effect,
        Effect::Dispatch(Command::Agent(AgentCommand::SetConfigOption { request, .. }))
            if request.session_id == SessionId::new("fresh") && request.config_id == acp::SessionConfigId::new("model") && request.value == "slow".into()
    )));
}

#[test]
fn a_new_session_starts_with_the_previous_selections_when_the_agent_takes_initial_options() {
    let config = SessionCoreConfigBuilder::new().config_options(vec![model("slow")]).session_options().build();
    let mut core = SessionCore::new(config);
    core.new_session();

    let requested = agent_commands(&mut core).into_iter().find_map(|command| match command {
        AgentCommand::NewSession { config_options, .. } => Some(config_options),
        _ => None,
    });
    assert_eq!(requested, Some(vec![acp::InitialSessionConfigOption::new("model", "slow")]));

    let created = NewSessionResponse::new("fresh").config_options(vec![model("slow")]);
    deliver(&mut core, CommandResult::NewSession(Ok(created)));
    let changes: Vec<_> = agent_commands(&mut core)
        .into_iter()
        .filter(|command| matches!(command, AgentCommand::SetConfigOption { .. }))
        .collect();
    assert!(changes.is_empty(), "the session already started with them: {changes:?}");
}

#[test]
fn a_new_session_that_rejoins_the_current_one_keeps_its_replay() {
    for replayed_first in [true, false] {
        let mut core = SessionCore::new(SessionCoreConfigBuilder::new().build());
        core.notify("old notice");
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
fn resuming_a_session_on_connecting_or_later_replays_its_history_into_an_empty_conversation() {
    for on_connect in [true, false] {
        run_local(async {
            let (agent, mut requests) = FakeAgent::new("current").replay_message("saved", "replayed answer").capture();
            let (cwd, request) =
                if on_connect { ("/saved", Some(SessionId::new("saved"))) } else { ("/workspace", None) };
            let mut live = LiveSession::connect(agent, cwd, request).await.unwrap();
            if !on_connect {
                live.core.notify("from the old session");
                live.core.resume_session(&SessionId::new("saved"), Path::new("/saved"));
            }
            live.run_until(|core| core.foreground().is_idle() && !core.conversation().items().is_empty()).await;

            let created = std::iter::from_fn(|| requests.new_session.try_recv().ok()).count();
            assert_eq!(created, usize::from(!on_connect), "resuming never creates a session");
            assert_eq!(live.core.session_id(), &SessionId::new("saved"));
            assert_eq!(live.core.session().working_dir(), Path::new("/saved"));
            assert_eq!(texts(live.core.conversation()), ["replayed answer"]);
            assert!(live.core.conversation().turn().is_idle());
            live.shutdown().await;
        });
    }
}

#[test]
fn a_git_review_reads_the_diff_the_agent_serves_or_else_the_working_tree_it_shares() {
    let served = review_source(&SessionCoreConfigBuilder::new().git_diff().remote_workspace());
    let shared = review_source(&SessionCoreConfigBuilder::new().working_dir("/repo"));
    let remote = review_source(&SessionCoreConfigBuilder::new().remote_workspace());

    assert!(matches!(served, Some(ReviewSource::Agent { session_id }) if session_id == SessionId::new("test-session")));
    assert!(matches!(shared, Some(ReviewSource::Local(path)) if path == Path::new("/repo")));
    assert!(matches!(remote, Some(ReviewSource::Unavailable(_))));
}

#[test]
fn an_agent_review_redetects_a_stale_remote_base_once_and_leaves_pins_alone() {
    let mut core = SessionCore::new(SessionCoreConfigBuilder::new().git_diff().remote_workspace().build());
    core.open_git_review();
    let mut refreshes = |document: DocumentBuilder| {
        let state = ClientState {
            snapshot: Some(document.build()),
            connection: ConnectionState::Connected,
            ..ClientState::default()
        };
        deliver(&mut core, CommandResult::GitReview(state.into()));
        core.take_effects().into_iter().any(|effect| {
            matches!(
                effect,
                Effect::Dispatch(Command::GitReview(GitReviewCommand::Event(
                    None,
                    DiffReviewEvent::SetBase(BaseSelection::Auto)
                )))
            )
        })
    };
    assert!(refreshes(DocumentBuilder::stale_review()));
    assert!(!refreshes(DocumentBuilder::stale_review()));
    assert!(!refreshes(DocumentBuilder::stale_review().pinned_to("agent/old")));
    assert!(refreshes(DocumentBuilder::stale_review()));
}

#[test]
fn a_git_review_lists_the_files_of_the_repository_it_reads_as_they_change() {
    run_local(async {
        let git = FakeGit::new("/repo").with_committed("src/lib.rs", "pub fn a() {}\n").with_untracked("notes.md", "n");
        let mut live = LiveSession::reviewing(git.clone()).await.unwrap();
        assert_eq!(live.core.files(), FileListing::Pending);

        live.core.ensure_git_review();
        live.run_until(|core| core.files() != FileListing::Pending).await;

        let FileListing::Listed(files) = live.core.files() else { panic!("listed: {:?}", live.core.files()) };
        assert_eq!(files.root, Path::new("/repo"));
        assert_eq!(files.paths.iter().map(RepoPath::as_str).collect::<Vec<_>>(), ["notes.md", "src/lib.rs"]);
        let mention = files.attachment(&files.paths[1]);
        assert_eq!(
            (mention.path.as_path(), mention.display_name.as_str()),
            (Path::new("/repo/src/lib.rs"), "src/lib.rs")
        );

        git.add_file("src/new.rs", "pub fn b() {}\n");
        live.run_until(|core| matches!(core.files(), FileListing::Listed(files) if files.paths.len() == 3)).await;
        live.shutdown().await;
    });
}

#[test]
fn files_outside_a_repository_fail_with_the_reason() {
    run_local(async {
        let mut live = LiveSession::reviewing(FakeGit::not_a_repository("/repo")).await.unwrap();

        live.core.ensure_git_review();
        live.run_until(|core| core.files() != FileListing::Pending).await;

        assert!(
            matches!(live.core.files(), FileListing::Failed(reason) if reason.contains("not inside a Git worktree")),
            "{:?}",
            live.core.files()
        );
        live.shutdown().await;
    });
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
fn a_stale_acp_request_cannot_change_the_current_agent_session() {
    let mut core = SessionCore::new(SessionCoreConfigBuilder::new().config_options(vec![model("slow")]).build());
    core.set_config_option(acp::SetSessionConfigOptionRequest::new("previous", "model", "fast"));
    assert_eq!(core.session().config_options()[0].current_value(), Some("slow"));
    assert!(core.take_effects().is_empty());
}

#[test]
fn selecting_a_value_announces_the_new_setting_before_asking_the_agent_to_apply_it() {
    let mut core = SessionCore::new(SessionCoreConfigBuilder::new().config_options(vec![model("slow")]).build());

    core.set_config_option(acp::SetSessionConfigOptionRequest::new(core.session_id().clone(), "model", "fast"));

    assert!(matches!(
        core.take_effects()[..],
        [
            Effect::SessionSettingsChanged(SessionSetting::ConfigOptions),
            Effect::Dispatch(Command::Agent(AgentCommand::SetConfigOption { .. }))
        ]
    ));
    assert_eq!(core.session().config_options()[0].current_value(), Some("fast"));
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
    let mut core = SessionCore::new(SessionCoreConfigBuilder::new().config_options(vec![model("slow"), mode]).build());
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
fn an_agent_with_auth_status_reports_who_is_signed_in() {
    run_local(async {
        let status = acp::AuthStatusResponse::new(acp::AuthState::Authenticated)
            .accounts(vec![acp::AuthAccount::new("Anthropic API key")]);
        let agent = FakeAgent::new("signed-in").auth_status(status.clone());
        let mut live = LiveSession::connect(agent, "/workspace", None).await.unwrap();

        live.core.refresh_auth_status();
        live.run_until(|core| core.session().auth_status().is_some()).await;

        assert_eq!(live.core.session().auth_status(), Some(&status));
        live.shutdown().await;
    });
}

#[test]
fn an_agent_without_auth_status_is_not_asked_for_it() {
    let mut core = core();

    core.refresh_auth_status();

    assert!(core.take_effects().is_empty());
    assert_eq!(core.session().auth_status(), None);
}

#[test]
fn answering_the_question_the_agent_waits_on_sends_the_answer() {
    run_local(async {
        let mut core = core();
        let answer = ask(&mut core).await;
        let (id, _) = core.elicitation().expect("the question waits");

        core.answer_elicitation(id, ElicitationAnswer::Decline);

        assert!(core.elicitation().is_none());
        assert!(matches!(answer.await.unwrap().action, ElicitationAction::Decline));
    });
}

#[test]
fn a_question_no_client_can_answer_is_declined_without_asking_the_user() {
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
        }))
        .unwrap();
        let (event, answer) = elicitation_event(params).await;

        receive(&mut core, event);

        assert!(core.elicitation().is_none());
        assert!(core.take_effects().is_empty());
        assert!(matches!(answer.await.unwrap().action, ElicitationAction::Decline));
    });
}

#[test]
fn a_new_question_replaces_the_one_before_and_cancels_it() {
    run_local(async {
        let mut core = core();
        let first = ask(&mut core).await;
        let (first_id, _) = core.elicitation().unwrap();

        let _second = ask(&mut core).await;
        core.answer_elicitation(first_id, ElicitationAnswer::Decline);

        assert!(matches!(first.await.unwrap().action, ElicitationAction::Cancel));
        assert!(core.elicitation().is_some_and(|(id, _)| id != first_id), "a late answer leaves the new question");
    });
}

#[test]
fn cancelling_the_turn_or_losing_the_connection_withdraws_the_question() {
    let cancel: fn(&mut SessionCore) =
        |core| core.cancel(acp::CancelSessionNotification::new(core.session_id().clone()));
    for withdraw in [cancel, |core| receive(core, AcpEvent::ConnectionClosed)] {
        run_local(async {
            let mut core = core();
            let answer = ask(&mut core).await;

            withdraw(&mut core);

            assert!(core.elicitation().is_none());
            assert!(core.take_effects().iter().any(|effect| matches!(effect, Effect::ElicitationDismissed)));
            assert!(matches!(answer.await.unwrap().action, ElicitationAction::Cancel));
        });
    }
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
fn a_dismissed_permission_request_is_cancelled() {
    run_local(async {
        let mut live = asked_permission().await;
        let (id, _) = live.core.elicitation().unwrap();

        live.core.answer_elicitation(id, ElicitationAnswer::Decline);
        let answer = turn_answer(&mut live).await;

        assert!(answer.contains("cancelled"), "{answer}");
        live.shutdown().await;
    });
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
        assert_eq!(live.core.questions().map(|(_, source, _)| source).collect::<Vec<_>>(), [Some("child")]);

        requests.turns.withdraw();

        live.run_until(|core| core.elicitation().is_none()).await;
        live.shutdown().await;
        Ok(())
    })
}

#[test]
fn an_agent_without_the_workspace_extension_has_its_branch_read_from_the_local_checkout() {
    run_local(async {
        let repo = TestWorkspace::new().file("README.md", "hi").git_init();
        repo.commit("first");
        let (agent, mut requests) = FakeAgent::new("plain").capture();
        let mut live = LiveSession::connect(agent, repo.root(), None).await.unwrap();

        live.core.refresh_workspace_status();
        live.run_until(|core| core.session().workspace_status().git_ref.is_some()).await;

        assert_eq!(live.core.session().workspace_status().git_ref.as_deref(), Some("main"));
        assert!(requests.extensions.try_recv().is_err(), "no Aether extension is asked for");
        live.shutdown().await;
    });
}

#[test]
fn an_agent_with_the_workspace_extension_reports_the_status_itself() {
    run_local(async {
        let served = WorkspaceStatus { display_dir: "~/served".into(), git_ref: Some("served-branch".into()) };
        let (agent, mut requests) = FakeAgent::new("aether").workspace_status("aether", served.clone()).capture();
        let mut live = LiveSession::connect(agent, "/workspace", None).await.unwrap();

        live.core.refresh_workspace_status();
        live.run_until(|core| core.session().workspace_status().git_ref.is_some()).await;

        assert_eq!(live.core.session().workspace_status(), &served);
        assert_eq!(requests.extensions.try_recv().ok().as_deref(), Some("_aether/workspace_status"));
        live.shutdown().await;
    });
}

#[test]
fn a_workspace_move_cannot_start_while_a_prompt_runs_or_another_move_is_under_way() {
    let mut running = workspace_core();
    submit(&mut running, "hello");
    let mut listing = workspace_core();
    listing.begin_workspace_move();
    assert_eq!(agent_commands(&mut listing).len(), 1);

    for mut core in [running, listing] {
        let before = format!("{:?}", core.foreground());

        core.begin_workspace_move();

        assert_eq!(agent_commands(&mut core).len(), 0, "no second listing is asked for");
        assert_eq!(format!("{:?}", core.foreground()), before);
        assert_eq!(
            notices(&core, NoticeLevel::Info),
            ["Cannot move workspace while a prompt is running or another move is in progress"]
        );
    }
}

#[test]
fn a_failed_session_transition_reports_why_and_leaves_the_session_usable() {
    type Start = fn(&mut SessionCore);
    type Failure = fn() -> CommandResult;
    let cases: [(Start, Failure, &str); 6] = [
        (SessionCore::new_session, || CommandResult::NewSession(Err(offline())), "Failed to create new session"),
        (SessionCore::list_sessions, || CommandResult::SessionsListed(Err(offline())), "Failed to list sessions"),
        (
            |core| core.resume_session(&SessionId::new("saved"), Path::new("/saved")),
            || CommandResult::ResumeSession { session_id: SessionId::new("saved"), result: Err(offline()) },
            "Failed to resume session",
        ),
        (
            SessionCore::begin_workspace_move,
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
    core.notify("from before the move");

    move_to(&mut core, "/other");

    assert!(matches!(core.foreground(), ForegroundOperation::ResumingSession { moved: true, .. }));
    assert_eq!(core.session().working_dir(), Path::new("/other"));
    assert_eq!(core.conversation().items(), [], "the old transcript is replaced by the replay");
    assert!(agent_commands(&mut core).iter().any(|command| matches!(
        command,
        AgentCommand::ResumeSession { session_id, cwd } if session_id.0.as_ref() == "test-session" && cwd == Path::new("/other")
    )));

    core.new_session();
    core.submit(None, Submission::from("too early"));
    let effects = core.take_effects();
    assert!(!effects.iter().any(|effect| matches!(effect, Effect::Dispatch(Command::Agent(_)))));
    assert!(effects.iter().any(|effect| matches!(effect, Effect::Reply(None, CallerReply::SubmissionRestored(_)))));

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

#[test]
fn losing_the_connection_ends_a_workspace_pick() {
    let mut core = workspace_core();
    core.begin_workspace_move();
    deliver(&mut core, CommandResult::WorkspacesListed(Ok(WorkspaceListResponse { workspaces: other_workspace() })));
    assert!(matches!(core.foreground(), ForegroundOperation::PickingWorkspace));

    receive(&mut core, AcpEvent::ConnectionClosed);

    assert!(core.foreground().is_idle());
}

#[derive(Debug, Clone)]
enum Reply {
    Idle(StopReason),
    Answered(Result<(), PromptRejection>),
}

fn core() -> SessionCore {
    SessionCore::new(SessionCoreConfigBuilder::new().build())
}

fn workspace_core() -> SessionCore {
    SessionCore::new(SessionCoreConfigBuilder::new().workspace_move().build())
}

fn pick_other_workspace(core: &mut SessionCore) {
    core.begin_workspace_move();
    deliver(core, CommandResult::WorkspacesListed(Ok(WorkspaceListResponse { workspaces: other_workspace() })));
    core.move_workspace(WorkspaceMoveTarget::Existing { path: "/other".into() });
}

fn move_to(core: &mut SessionCore, new_cwd: &str) {
    pick_other_workspace(core);
    deliver(core, CommandResult::WorkspaceMoved(Ok(WorkspaceMoveResponse { new_cwd: PathBuf::from(new_cwd) })));
}

fn other_workspace() -> Vec<WorkspaceEntry> {
    vec![
        WorkspaceEntry { path: "/workspace".into(), is_current: true },
        WorkspaceEntry { path: "/other".into(), is_current: false },
    ]
}

fn agent_commands(core: &mut SessionCore) -> Vec<AgentCommand> {
    core.take_effects()
        .into_iter()
        .filter_map(|effect| match effect {
            Effect::Dispatch(Command::Agent(command)) => Some(command),
            _ => None,
        })
        .collect()
}

fn answered(request_id: RequestId, result: Result<(), PromptRejection>) -> CommandResult {
    CommandResult::Prompt { request_id, result }
}

fn submit(core: &mut SessionCore, text: &str) -> RequestId {
    core.submit(None, Submission::from(text));
    let prompts: Vec<_> = core
        .take_effects()
        .into_iter()
        .filter_map(|effect| match effect {
            Effect::Dispatch(Command::Agent(AgentCommand::Prompt { request_id, request }))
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

fn started_turn(core: &mut SessionCore, text: &str) -> RequestId {
    let request_id = submit(core, text);
    receive(core, running_notification("test-session"));
    request_id
}

fn reply(core: &mut SessionCore, request_id: RequestId, replies: impl IntoIterator<Item = Reply>) -> usize {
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

fn sent_prompts(core: &mut SessionCore) -> Vec<Vec<ContentBlock>> {
    agent_commands(core)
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

fn restored(core: &mut SessionCore) -> Option<Submission> {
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

fn selections(core: &SessionCore) -> Vec<(&str, &str)> {
    core.session()
        .config_options()
        .iter()
        .filter_map(|option| Some((option.id.as_str(), option.current_value()?)))
        .collect()
}

fn review_source(config: &SessionCoreConfigBuilder) -> Option<ReviewSource> {
    let mut core = SessionCore::new(config.build());
    core.open_git_review();
    core.take_effects().into_iter().find_map(|effect| match effect {
        Effect::Dispatch(Command::GitReview(GitReviewCommand::Open(source))) => Some(source),
        _ => None,
    })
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
    live.run_until(|core| core.conversation().turn().is_idle() && texts(core.conversation()).len() == 2).await;
    texts(live.core.conversation()).pop().unwrap_or_default()
}

async fn ask(core: &mut SessionCore) -> oneshot::Receiver<CreateElicitationResponse> {
    let params = CreateElicitationRequest::new(
        ElicitationFormMode::new(ElicitationSessionScope::new("test-session"), ElicitationSchema::new()),
        "Continue?",
    );
    let (event, answer) = elicitation_event(params).await;
    receive(core, event);
    assert!(core.take_effects().iter().any(|effect| matches!(effect, Effect::ElicitationRequested)));
    answer
}

async fn elicitation_event(
    params: CreateElicitationRequest,
) -> (AcpEvent, oneshot::Receiver<CreateElicitationResponse>) {
    let (cx, mut peer) = test_connection().await;
    let (responder, answer) = peer.fake_elicitation(&cx).await;
    (AcpEvent::ElicitationRequest { params: Box::new(params), responder }, answer)
}
