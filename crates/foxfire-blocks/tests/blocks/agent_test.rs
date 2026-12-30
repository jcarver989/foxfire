use super::{AttachedSession, TestError, TestResult};
use agent_client_protocol::v2::schema::{
    AgentCapabilities, CancelSessionNotification, ContentBlock, EmbeddedResourceResource, IdempotencyKey,
    Implementation, NewSessionResponse, PermissionOption, PermissionOptionKind, PromptCapabilities,
    PromptImageCapabilities, PromptRequest, ReplayFrom, RequestPermissionOutcome, RequestPermissionRequest,
    ResumeSessionRequest, SessionCapabilities, SessionInfo, SetSessionConfigOptionRequest, StopReason,
};
use foxfire_acp::conversation::ConversationContent;
use foxfire_acp::testing::{FakeAgent, FakeAgentRequests, model_select};
use foxfire_artifacts::{ArtifactHost, store::InMemory};
use foxfire_blocks::agent::Attachment;
use foxfire_blocks::agent::{
    Activity, Agent, AgentError, AgentExt, AgentHost, AgentState, Answer, SettingValue, TranscriptSync,
};
use foxfire_blocks::artifact::{Artifact, ArtifactConfig, ArtifactError, ArtifactExt};
use foxfire_blocks::files::RepoPath;
use foxfire_core::{connection::Connection, session_model::WorkspaceAccess, testing::TestWorkspace};
use foxfire_runtime::{BlockHandle, CallError, Client, Runtime, RuntimeError, Watch};
use serde_json::json;
use std::os::unix::fs::symlink;
use tokio::sync::mpsc;

#[tokio::test]
async fn reattachment_keeps_independent_subagent_requests_and_accepts_one_answer() -> TestResult {
    let mut fixture = AgentFixture::open().await?;
    let first = fixture.start("work").await?;
    let child = fixture.requests.turns.ask(permission("child"));
    let _root = fixture.requests.turns.ask(permission("root"));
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
    let _withdrawn = fixture.requests.turns.ask(permission("other"));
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
    let cancel = fixture.requests.received::<CancelSessionNotification>().recv().await.ok_or(TestError::Ended)?;
    assert_eq!(cancel.session_id.to_string(), "root");
    fixture.shutdown().await
}

#[tokio::test]
async fn live_history_queue_and_workspace_scoped_resume() -> TestResult {
    let mut fixture = AgentFixture::open().await?;
    let agent = fixture.attach().await?;
    let mut state = agent.watch().await?;
    agent.configure("model".into(), SettingValue::Selection("fast".into())).await?;
    fixture.requests.received::<SetSessionConfigOptionRequest>().recv().await.ok_or(TestError::Ended)?;
    let mut view = TranscriptSync::attach(&agent).await?;
    agent.prompt("first".into()).await?;
    view.changed().await?;
    fixture.requests.turns.reply("answer");
    wait_for_items(&mut view, 2).await?;
    let page = agent.history(None, Some(1)).await?;
    assert!(page.next.is_some());
    assert!(matches!(agent.prompt("busy".into()).await, Err(CallError::Domain(AgentError::Busy))));
    agent.submit("second".into(), Vec::new(), None, None).await?;
    for _ in 0..2 {
        fixture.prompt().await?;
    }
    fixture.requests.turns.end(StopReason::EndTurn);
    wait_for_items(&mut view, 3).await?;
    let rest = agent.history(page.next.clone(), None).await?;
    assert_eq!(rest.patch.revision(), page.patch.revision());
    assert_eq!(rest.patch.items.len(), 1);
    fixture.requests.turns.end(StopReason::EndTurn);
    agent.list_sessions().await?;
    wait(&mut state, |s| s.activity == Activity::Idle && s.queued == 0 && !s.sessions.is_empty()).await?;
    assert_eq!(state.current().state.sessions.len(), 1);
    assert!(agent.resume_session("outside".into()).await.is_err());
    assert!(fixture.requests.received::<ResumeSessionRequest>().try_recv().is_err());
    agent.resume_session("saved".into()).await?;
    let resume = fixture.requests.received::<ResumeSessionRequest>().recv().await.ok_or(TestError::Ended)?;
    assert_eq!(resume.session_id.to_string(), "saved");
    assert_eq!(resume.cwd.0, fixture.repo.root());
    assert!(matches!(resume.replay_from, Some(ReplayFrom::Start(_))));
    wait(&mut state, |s| s.session_id == "saved" && s.activity == Activity::Idle).await?;
    while view.conversation().id() == page.patch.id() || view.conversation().items().is_empty() {
        view.changed().await?;
    }
    assert_eq!(view.conversation().items()[0].text().as_deref(), Some("restored"));
    assert!(matches!(agent.history(page.next, None).await, Err(CallError::Domain(AgentError::StaleCursor))));
    assert_eq!(state.current().state.sessions, []);
    assert_eq!(state.current().state.settings, []);
    assert!(fixture.requests.received::<PromptRequest>().try_recv().is_err());
    agent
        .submit(
            String::new(),
            vec![Attachment::Text { name: RepoPath::parse("note.txt")?, text: "next".into() }],
            None,
            None,
        )
        .await?;
    let next = fixture.prompt().await?;
    assert_eq!(next.session_id.to_string(), "saved");
    assert!(matches!(next.prompt.as_slice(), [ContentBlock::Resource(_)]));
    wait(&mut state, |s| s.activity != Activity::Idle && s.queued == 0).await?;
    fixture.requests.turns.end(StopReason::EndTurn);
    wait(&mut state, |s| s.activity == Activity::Idle && s.queued == 0).await?;
    agent.new_session().await?;
    wait(&mut state, |s| s.session_id == "root" && s.activity == Activity::Idle).await?;
    assert_eq!(agent.history(None, None).await?.patch.items, []);
    fixture.shutdown().await
}

