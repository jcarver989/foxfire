use agent_client_protocol::Error;
use agent_client_protocol::v2::schema::{
    ContentBlock, NewSessionRequest, PromptRequest, ReplayFrom, ReplayFromStart, ResumeSessionRequest, SessionId,
    StopReason,
};
use foxfire_acp::artifact::comment::{ArtifactComment, Author, CommentStatus, CommentThread, ResolveCommentParams};
use foxfire_acp::artifact::{
    Artifact, ArtifactContent, ArtifactId, ArtifactKind, ArtifactPayload, ArtifactSet, ArtifactSlot, ImageFormat,
};
use foxfire_acp::client::{AcpClient, AcpClientError, AcpEvent, LoadError, connect_acp_client};
use foxfire_acp::testing::{
    FakeAgent, FakeAgentRequests, SessionTools, initialize_request, pricing_comment, run_local, v1_agent,
};
use foxfire_artifacts::ArtifactHost;
use foxfire_artifacts::store::StoreError;
use serde_json::{Value, json};
use std::fs;
use std::io;
use std::iter::once;
use tempfile::TempDir;
use thiserror::Error as ThisError;

#[test]
fn a_v1_agent_opens_its_session_through_the_artifact_proxy() -> Result<(), TestError> {
    run_local(async {
        let host = ArtifactHost::temporary(v1_agent(SESSION))?;
        let client = connect_acp_client(host, initialize_request()).await?;
        let session = client.handle.request(NewSessionRequest::new(TempDir::new()?.path())).await?;
        assert_eq!(session.session_id, SessionId::new(SESSION));
        Ok(())
    })
}

#[test]
fn variations_keep_their_order_versions_and_threads_through_replay() -> Result<(), TestError> {
    run_local(async {
        let mut hosted = Hosted::open(FakeAgent::new(SESSION).mcp_acp()).await?;
        let a = hosted.write("a.html", "same")?;
        let b = hosted.write("b.html", "same")?;
        let c = hosted.write("c.html", "third")?;
        let files = json!({"artifacts": [{"url": a}, {"url": b, "title": "Compact"}, {"url": c}]});
        assert_eq!(
            hosted.tools.call("submit_artifact", files).await?,
            json!({ "versions": [1, 1, 1], "unanswered": [] })
        );
        let (_, first) = hosted.announced_set().await?;
        let second = &first.related[0];
        assert_ne!(first.first.slot, second.slot);
        assert_eq!(first.first.id, second.id);
        hosted.prompt(&[&comment(second, 1, "Change this variant")]).await?;
        let (_, commented) = hosted.announced_set().await?;
        assert_eq!(commented.related[0].comments.len(), 1, "the thread is on the variant it is about");
        hosted.write("b.html", "revised")?;
        hosted.reply(&b, json!([{"comment": 1, "status": "addressed"}])).await?;
        let (_, revised) = hosted.announced_set().await?;
        assert_eq!(revised.first, first.first);
        assert_eq!(revised.related[1], first.related[1]);
        assert_eq!(revised.related[0].title, "Compact");
        assert_eq!((&revised.related[0].slot, revised.related[0].version), (&second.slot, 2));
        let reply = revised.related[0].comments[0].entries.last();
        assert_eq!(reply.map(|e| (e.author, e.version)), Some((Author::Agent, 2)));
        hosted.replay(SESSION).await?;
        assert_eq!(hosted.announced_set().await?.1, revised);
        Ok(())
    })
}

#[test]
fn a_set_can_grow_but_an_invalid_submission_never_changes_it() -> Result<(), TestError> {
    run_local(async {
        let mut hosted = Hosted::open(FakeAgent::new(SESSION).mcp_acp()).await?;
        let a = hosted.write("a.html", "first")?;
        let b = hosted.write("b.html", "independent")?;
        let c = hosted.write("c.html", "new")?;
        hosted.submit(&a, None).await?;
        let first = hosted.announced().await?.1;
        hosted.submit(&b, None).await?;
        hosted.announced().await?;
        hosted.write("a.html", "changed")?;
        for files in [
            json!([]),
            json!([{"url": a},{"url": format!("file://{a}")}]),
            json!([{"url": a},{"url": c},{"url": b}]),
            json!([{"url": a},{"url": c},{"url": "/missing"}]),
        ] {
            assert!(hosted.tools.call("submit_artifact", json!({"artifacts": files})).await.is_err());
        }
        assert!(hosted.fetch(SESSION, html("changed").id()).await.is_err());
        assert!(hosted.fetch(SESSION, html("new").id()).await.is_err());
        hosted.tools.call("submit_artifact", json!({"artifacts": [{"url": c},{"url": a}]})).await?;
        let (_, grown) = hosted.announced_set().await?;
        assert_eq!((grown.first.slot, grown.first.version), (first.slot, 2));
        assert_eq!(grown.related[0].name, "c.html");
        Ok(())
    })
}

