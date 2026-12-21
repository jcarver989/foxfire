use crate::support::{LiveSession, client_info, next_result, run_local};
use agent_client_protocol::Error;
use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v2::schema::{
    AgentCapabilities, AuthMethod, AuthMethodAgent, AuthMethodId, CancelSessionNotification, ContentBlock,
    ContentChunk, IdempotencyKey, Implementation, NewSessionResponse, PromptCapabilities, PromptImageCapabilities,
    PromptRequest, PromptResponse, ReplayFrom, ResumeSessionRequest, ResumeSessionResponse, SessionCapabilities,
    SessionConfigId, SessionConfigOption, SessionConfigOptionValue, SessionId, SessionUpdate,
    SetSessionConfigOptionRequest, StopReason, TextContent, UpdateSessionNotification,
};
use foxfire_acp::aether::{AetherCapabilities, RemoteServerInfo};
use foxfire_acp::client::{AcpClientError, AcpEvent};
use foxfire_acp::conversation::Conversation;
use foxfire_acp::testing::{
    FakeAgent, FakeAgentRequests, idle_notification, model_select, running_notification, session_preview, texts,
    v1_agent,
};
use foxfire_core::command::RequestId;
use foxfire_core::command::{AgentCommand, Command, CommandResult, PromptRejection, Reply};
use foxfire_core::composer::submission::Submission;
use foxfire_core::connection::Connection;
use foxfire_core::connection::ConnectionError;
use foxfire_core::runtime::SessionRuntime;
use foxfire_core::session_core::SessionCoreConfig;
use foxfire_core::session_model::WorkspaceAccess;
use foxfire_core::testing::SessionCoreConfigBuilder;
use std::path::{Path, PathBuf};

#[test]
fn connection_negotiates_v2_and_projects_optional_capabilities() {
    run_local(async {
        let image = SessionCapabilities::new().prompt(PromptCapabilities::new().image(PromptImageCapabilities::new()));
        let (config, mut runtime, mut peer) = connect(Some(image)).await;
        let initialize = peer.initialize.recv().await.unwrap();
        assert_eq!(initialize.protocol_version, ProtocolVersion::V2);
        assert_eq!(initialize.info, client_info());
        let elicitation = initialize.capabilities.elicitation.unwrap();
        assert!(elicitation.form.is_some());
        assert!(elicitation.url.is_some());
        let session = initialize.capabilities.session.unwrap();
        assert!(session.prompt_suggestions.is_some(), "the client offers prompt suggestions");
        assert!(session.commands.and_then(|commands| commands.skill).is_some(), "the client understands skills");
        assert_eq!(config.initialize_response.info.name, "Fake agent");
        assert_eq!(config.session_response.session_id, SessionId::new("new"));
        assert_eq!(config.session_response.config_options[0].config_id, SessionConfigId::new("model"));
        assert_eq!(config.workspace_access, WorkspaceAccess::Local);
        let prompt = config.initialize_response.capabilities.session.and_then(|session| session.prompt);
        assert!(prompt.is_some_and(|prompt| prompt.image.is_some()));
        runtime.shutdown().await;
    });
}

#[test]
fn a_session_config_builders_agent_advertises_the_capabilities_its_config_has() {
    run_local(async {
        for builder in [SessionCoreConfigBuilder::new(), SessionCoreConfigBuilder::new().without_extensions()] {
            let expected = AetherCapabilities::of(&builder.build().initialize_response.capabilities);
            let connection = Connection::connect_to(client_info(), builder.agent().serve()).await.unwrap();
            let (config, mut runtime) = connection.open(None, PathBuf::from(".")).await.unwrap().into_core();

            assert_eq!(AetherCapabilities::of(&config.initialize_response.capabilities), expected);
            runtime.shutdown().await;
        }
    });
}

