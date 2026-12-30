use super::{TestError, TestResult};
use agent_client_protocol::v2::schema::{
    Implementation, NewSessionResponse, PermissionOption, PermissionOptionKind, RequestPermissionOutcome,
    RequestPermissionRequest, SessionInfo, StopReason,
};
use foxfire_acp::testing::{FakeAgent, FakeAgentRequests, model_select};
use foxfire_artifacts::{ArtifactHost, store::InMemory};
use foxfire_blocks::agent::{
    Activity, Agent, AgentError, AgentExt, AgentHost, AgentState, Answer, MessageContent, SettingValue, TranscriptSync,
};
use foxfire_blocks::artifact::{Artifact, ArtifactConfig, ArtifactError, ArtifactExt};
use foxfire_core::{connection::Connection, testing::TestWorkspace};
use foxfire_runtime::{BlockHandle, CallError, Runtime, RuntimeError, Watch};
use serde_json::json;
use tokio::sync::mpsc;

#[tokio::test]
async fn reattachment_keeps_independent_subagent_requests_and_accepts_one_answer() -> TestResult {
    let mut fixture = AgentFixture::open().await?;
    let first = fixture.attach().await?;
    first.prompt("work".into()).await?;
    fixture.requests.prompt.recv().await.ok_or(TestError::Ended)?;
    let ask = |session: &'static str| {
        fixture.requests.turns.ask(RequestPermissionRequest::new(
            session,
            "Continue?",
            vec![PermissionOption::new("allow", "Allow once", PermissionOptionKind::AllowOnce)],
        ))
    };
    let child = ask("child");
    let _root = ask("root");
    let mut state = first.watch().await?;
    wait(&mut state, |s| s.pending.len() == 2).await?;
    let child_id = state
        .current()
        .state
        .pending
        .iter()
        .find(|q| q.session_id.as_deref() == Some("child"))
        .ok_or(TestError::Ended)?
        .id;
    let _withdrawn = ask("other");
    wait(&mut state, |s| s.pending.len() == 3).await?;
    fixture.requests.turns.withdraw();
    wait(&mut state, |s| s.pending.len() == 2).await?;
    assert!(state.current().state.pending.iter().all(|p| p.session_id.is_some()));
    drop(state);
    drop(first);
    let again = fixture.attach().await?;
    let other = fixture.attach().await?;
    let mut state = again.watch().await?;
    assert_eq!(state.current().state.pending.len(), 2);
    assert_eq!(state.current().state.activity, Activity::RequiresAction);
    assert!(matches!(
        again.answer(child_id, Answer::Choose("unknown".into())).await,
        Err(CallError::Domain(AgentError::InvalidInput))
    ));
    let (a, b) = tokio::join!(
        again.answer(child_id, Answer::Choose("allow".into())),
        other.answer(child_id, Answer::Choose("allow".into()))
    );
    assert!(matches!(
        (a, b),
        (Ok(()), Err(CallError::Domain(AgentError::UnknownRequest)))
            | (Err(CallError::Domain(AgentError::UnknownRequest)), Ok(()))
    ));
    assert!(matches!(child.await??.outcome, RequestPermissionOutcome::Selected(_)));
    again.cancel().await?;
    wait(&mut state, |s| s.pending.is_empty()).await?;
    let cancel = fixture.requests.cancel.recv().await.ok_or(TestError::Ended)?;
    assert_eq!(cancel.session_id.to_string(), "root");
    Ok(fixture.host.shutdown().await?)
}

#[tokio::test]
async fn live_history_queue_and_workspace_scoped_resume() -> TestResult {
    let mut fixture = AgentFixture::open().await?;
    let agent = fixture.attach().await?;
    let mut state = agent.watch().await?;
    agent.configure("model".into(), SettingValue::Selection("fast".into())).await?;
    fixture.requests.config.recv().await.ok_or(TestError::Ended)?;
    let mut view = TranscriptSync::attach(&agent).await?;
    agent.prompt("first".into()).await?;
    view.changed().await?;
    fixture.requests.turns.reply("answer");
    while view.messages().len() < 2 {
        view.changed().await?;
    }
    let page = agent.history(None, Some(1)).await?;
    assert!(page.next.is_some());
    assert!(matches!(agent.prompt("busy".into()).await, Err(CallError::Domain(AgentError::Busy))));
    agent.enqueue("second".into()).await?;
    for _ in 0..2 {
        fixture.requests.prompt.recv().await.ok_or(TestError::Ended)?;
    }
    fixture.requests.turns.end(StopReason::EndTurn);
    while view.messages().len() < 3 {
        view.changed().await?;
    }
    let rest = agent.history(page.next.clone(), None).await?;
    assert_eq!(rest.revision, page.revision);
    assert_eq!(rest.messages.len(), 1);
    fixture.requests.turns.end(StopReason::EndTurn);
    agent.list_sessions().await?;
    wait(&mut state, |s| s.activity == Activity::Idle && !s.sessions.is_empty()).await?;
    assert_eq!(state.current().state.sessions.len(), 1);
    assert!(agent.resume_session("outside".into()).await.is_err());
    agent.resume_session("saved".into()).await?;
    wait(&mut state, |s| s.session_id == "saved" && s.activity == Activity::Idle).await?;
    while view.transcript() == &page.transcript || view.messages().is_empty() {
        view.changed().await?;
    }
    assert_eq!(view.messages()[0].content, MessageContent::Assistant { text: "restored".into() });
    assert!(matches!(agent.history(page.next, None).await, Err(CallError::Domain(AgentError::StaleCursor))));
    agent.new_session().await?;
    wait(&mut state, |s| s.session_id == "root" && s.activity == Activity::Idle).await?;
    assert_eq!(agent.history(None, None).await?.messages, []);
    Ok(fixture.host.shutdown().await?)
}