#[test]
fn a_changed_file_is_announced_as_the_next_version_of_its_artifact() -> Result<(), TestError> {
    run_local(async {
        let mut hosted = Hosted::open(FakeAgent::new(SESSION).mcp_acp()).await?;
        let page = hosted.write("pricing.html", "<h1>v1</h1>")?;
        let first = hosted.submit(&page, Some("Pricing")).await?;
        let (_, one) = hosted.announced().await?;
        assert_eq!(
            (one.title.as_str(), one.name.as_str(), one.kind, hosted.fetch(SESSION, one.id).await?),
            ("Pricing", "pricing.html", ArtifactKind::Html, html("<h1>v1</h1>"))
        );

        let same = hosted.submit(&page, None).await?;
        assert_eq!(hosted.fetch(SESSION, one.id).await?, html("<h1>v1</h1>"), "submitting it unchanged keeps it");
        hosted.write("pricing.html", "<h1>v2</h1>")?;
        let second = hosted.submit(&format!("file://{page}"), None).await?;
        assert_eq!((&first["versions"], &same, &second["versions"]), (&json!([1]), &first, &json!([2])));
        let (_, two) = hosted.announced().await?;
        assert_eq!((&two.slot, two.version), (&one.slot, 2));
        assert_eq!(hosted.fetch(SESSION, two.id).await?, html("<h1>v2</h1>"));
        Ok(())
    })
}

#[test]
fn an_image_is_shown_as_an_image() -> Result<(), TestError> {
    run_local(async {
        let mut hosted = Hosted::open(FakeAgent::new(SESSION).mcp_acp()).await?;
        let chart = hosted.write("chart.PNG", [0x89, b'P', b'N', b'G'])?;
        hosted.submit(&chart, None).await?;
        let (_, shown) = hosted.announced().await?;
        let png = ArtifactContent::Image(ImageFormat::Png, vec![0x89, b'P', b'N', b'G'].into());
        assert_eq!((shown.kind, hosted.fetch(SESSION, shown.id).await?), (png.kind(), png));
        Ok(())
    })
}

#[test]
fn clients_identify_an_artifact_without_learning_where_it_is() -> Result<(), TestError> {
    run_local(async {
        let mut hosted = Hosted::open(FakeAgent::new(SESSION).mcp_acp()).await?;
        hosted.submit(&hosted.write("pricing.html", "<h1>v1</h1>")?, None).await?;
        let (_, shown) = hosted.announced().await?;
        let announced = json!(shown).to_string();
        let folder = hosted.workspace.path().to_string_lossy().into_owned();
        assert!(!announced.contains(&folder), "{announced}");
        Ok(())
    })
}

#[test]
fn a_large_artifact_can_be_submitted_and_fetched() -> Result<(), TestError> {
    run_local(async {
        let mut hosted = Hosted::open(FakeAgent::new(SESSION).mcp_acp()).await?;
        let content = format!("<p>{}</p>", "x".repeat(1024 * 1024));
        let page = hosted.write("large.html", &content)?;
        hosted.submit(&page, None).await?;
        let (_, shown) = hosted.announced().await?;
        assert_eq!(hosted.fetch(SESSION, shown.id).await?, html(&content));
        Ok(())
    })
}

#[test]
fn what_cannot_be_shown_is_refused() -> Result<(), TestError> {
    run_local(async {
        let hosted = Hosted::open(FakeAgent::new(SESSION).mcp_acp()).await?;
        let refused = [
            hosted.write("notes.txt", "hi")?,
            hosted.write("binary.html", [0xff, 0xfe])?,
            "relative.html".to_owned(),
            "https://example.com/a.html".to_owned(),
        ];
        for refused in refused {
            assert!(hosted.submit(&refused, None).await.is_err(), "{refused}");
        }
        let page = hosted.write("pricing.html", "<h1>v1</h1>")?;
        assert!(hosted.tools.call("submit_artifact", json!({ "url": page })).await.is_err(), "files go in artifacts");
        Ok(())
    })
}