#[test]
fn runtime_login_and_config_requests_use_v2_payloads() {
    run_local(async {
        let (config, mut runtime, mut peer) = connect(None).await;
        runtime.dispatch(Command::Agent(AgentCommand::Authenticate { method_id: "provider".into() }));
        assert!(matches!(
            next_result(&mut runtime).await,
            CommandResult::Reply(None, Reply::AuthenticationCompleted { method_id, result: Ok(_) }) if method_id == "provider"
        ));
        assert_eq!(peer.login.recv().await.unwrap().method_id, AuthMethodId::new("provider"));

        let session_id = config.session_response.session_id;
        let conversation_id = Conversation::new(session_id.clone()).id();
        for (value, expected) in [
            (SessionConfigOptionValue::from("fast"), serde_json::json!({"type": "id", "value": "fast"})),
            (SessionConfigOptionValue::from(true), serde_json::json!({"type": "boolean", "value": true})),
        ] {
            runtime.dispatch(Command::Agent(AgentCommand::SetConfigOption {
                conversation_id,
                request: SetSessionConfigOptionRequest::new(session_id.clone(), "setting", value),
            }));
            assert!(matches!(next_result(&mut runtime).await, CommandResult::ConfigOptionsUpdated { .. }));
            let request = peer.config.recv().await.unwrap();
            let wire = serde_json::to_value(request).unwrap();
            assert_eq!(wire["configId"], "setting");
            assert_eq!(wire["type"], expected["type"]);
            assert_eq!(wire["value"], expected["value"]);
        }
        runtime.shutdown().await;
    });
}

#[test]
fn a_prompt_result_reports_whether_the_agent_accepted_cancelled_or_failed_it() {
    run_local(async {
        let (_, mut runtime, mut peer) = connect(None).await;
        let request_id = RequestId::next();
        let key = IdempotencyKey::generate();
        runtime.dispatch(prompt(request_id, "hello", key.clone()));
        let (request, responder) = peer.held::<PromptRequest>().recv().await.unwrap();
        assert_eq!(request.prompt, vec![ContentBlock::Text(TextContent::new("hello"))]);
        assert_eq!(request.idempotency_key, Some(key), "the agent can tell a retry of this submission from a new one");
        responder.respond(PromptResponse::new("user-message")).unwrap();
        assert!(matches!(
            next_result(&mut runtime).await,
            CommandResult::Prompt { request_id: id, result: Ok(()) } if id == request_id
        ));
        for (error, rejection) in [
            (Error::request_cancelled(), PromptRejection::Cancelled),
            (
                Error::internal_error(),
                PromptRejection::Failed(AcpClientError::Protocol(Error::internal_error()).to_string()),
            ),
        ] {
            let request_id = RequestId::next();
            runtime.dispatch(prompt(request_id, "queued", IdempotencyKey::generate()));
            let (_, responder) = peer.held::<PromptRequest>().recv().await.unwrap();
            responder.respond_with_error(error).unwrap();
            assert!(matches!(
                next_result(&mut runtime).await,
                CommandResult::Prompt { request_id: id, result: Err(actual) } if id == request_id && actual == rejection
            ));
        }
        runtime.shutdown().await;
    });
}

#[test]
fn remote_startup_rejects_missing_contract_without_creating_a_session() {
    run_local(async {
        let (agent, mut requests) =
            FakeAgent::default().new_session_response(NewSessionResponse::new("must-not-create")).capture();
        let connection = Connection::connect_to(client_info(), agent.serve()).await.unwrap();
        assert!(matches!(connection.open_remote(None).await, Err(ConnectionError::MissingRemoteContract)));
        assert!(requests.new_session.try_recv().is_err());
        assert!(requests.resume.try_recv().is_err());
    });
}

#[test]
fn remote_startup_unknown_explicit_session_does_not_fall_back_to_live() {
    run_local(async {
        let (agent, mut requests) = FakeAgent::default()
            .remote_server(&RemoteServerInfo { cwd: "/remote/live".into(), session_id: Some("live".into()) })
            .capture();
        let connection = Connection::connect_to(client_info(), agent.serve()).await.unwrap();
        assert!(matches!(connection.open_remote(Some("missing".into())).await, Err(ConnectionError::Acp(_))));
        assert!(requests.new_session.try_recv().is_err());
        assert!(requests.resume.try_recv().is_err());
    });
}

#[test]
fn a_remote_server_without_a_live_session_creates_one_in_its_workspace() {
    run_local(async {
        let cwd = PathBuf::from("/remote-only/workspace");
        let (agent, mut requests) = FakeAgent::default()
            .remote_server(&RemoteServerInfo { cwd: cwd.clone(), session_id: None })
            .new_session_response(NewSessionResponse::new("created"))
            .capture();
        let connection = Connection::connect_to(client_info(), agent.serve()).await.unwrap();

        let (config, mut runtime) = connection.open_remote(None).await.unwrap().into_core();

        assert_eq!(requests.new_session.recv().await.unwrap().cwd.0, cwd);
        assert!(requests.resume.try_recv().is_err());
        assert_eq!(config.working_dir, cwd);
        assert_eq!(config.session_response.session_id, SessionId::new("created"));
        assert_eq!(config.workspace_access, WorkspaceAccess::Remote);
        runtime.shutdown().await;
    });
}