#[tokio::test]
async fn submissions_preserve_attachment_order_and_queue_behind_a_live_turn() -> TestResult {
    let mut fixture = AgentFixture::open().await?;
    fixture.repo.write("src/read me.txt", "workspace text");
    let agent = fixture.start("first").await?;
    let mut state = agent.watch().await?;
    wait(&mut state, |s| s.activity != Activity::Idle && s.queued == 0).await?;
    let data = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=";
    agent
        .submit(
            "inspect".into(),
            vec![
                Attachment::File { path: RepoPath::parse("src/read me.txt")? },
                Attachment::Image { mime_type: "image/png".into(), data: data.into() },
                Attachment::Text { name: RepoPath::parse("note.txt")?, text: "inline".into() },
            ],
            None,
            None,
        )
        .await?;
    let request = fixture.prompt().await?;
    let [
        ContentBlock::Text(prompt),
        ContentBlock::Resource(file),
        ContentBlock::Image(image),
        ContentBlock::Resource(note),
    ] = request.prompt.as_slice()
    else {
        panic!("unexpected prompt: {:?}", request.prompt);
    };
    assert_eq!(prompt.text, "inspect");
    assert!(
        matches!(&file.resource, EmbeddedResourceResource::TextResourceContents(t) if t.text == "workspace text" && t.uri == "attachment:///src/read%20me.txt")
    );
    assert_eq!(image.mime_type.as_ref(), "image/png");
    assert_eq!(image.data, data);
    assert!(image.uri.is_none());
    assert!(
        matches!(&note.resource, EmbeddedResourceResource::TextResourceContents(t) if t.text == "inline" && t.uri == "attachment:///note.txt")
    );
    assert_eq!(agent.state().await?.state.queued, 1);
    fixture.requests.turns.end(StopReason::EndTurn);
    fixture.requests.turns.end(StopReason::EndTurn);
    fixture.shutdown().await
}

#[tokio::test]
async fn a_submission_carries_its_metadata_and_the_key_a_retry_repeats() -> TestResult {
    let mut fixture = AgentFixture::open().await?;
    let agent = fixture.attach().await?;
    let meta = json!({ "example/prompt": { "authorId": "ada" } }).as_object().cloned();
    let note = || -> Result<_, TestError> {
        Ok(vec![Attachment::Text { name: RepoPath::parse("note.txt")?, text: "note".into() }])
    };

    for attachments in [Vec::new(), note()?] {
        agent.submit("hello".into(), attachments, meta.clone(), Some("key".into())).await?;
        let request = fixture.prompt().await?;
        assert_eq!(request.idempotency_key, IdempotencyKey::new("key").ok());
        let [ContentBlock::Text(text), ..] = request.prompt.as_slice() else {
            panic!("unexpected prompt: {:?}", request.prompt);
        };
        assert_eq!(text.meta, meta);
        fixture.requests.turns.end(StopReason::EndTurn);
    }

    agent.submit(String::new(), note()?, meta.clone(), None).await?;
    let request = fixture.prompt().await?;
    assert!(request.idempotency_key.is_some(), "a submission without a key is given one");
    assert!(matches!(&request.prompt[..], [ContentBlock::Resource(note)] if note.meta == meta));
    fixture.requests.turns.end(StopReason::EndTurn);

    for key in [String::new(), "x".repeat(256)] {
        let refused = agent.submit("hello".into(), Vec::new(), None, Some(key)).await;
        assert!(matches!(refused, Err(CallError::Domain(AgentError::InvalidInput))));
    }
    fixture.shutdown().await
}