#[test]
fn a_session_keeps_every_artifact_it_is_given() -> Result<(), TestError> {
    run_local(async {
        let hosted = Hosted::open(FakeAgent::new(SESSION).mcp_acp()).await?;
        for n in 0..32 {
            hosted.submit(&hosted.write(&format!("{n}.html"), format!("{n}").repeat(256 * 1024 / 2))?, None).await?;
        }
        Ok(())
    })
}

#[test]
fn each_session_counts_its_own_versions_and_is_shown_them_again_when_replayed() -> Result<(), TestError> {
    run_local(async {
        let mut hosted = Hosted::open(FakeAgent::new(SESSION).mcp_acp()).await?;
        let page = hosted.write("pricing.html", "<h1>v1</h1>")?;
        hosted.submit(&page, None).await?;
        hosted.write("pricing.html", "<h1>v2</h1>")?;
        hosted.submit(&page, None).await?;
        let (_, _first) = hosted.announced().await?;
        let (session, newest) = hosted.announced().await?;
        assert_eq!((session.as_str(), newest.version), (SESSION, 2));

        hosted.resume("other").await?;
        hosted.submit(&page, None).await?;
        let (session, other) = hosted.announced().await?;
        assert_eq!((session.as_str(), other.version), ("other", 1));

        hosted.replay(SESSION).await?;
        assert_eq!(hosted.announced().await?, (SESSION.to_owned(), newest));
        Ok(())
    })
}

#[test]
fn content_one_session_moved_on_from_can_still_be_fetched_for_another() -> Result<(), TestError> {
    run_local(async {
        let mut hosted = Hosted::open(FakeAgent::new(SESSION).mcp_acp()).await?;
        let page = hosted.write("pricing.html", "<h1>v1</h1>")?;
        hosted.submit(&page, None).await?;
        let (_, shared) = hosted.announced().await?;

        hosted.resume("other").await?;
        hosted.submit(&page, None).await?;
        hosted.write("pricing.html", "<h1>v2</h1>")?;
        hosted.submit(&page, None).await?;
        hosted.announced().await?;
        hosted.announced().await?;

        assert_eq!(hosted.fetch(SESSION, shared.id).await?, html("<h1>v1</h1>"));
        Ok(())
    })
}

#[test]
fn a_session_can_only_fetch_what_it_shows() -> Result<(), TestError> {
    run_local(async {
        let mut hosted = Hosted::open(FakeAgent::new(SESSION).mcp_acp()).await?;
        let page = hosted.write("pricing.html", "<h1>v1</h1>")?;
        hosted.submit(&page, None).await?;
        let (_, first) = hosted.announced().await?;
        hosted.write("pricing.html", "<h1>v2</h1>")?;
        hosted.submit(&page, None).await?;
        let (_, second) = hosted.announced().await?;

        let elsewhere = hosted.fetch("other", second.id).await;
        assert!(matches!(elsewhere, Err(LoadError::Fetch(_))), "another session never showed it");
        assert_eq!(second.versions, vec![first.id, second.id]);
        assert_eq!(hosted.fetch(SESSION, first.id).await?, html("<h1>v1</h1>"), "earlier versions stay");
        Ok(())
    })
}

#[test]
fn comment_threads_track_replies_unanswered_and_resolution() -> Result<(), TestError> {
    run_local(async {
        let mut hosted = Hosted::open(FakeAgent::new(SESSION).mcp_acp()).await?;
        let page = hosted.write("pricing.html", "<h1>v1</h1>")?;
        hosted.submit(&page, None).await?;
        let (_, shown) = hosted.announced().await?;
        hosted.prompt(&[&comment(&shown, 1, "Title"), &comment(&shown, 2, "Footer")]).await?;
        assert_eq!(statuses(&hosted.commented().await?), [(1, CommentStatus::Sent), (2, CommentStatus::Sent)]);

        let refused = hosted
            .reply(&page, json!([{ "comment": 7, "status": "addressed" }]))
            .await
            .err()
            .map_or_default(|e| e.to_string());
        assert!(refused.contains("no comment 7") && refused.contains("1, 2"), "{refused}");
        let receipt = hosted.reply(&page, json!([{ "comment": 2, "status": "question", "note": "Which?" }])).await?;
        assert_eq!(receipt, json!({ "versions": [1], "unanswered": [1] }));
        assert_eq!(statuses(&hosted.commented().await?), [(1, CommentStatus::Sent), (2, CommentStatus::Question)]);

        hosted.write("pricing.html", "<h1>Plans for every crew</h1>")?;
        let receipt =
            hosted.reply(&page, json!([{ "comment": 1, "status": "addressed", "note": "Retitled it." }])).await?;
        assert_eq!(receipt, json!({ "versions": [2], "unanswered": [] }));
        let (_, newer) = hosted.announced().await?;
        let reply = newer.comments[0].entries.last().map(|e| (e.author, e.version, e.note.as_str()));
        assert_eq!(
            (newer.version, statuses(&newer.comments), reply),
            (
                2,
                vec![(1, CommentStatus::Addressed), (2, CommentStatus::Question)],
                Some((Author::Agent, 2, "Retitled it."))
            )
        );

        hosted.resolve(1, true).await?;
        assert_eq!(statuses(&hosted.commented().await?), [(1, CommentStatus::Resolved), (2, CommentStatus::Question)]);
        hosted.resolve(1, false).await?;
        assert_eq!(statuses(&hosted.commented().await?), [(1, CommentStatus::Question), (2, CommentStatus::Question)]);
        assert!(hosted.resolve(9, true).await.is_err());
        Ok(())
    })
}

