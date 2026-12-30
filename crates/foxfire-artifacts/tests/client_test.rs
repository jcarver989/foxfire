use agent_client_protocol::Error;
use agent_client_protocol::v2::schema::{NewSessionRequest, SessionId};
use foxfire_acp::artifact::{Artifact, ArtifactContent, ArtifactId, ArtifactPayload};
use foxfire_acp::client::{AcpClient, AcpClientError, AcpEvent, connect_acp_client};
use foxfire_acp::testing::{FakeAgent, SessionTools, initialize_request, run_local};
use foxfire_artifacts::ArtifactHost;
use foxfire_artifacts::client::{LoadError, fetch};
use foxfire_artifacts::store::InMemory;
use serde_json::json;
use std::fs;
use std::io;
use std::path::PathBuf;
use tempfile::TempDir;
use thiserror::Error as ThisError;

#[test]
fn an_artifact_is_fetched_from_the_session_that_shows_it() -> Result<(), TestError> {
    run_local(async {
        let mut shown = Shown::open().await?;
        let pricing = shown.submit("pricing.html", "<h1>Pricing</h1>").await?;
        assert_eq!(shown.fetch(pricing.id).await?, html("<h1>Pricing</h1>"));

        let result = shown.fetch(html("<h1>Never shown</h1>").id()).await;
        assert!(matches!(result, Err(LoadError::Fetch(_))), "{result:?}");
        Ok(())
    })
}

const SESSION: &str = "session";

#[derive(Debug, ThisError)]
enum TestError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Client(#[from] AcpClientError),
    #[error("the tool refused: {0}")]
    Tool(#[from] Error),
    #[error(transparent)]
    Load(#[from] LoadError),
    #[error("connection closed")]
    Closed,
}

struct Shown {
    client: AcpClient,
    tools: SessionTools,
    workspace: TempDir,
}

impl Shown {
    async fn open() -> Result<Self, TestError> {
        let (agent, mut requests) = FakeAgent::new(SESSION).mcp_acp().capture();
        let host = ArtifactHost::new(agent.serve(), InMemory::default());
        let client = connect_acp_client(host, initialize_request()).await?;
        let workspace = TempDir::new()?;
        client.handle.request(NewSessionRequest::new(workspace.path())).await?;
        let tools = requests.opened_tools().await.ok_or(TestError::Closed)?;
        Ok(Self { client, tools, workspace })
    }

    async fn submit(&mut self, name: &str, page: &str) -> Result<Artifact, TestError> {
        let path: PathBuf = self.workspace.path().join(name);
        fs::write(&path, page)?;
        self.tools.call("submit_artifact", json!({ "artifacts": [{ "url": path }] })).await?;
        while let Some(event) = self.client.event_rx.recv().await {
            if let AcpEvent::Artifact(ArtifactPayload { set, .. }) = event {
                return Ok(set.first);
            }
        }
        Err(TestError::Closed)
    }

    async fn fetch(&self, id: ArtifactId) -> Result<ArtifactContent, LoadError> {
        fetch(&self.client.handle, SessionId::new(SESSION), id).await
    }
}

fn html(page: &str) -> ArtifactContent {
    ArtifactContent::Html(page.to_owned())
}