#[tokio::test]
async fn invalid_attachments_reject_the_entire_submission() -> TestResult {
    let mut fixture = AgentFixture::open().await?;
    let agent = fixture.attach().await?;
    fixture.repo.write("binary", [0xff]);
    fixture.repo.write("nul", b"a\0b");
    fixture.repo.write("large", vec![b'x'; 1024 * 1024 + 1]);
    #[cfg(unix)]
    let outside = TestWorkspace::new().file("private", "secret");
    #[cfg(unix)]
    symlink(outside.root(), fixture.repo.path("escape"))?;
    for path in ["missing", "binary", "nul", "large", "escape/private"] {
        let attachments = vec![
            Attachment::Text { name: RepoPath::parse("first.txt")?, text: "valid".into() },
            Attachment::File { path: RepoPath::parse(path)? },
        ];
        let result = agent.submit("do not send".into(), attachments, None, None).await;
        assert!(matches!(result, Err(CallError::Domain(AgentError::InvalidInput))));
    }
    for path in ["../private", "/private", "C:\\private", "a/../private"] {
        assert!(serde_json::from_value::<Attachment>(json!({"kind":"file", "path":path})).is_err());
    }
    assert!(matches!(
        agent.submit(" ".into(), vec![], None, None).await,
        Err(CallError::Domain(AgentError::InvalidInput))
    ));
    for text in ["a\0b".to_owned(), "x".repeat(1024 * 1024 + 1)] {
        let note = Attachment::Text { name: RepoPath::parse("note.txt")?, text };
        let result = agent.submit("text".into(), vec![note], None, None).await;
        assert!(matches!(result, Err(CallError::Domain(AgentError::InvalidInput))));
    }
    let image = Attachment::Image { mime_type: "image/png".into(), data: "not base64".into() };
    assert!(matches!(
        agent.submit("text".into(), vec![image], None, None).await,
        Err(CallError::Domain(AgentError::InvalidInput))
    ));
    assert_eq!(agent.state().await?.state.queued, 0);
    assert!(fixture.requests.received::<PromptRequest>().try_recv().is_err());
    fixture.shutdown().await
}

#[tokio::test]
async fn remote_workspace_paths_never_resolve_against_the_hosts_disk() -> TestResult {
    let mut fixture = AgentFixture::open_with_access(WorkspaceAccess::Remote).await?;
    let agent = fixture.attach().await?;
    fixture.repo.write("note.txt", "local secret");
    let name = RepoPath::parse("note.txt")?;
    let result = agent.submit(String::new(), vec![Attachment::File { path: name.clone() }], None, None).await;
    assert!(matches!(result, Err(CallError::Domain(AgentError::InvalidInput))));
    agent.submit(String::new(), vec![Attachment::Text { name, text: "supplied".into() }], None, None).await?;
    let request = fixture.prompt().await?;
    let [ContentBlock::Resource(note)] = request.prompt.as_slice() else { panic!("expected inline resource") };
    assert!(matches!(&note.resource, EmbeddedResourceResource::TextResourceContents(t) if t.text == "supplied"));
    fixture.requests.turns.end(StopReason::EndTurn);
    fixture.shutdown().await
}