#[test]
fn follow_ups_reopen_only_the_thread_on_the_same_artifact() -> Result<(), TestError> {
    run_local(async {
        let mut hosted = Hosted::open(FakeAgent::new(SESSION).mcp_acp()).await?;
        let page = hosted.write("pricing.html", "<h1>v1</h1>")?;
        let files = json!([{ "url": page }, { "url": hosted.write("compact.html", "<h1>v1</h1>")? }]);
        hosted.tools.call("submit_artifact", json!({ "artifacts": files })).await?;
        let (_, shown) = hosted.announced_set().await?;
        hosted.prompt(&[&comment(&shown.first, 1, "Original")]).await?;
        hosted.commented().await?;
        hosted.reply(&page, json!([{ "comment": 1, "status": "question", "note": "Which?" }])).await?;
        hosted.commented().await?;

        let follow_up = |artifact| ArtifactComment { follow_up: true, ..comment(artifact, 1, "Again") };
        hosted.prompt(&[&follow_up(&shown.first), &follow_up(&shown.related[0])]).await?;

        let threads = hosted.commented().await?;
        assert_eq!(statuses(&threads), [(1, CommentStatus::Sent), (2, CommentStatus::Sent)]);
        let said: Vec<_> = threads[0].entries.iter().map(|e| (e.author, e.note.as_str())).collect();
        assert_eq!(said, [(Author::User, "Original"), (Author::Agent, "Which?"), (Author::User, "Again")]);
        Ok(())
    })
}

#[test]
fn comment_numbering_skips_taken_numbers_and_ignores_unknown_slots() -> Result<(), TestError> {
    run_local(async {
        let mut hosted = Hosted::open(FakeAgent::new(SESSION).mcp_acp()).await?;
        hosted.submit(&hosted.write("pricing.html", "<h1>v1</h1>")?, None).await?;
        let (_, shown) = hosted.announced().await?;
        hosted.prompt(&[&comment(&shown, 1, "First")]).await?;
        hosted.commented().await?;
        hosted.agent.received::<PromptRequest>().recv().await.ok_or(TestError::Closed)?;

        let mut foreign = shown.clone();
        foreign.slot = ArtifactSlot::new("elsewhere");
        hosted.prompt(&[&comment(&shown, 1, "Second"), &comment(&foreign, 4, "Hm")]).await?;
        assert_eq!(statuses(&hosted.commented().await?), [(1, CommentStatus::Sent), (2, CommentStatus::Sent)]);
        let told = hosted.agent.received::<PromptRequest>().recv().await.ok_or(TestError::Closed)?.prompt;
        let carried: Vec<u32> = told.iter().filter_map(ArtifactComment::from_block).map(|c| c.number).collect();
        assert_eq!((text_of(&told), carried), ("See".to_owned(), vec![2, 4]));
        Ok(())
    })
}

#[test]
fn an_agent_that_cannot_reach_the_tool_is_not_given_it() -> Result<(), TestError> {
    run_local(async {
        let hosted = Hosted::open(FakeAgent::new(SESSION)).await?;
        assert_eq!(hosted.tools.servers(), []);
        Ok(())
    })
}

const SESSION: &str = "session";