#[test]
fn a_remote_server_resumes_the_selected_session_with_its_replay_queued_for_the_core() {
    run_local(async {
        for (advertised, requested, running) in [
            (Some("live"), None, true),
            (Some("live"), Some("live"), false),
            (Some("live"), Some("saved"), true),
            (None, Some("saved"), false),
        ] {
            let selected = requested.unwrap_or("live");
            let cwd = if selected == "live" { "/remote/live" } else { "/remote/saved" };
            let (agent, mut requests) = FakeAgent::default()
                .remote_server(&RemoteServerInfo {
                    cwd: "/remote/live".into(),
                    session_id: advertised.map(SessionId::new),
                })
                .session_preview(session_preview("saved", "/remote/saved"))
                .hold::<ResumeSessionRequest>()
                .capture();
            let connection = Connection::connect_to(client_info(), agent.serve()).await.unwrap();
            let startup = tokio::task::spawn_local(connection.open_remote(requested.map(SessionId::new)));

            let (request, responder) = requests.held::<ResumeSessionRequest>().recv().await.unwrap();
            assert_eq!(request.session_id, SessionId::new(selected));
            assert_eq!(request.cwd.0, PathBuf::from(cwd));
            assert!(matches!(request.replay_from, Some(ReplayFrom::Start(_))));
            let agent = requests.connection().await.unwrap();
            let history = SessionUpdate::AgentMessageChunk(ContentChunk::new("history".into(), "reply"));
            agent.send_notification(UpdateSessionNotification::new(selected, history)).unwrap();
            let state = if running { running_notification(selected) } else { idle_notification(selected, None) };
            agent.send_notification(state).unwrap();
            responder.respond(ResumeSessionResponse::new().config_options(model_options())).unwrap();

            let mut live = LiveSession::start(startup.await.unwrap().unwrap());
            assert!(requests.new_session.try_recv().is_err());
            assert_eq!(live.core.session_id(), &SessionId::new(selected));
            assert_eq!(live.core.session().working_dir(), Path::new(cwd));
            live.run_until(|core| !core.conversation().items().is_empty()).await;
            live.run_until(|core| core.waiting_for_response() == running).await;
            assert_eq!(texts(live.core.conversation()), ["history"]);

            agent.send_notification(idle_notification(selected, Some(StopReason::EndTurn))).unwrap();
            live.run_until(|core| !core.waiting_for_response()).await;
            live.shutdown().await;
        }
    });
}

#[test]
fn a_prompt_the_agent_accepted_runs_until_its_turn_goes_idle() {
    run_local(async {
        for (stop_reason, cancel) in [(StopReason::EndTurn, false), (StopReason::Cancelled, true)] {
            let (agent, mut requests) = FakeAgent::new("new").capture();
            let mut live = LiveSession::connect(agent, "/workspace", None).await.unwrap();

            live.core.submit(None, Submission::from("hello"));
            live.run_until(|core| core.queued_prompts().is_empty() && !core.conversation().turn().is_idle()).await;
            assert!(live.core.waiting_for_response(), "acceptance is not completion");

            if cancel {
                live.core.cancel(CancelSessionNotification::new(live.core.session_id().clone()));
                live.run_until(|_| true).await;
                assert_eq!(requests.cancel.recv().await.unwrap().session_id, SessionId::new("new"));
                assert!(live.core.waiting_for_response(), "cancel is not completion");
            }
            requests.turns.reply("response");
            live.run_until(|core| texts(core.conversation()).len() == 2).await;
            assert!(live.core.waiting_for_response());

            requests.turns.end(stop_reason);
            live.run_until(|core| !core.waiting_for_response()).await;
            assert_eq!(texts(live.core.conversation()), ["hello", "response"]);
            live.shutdown().await;
        }
    });
}

#[test]
fn a_prompt_the_agent_hangs_up_on_is_interrupted_rather_than_failed() {
    run_local(async {
        let (_, mut runtime, mut peer) = connect(None).await;
        let request_id = RequestId::next();
        runtime.dispatch(prompt(request_id, "hello", IdempotencyKey::generate()));
        let _unanswered = peer.held::<PromptRequest>().recv().await.unwrap();

        peer.hang_up();

        assert!(matches!(
            next_result(&mut runtime).await,
            CommandResult::Prompt { request_id: id, result: Err(PromptRejection::Interrupted) } if id == request_id
        ));
        runtime.shutdown().await;
    });
}