#[tokio::test]
async fn artifact_bytes_are_loaded_separately_and_paged_by_digest() -> TestResult {
    let mut fixture = AgentFixture::open().await?;
    let agent = fixture.attach().await?;

    let tools = fixture.requests.opened_tools().await.ok_or(TestError::Ended)?;
    let page = "<p>body</p>".repeat(7000);
    let path = fixture.repo.write("page.html", &page);
    let mut view = TranscriptSync::attach(&agent).await?;
    let client = &fixture.client;
    let config = |view: &TranscriptSync| {
        let ConversationContent::Artifact(items) = view.conversation().items()[0].content() else {
            panic!("missing artifact")
        };
        ArtifactConfig { transcript: view.conversation().id(), id: items.first.id.to_string() }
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
    let ConversationContent::Artifact(items) = view.conversation().items()[0].content() else {
        panic!("missing revision")
    };
    assert_eq!(
        items.first.versions.iter().map(ToString::to_string).collect::<Vec<_>>(),
        [original.id.clone(), revised.id.clone()]
    );

    let session = fixture.view().await?;
    let projected = session.core.conversation().artifacts().next().ok_or(TestError::Ended)?;
    assert_eq!(projected.id.to_string(), revised.id);
    assert_eq!(projected.versions.len(), 2);
    session.session.shutdown().await;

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
    while view.conversation().id() == original.transcript {
        view.changed().await?;
    }
    assert!(old.read(0).await.is_err());
    assert!(new.read(0).await.is_err());
    assert!(client.create::<Artifact>(original.clone()).await.is_err());
    assert!(
        client.create::<Artifact>(ArtifactConfig { transcript: view.conversation().id(), ..original }).await.is_err()
    );
    fixture.shutdown().await
}

pub(super) struct AgentFixture {
    pub(super) host: Runtime,
    pub(super) client: Client,
    repo: TestWorkspace,
    pub(super) requests: FakeAgentRequests,
}
impl AgentFixture {
    pub(super) async fn open() -> TestResult<Self> {
        Self::open_with_access(WorkspaceAccess::Local).await
    }

    async fn open_with_access(access: WorkspaceAccess) -> TestResult<Self> {
        let repo = TestWorkspace::new();
        let root = repo.root().to_owned();
        let (send, mut receive) = mpsc::channel(1);
        let factory = move || {
            let send = send.clone();
            let root = root.clone();
            async move {
                let model = model_select("base", &[("base", "Base"), ("fast", "Fast")]);
                let prompt = PromptCapabilities::new().image(PromptImageCapabilities::new());
                let capabilities = AgentCapabilities::new().session(SessionCapabilities::new().prompt(prompt));
                let (agent, requests) = FakeAgent::default()
                    .capabilities(capabilities)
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
                let session = connection
                    .open_with_access(None, root, access)
                    .await
                    .map_err(|e| RuntimeError::Factory(e.to_string()))?;
                send.send(requests).await.map_err(|_| RuntimeError::Closed)?;
                Ok(session)
            }
        };
        let host = AgentHost::register_with(foxfire_blocks::workspace::builder(repo.root()).await?, factory).build()?;
        AgentHost::ensure(&host).await?;
        let requests = receive.recv().await.ok_or(TestError::Ended)?;
        let client = crate::client(&host).await?;
        Ok(Self { host, client, repo, requests })
    }

    pub(super) async fn session() -> TestResult<(Self, AttachedSession)> {
        let fixture = Self::open().await?;
        let view = fixture.view().await?;
        Ok((fixture, view))
    }

    pub(super) async fn view(&self) -> TestResult<AttachedSession> {
        AttachedSession::open(&self.client, None).await
    }

    pub(super) async fn shutdown_view(self, view: AttachedSession) -> TestResult {
        view.session.shutdown().await;
        self.shutdown().await
    }

    pub(super) async fn shutdown(self) -> TestResult {
        Ok(self.host.shutdown().await?)
    }

    pub(super) async fn prompt(&mut self) -> TestResult<PromptRequest> {
        self.requests.received::<PromptRequest>().recv().await.ok_or(TestError::Ended)
    }

    pub(super) async fn start(&mut self, text: &str) -> TestResult<BlockHandle<Agent>> {
        let agent = self.attach().await?;
        agent.prompt(text.into()).await?;
        self.prompt().await?;
        Ok(agent)
    }

    pub(super) async fn attach(&self) -> TestResult<BlockHandle<Agent>> {
        let id = *AgentHost::ensure(&self.host).await?.id();
        Ok(self.client.attach(id).await?)
    }
}
pub(super) fn permission(session: &'static str) -> RequestPermissionRequest {
    RequestPermissionRequest::new(
        session,
        "Continue?",
        vec![PermissionOption::new("allow", "Allow once", PermissionOptionKind::AllowOnce)],
    )
}

pub(super) async fn wait(state: &mut Watch<AgentState>, ready: impl Fn(&AgentState) -> bool) -> TestResult {
    while !ready(&state.current().state) {
        state.changed().await?;
    }
    Ok(())
}

pub(super) async fn wait_for_items(view: &mut TranscriptSync, count: usize) -> TestResult {
    while view.conversation().items().len() < count {
        view.changed().await?;
    }
    Ok(())
}