#[derive(Debug, ThisError)]
enum TestError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Client(#[from] AcpClientError),
    #[error(transparent)]
    Load(#[from] LoadError),
    #[error("the tool refused: {0}")]
    Tool(#[from] Error),
    #[error("connection closed")]
    Closed,
}

struct Hosted {
    client: AcpClient,
    agent: FakeAgentRequests,
    tools: SessionTools,
    workspace: TempDir,
}

impl Hosted {
    async fn open(agent: FakeAgent) -> Result<Self, TestError> {
        let (agent, mut requests) = agent.capture();
        let host = ArtifactHost::temporary(agent.serve())?;
        let client = connect_acp_client(host, initialize_request()).await?;
        let workspace = TempDir::new()?;
        client.handle.request(NewSessionRequest::new(workspace.path())).await?;
        let tools = requests.opened_tools().await.ok_or(TestError::Closed)?;
        Ok(Self { client, agent: requests, tools, workspace })
    }

    fn write(&self, name: &str, content: impl AsRef<[u8]>) -> Result<String, TestError> {
        let path = self.workspace.path().join(name);
        fs::write(&path, content)?;
        Ok(path.to_string_lossy().into_owned())
    }

    async fn submit(&self, url: &str, title: Option<&str>) -> Result<Value, TestError> {
        Ok(self.tools.call("submit_artifact", json!({ "artifacts": [{ "url": url, "title": title }] })).await?)
    }

    async fn fetch(&self, session: &str, id: ArtifactId) -> Result<ArtifactContent, LoadError> {
        self.client.handle.fetch_artifact(SessionId::new(session), id).await
    }

    async fn resume(&mut self, session: &str) -> Result<(), TestError> {
        self.client.handle.request(ResumeSessionRequest::new(session, self.workspace.path())).await?;
        self.tools = self.agent.resumed_tools().await.ok_or(TestError::Closed)?;
        Ok(())
    }

    async fn replay(&mut self, session: &str) -> Result<(), TestError> {
        let replayed = ResumeSessionRequest::new(session, self.workspace.path())
            .replay_from(ReplayFrom::from(ReplayFromStart::default()));
        self.client.handle.request(replayed).await?;
        self.tools = self.agent.resumed_tools().await.ok_or(TestError::Closed)?;
        Ok(())
    }

    async fn announced(&mut self) -> Result<(String, Artifact), TestError> {
        let (session, set) = self.announced_set().await?;
        assert_eq!(set.members().count(), 1);
        Ok((session, set.first))
    }

    async fn announced_set(&mut self) -> Result<(String, ArtifactSet), TestError> {
        while let Some(event) = self.client.event_rx.recv().await {
            if let AcpEvent::Artifact(ArtifactPayload { session_id, set }) = event {
                return Ok((SessionId::to_string(&session_id), set));
            }
        }
        Err(TestError::Closed)
    }

    /// The threads on the next set announced.
    async fn commented(&mut self) -> Result<Vec<CommentThread>, TestError> {
        let (_, set) = self.announced_set().await?;
        Ok(set.members().flat_map(|artifact| artifact.comments.clone()).collect())
    }

    /// Sends a prompt that carries each comment after its text.
    async fn prompt(&self, comments: &[&ArtifactComment]) -> Result<(), TestError> {
        let blocks = once(ContentBlock::from("See")).chain(comments.iter().map(|c| c.to_block()));
        self.client.handle.request(PromptRequest::new(SESSION, blocks.collect())).await?;
        self.agent.turns.end(StopReason::EndTurn);
        Ok(())
    }

    async fn reply(&self, url: &str, replies: Value) -> Result<Value, TestError> {
        Ok(self.tools.call("submit_artifact", json!({ "artifacts": [{ "url": url }], "replies": replies })).await?)
    }

    async fn resolve(&self, number: u32, resolved: bool) -> Result<(), TestError> {
        self.client
            .handle
            .request(ResolveCommentParams { session_id: SessionId::new(SESSION), number, resolved })
            .await?;
        Ok(())
    }
}

fn comment(artifact: &Artifact, number: u32, note: &str) -> ArtifactComment {
    ArtifactComment {
        slot: artifact.slot.clone(),
        name: artifact.name.clone(),
        version: artifact.version,
        ..pricing_comment(number, note)
    }
}

fn statuses(threads: &[CommentThread]) -> Vec<(u32, CommentStatus)> {
    threads.iter().map(|thread| (thread.number, thread.status)).collect()
}

fn text_of(prompt: &[ContentBlock]) -> String {
    let texts = prompt.iter().filter_map(|block| match block {
        ContentBlock::Text(text) => Some(text.text.as_str()),
        _ => None,
    });
    texts.collect()
}

fn html(page: &str) -> ArtifactContent {
    ArtifactContent::Html(page.to_owned())
}