#[tokio::test]
async fn artifact_bytes_are_loaded_separately_and_paged_by_digest() -> TestResult {
    let mut fixture = AgentFixture::open().await?;
    let agent = fixture.attach().await?;

    let tools = fixture.requests.opened_tools().await.ok_or(TestError::Ended)?;
    let page = "<p>body</p>".repeat(7000);
    let path = fixture.repo.write("page.html", &page);
    let mut view = TranscriptSync::attach(&agent).await?;
    let client = crate::client(&fixture.host).await?;
    let config = |view: &TranscriptSync| {
        let MessageContent::Artifacts { items } = &view.messages()[0].content else { panic!("missing artifact") };
        ArtifactConfig { transcript: view.transcript().clone(), id: items[0].id.clone() }
    };
    tools.call("submit_artifact", json!({"artifacts":[{"url":path}]})).await?;
    view.changed().await?;
    let original = config(&view);
    let replacement = "<p>revised</p>";
    fixture.repo.write("page.html", replacement);
    tools.call("submit_artifact", json!({"artifacts":[{"url":path}]})).await?;
    view.changed().await?;
    let revised = config(&view);
    assert_ne!(original.id, revised.id);
    let MessageContent::Artifacts { items } = &view.messages()[0].content else { panic!("missing revision") };
    assert_eq!(items[0].versions, [original.id.clone(), revised.id.clone()]);

    let old = client.create::<Artifact>(original.clone()).await?;
    let new = client.create::<Artifact>(revised).await?;
    assert_eq!(old.state().await?.state.media_type, "text/html");
    assert_eq!(new.state().await?.state.length, replacement.len() as u64);
    let attached = client.attach::<Artifact>(*old.id()).await?;
    assert_eq!(attached.state().await?.state.version, original);
    assert!(matches!(attached.read(0).await, Ok(p) if p.bytes == page.as_bytes()[..65536] && p.next == Some(65536)));
    assert!(matches!(new.read(0).await, Ok(p) if p.bytes == replacement.as_bytes() && p.next.is_none()));
    assert!(matches!(old.read(65536).await, Ok(p) if p.bytes == page.as_bytes()[65536..] && p.next.is_none()));
    assert!(matches!(old.read(u64::MAX).await, Err(CallError::Domain(ArtifactError::InvalidOffset))));

    agent.new_session().await?;
    while view.transcript() == &original.transcript {
        view.changed().await?;
    }
    assert!(old.read(0).await.is_err());
    assert!(new.read(0).await.is_err());
    assert!(client.create::<Artifact>(original.clone()).await.is_err());
    assert!(
        client.create::<Artifact>(ArtifactConfig { transcript: view.transcript().clone(), ..original }).await.is_err()
    );
    Ok(fixture.host.shutdown().await?)
}

pub(super) struct AgentFixture {
    pub(super) host: Runtime,
    repo: TestWorkspace,
    pub(super) requests: FakeAgentRequests,
}
impl AgentFixture {
    pub(super) async fn open() -> TestResult<Self> {
        let repo = TestWorkspace::new();
        let root = repo.root().to_owned();
        let (send, mut receive) = mpsc::channel(1);
        let factory = move || {
            let send = send.clone();
            let root = root.clone();
            async move {
                let model = model_select("base", &[("base", "Base"), ("fast", "Fast")]);
                let (agent, requests) = FakeAgent::default()
                    .new_session_response(NewSessionResponse::new("root").config_options(vec![model]))
                    .mcp_acp()
                    .sessions(vec![
                        SessionInfo::new("saved", root.clone()),
                        SessionInfo::new("outside", root.join("other")),
                    ])
                    .replay_message("saved", "restored")
                    .capture();
                let upstream = ArtifactHost::new(agent.agent(), InMemory::default());
                let connection = Connection::connect_to(Implementation::new("test", "1"), upstream)
                    .await
                    .map_err(|e| RuntimeError::Factory(e.to_string()))?;
                let session = connection.open(None, root).await.map_err(|e| RuntimeError::Factory(e.to_string()))?;
                send.send(requests).await.map_err(|_| RuntimeError::Closed)?;
                Ok(session)
            }
        };
        let host = AgentHost::register_with(Runtime::builder(), factory).build()?;
        AgentHost::ensure(&host).await?;
        let requests = receive.recv().await.ok_or(TestError::Ended)?;
        Ok(Self { host, repo, requests })
    }
    pub(super) async fn attach(&self) -> TestResult<BlockHandle<Agent>> {
        let id = *AgentHost::ensure(&self.host).await?.id();
        Ok(crate::client(&self.host).await?.attach(id).await?)
    }
}
async fn wait(state: &mut Watch<AgentState>, ready: impl Fn(&AgentState) -> bool) -> TestResult {
    while !ready(&state.current().state) {
        state.changed().await?;
    }
    Ok(())
}