#[test]
fn shutting_down_ends_the_connection_without_cancelling_or_closing_the_session() {
    run_local(async {
        let (agent, mut requests) = FakeAgent::default()
            .remote_server(&RemoteServerInfo { cwd: "/remote/workspace".into(), session_id: None })
            .new_session_response(NewSessionResponse::new("new"))
            .capture();
        let mut live = LiveSession::connect(agent, "/", None).await.unwrap();
        live.core.submit(None, Submission::from("keep running"));
        live.run_until(|core| !core.queued_prompts().is_empty()).await;
        requests.prompt.recv().await.unwrap();

        live.runtime.shutdown().await;

        assert!(
            std::iter::from_fn(|| live.runtime.try_next_event())
                .any(|event| matches!(event, AcpEvent::ConnectionClosed)),
            "shutting down joins the agent connection"
        );
        assert!(requests.cancel.try_recv().is_err(), "shutting down is not cancelling");
        assert!(requests.close_session.try_recv().is_err(), "shutting down is not closing the session");
    });
}

#[test]
fn an_agent_that_needs_signing_in_refuses_a_session_and_says_how_to_sign_in() -> Result<(), ConnectionError> {
    run_local(async {
        for resume in [None, Some(SessionId::new("saved"))] {
            let agent = FakeAgent::new("new").signed_out("google", "Log in with Google");
            let connection = Connection::connect_to(client_info(), agent.serve()).await?;

            let Err(ConnectionError::SignInRequired(methods)) = connection.open(resume, PathBuf::from(".")).await
            else {
                panic!("the agent let a session open without signing in");
            };
            assert_eq!(methods, [AuthMethod::Agent(AuthMethodAgent::new("google", "Log in with Google"))]);
        }
        Ok(())
    })
}

#[test]
fn signing_in_before_opening_starts_a_session() -> Result<(), ConnectionError> {
    run_local(async {
        let (agent, mut requests) = FakeAgent::new("new").signed_out("google", "Log in with Google").capture();
        let connection = Connection::connect_to(client_info(), agent.serve()).await?;

        let session = connection.sign_in(AuthMethodId::new("google")).await?.open(None, PathBuf::from(".")).await?;

        assert_eq!(session.session_id(), &SessionId::new("new"));
        assert_eq!(requests.login.recv().await.map(|login| login.method_id), Some(AuthMethodId::new("google")));
        Ok(())
    })
}

#[test]
fn a_connection_to_an_agent_that_speaks_only_v1_opens_a_v2_session() -> Result<(), ConnectionError> {
    run_local(async {
        let connection = Connection::connect_to(client_info(), v1_agent("v1-session")).await?;

        let (config, mut runtime) = connection.open(None, PathBuf::from("/workspace")).await?.into_core();

        assert_eq!(config.initialize_response.protocol_version, ProtocolVersion::V2);
        assert_eq!(config.session_response.session_id, SessionId::new("v1-session"));
        assert_eq!(config.session_response.config_options[0].config_id, SessionConfigId::new("mode"));
        runtime.shutdown().await;
        Ok(())
    })
}

fn prompt(request_id: RequestId, text: &str, idempotency_key: IdempotencyKey) -> Command {
    Command::Agent(AgentCommand::Prompt {
        request_id,
        request: PromptRequest::new("new", vec![ContentBlock::from(text)]).idempotency_key(idempotency_key),
    })
}

async fn connect(capabilities: Option<SessionCapabilities>) -> (SessionCoreConfig, SessionRuntime, FakeAgentRequests) {
    let (agent, mut requests) = FakeAgent::default()
        .agent_info(Implementation::new("Fake agent", "1"))
        .capabilities(AgentCapabilities::new().session(capabilities))
        .new_session_response(NewSessionResponse::new("new").config_options(model_options()))
        .login_method("provider")
        .hold::<PromptRequest>()
        .capture();
    let connection = Connection::connect_to(client_info(), agent.serve()).await.unwrap();
    let (config, runtime) = connection.open(None, PathBuf::from("/workspace")).await.unwrap().into_core();
    let created = requests.new_session.recv().await.unwrap();
    assert_eq!(created.cwd.0, PathBuf::from("/workspace"));
    assert_eq!(created.mcp_servers.len(), 0);
    (config, runtime, requests)
}

fn model_options() -> Vec<SessionConfigOption> {
    vec![model_select("fast", &[("fast", "Fast")])]
}
