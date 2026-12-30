#[path = "agent_test.rs"]
mod agent_test;
#[path = "code_review_test.rs"]
mod code_review_test;
#[path = "diff_test.rs"]
mod diff_test;
#[path = "file_tree_test.rs"]
mod file_tree_test;
#[path = "launch_test.rs"]
mod launch_test;
#[cfg(feature = "websocket")]
#[path = "remote_test.rs"]
mod remote_test;
#[path = "review_test.rs"]
mod review_test;
#[path = "session_test.rs"]
mod session_test;
#[path = "transcript_test.rs"]
mod transcript_test;
#[path = "workspace_test.rs"]
mod workspace_test;

use clankerdiff_client::ConnectionState;
use foxfire_blocks::agent::{AgentError, TranscriptSyncError};
use foxfire_blocks::diff::{Diff, DiffConfig, DiffError, DiffView, DocumentRevision, Side};
use foxfire_blocks::file_tree::{FileTree, TreeConfig, TreeError};
use foxfire_blocks::files::{InvalidPath, RepoPath};
use foxfire_blocks::prelude::*;
use foxfire_blocks::review::{DeliveryError, ReviewError};
#[cfg(feature = "websocket")]
use foxfire_blocks::session::OpenError;
use foxfire_blocks::session::{BlockSession, SessionLease};
use foxfire_blocks::workspace::WorkspaceError;
use foxfire_blocks::{CodeReview, wait_for_document, workspace};
use foxfire_core::session_core::{SessionView, ViewInput};
use foxfire_core::session_model::WorkspaceAccess;
use foxfire_core::testing::TestWorkspace;
use foxfire_runtime::WatchError;
use foxfire_runtime::{BlockHandle, CallError, Client, RpcError, Runtime, RuntimeError, StreamError};
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::{fs, io};
use thiserror::Error;
use tokio::sync::oneshot::error::RecvError;

pub(crate) type TestResult<T = ()> = Result<T, TestError>;

#[derive(Debug, Error)]
pub(crate) enum TestError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Path(#[from] InvalidPath),
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    #[error(transparent)]
    Workspace(#[from] CallError<WorkspaceError>),
    #[error(transparent)]
    Tree(#[from] CallError<TreeError>),
    #[error(transparent)]
    Diff(#[from] CallError<DiffError>),
    #[error(transparent)]
    Stream(#[from] StreamError),
    #[error(transparent)]
    Rpc(#[from] RpcError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Agent(#[from] CallError<AgentError>),
    #[error(transparent)]
    Review(#[from] CallError<ReviewError>),
    #[error(transparent)]
    Delivery(#[from] DeliveryError),
    #[error(transparent)]
    Transcript(#[from] TranscriptSyncError),
    #[error(transparent)]
    Watch(#[from] WatchError),
    #[error(transparent)]
    Upstream(#[from] agent_client_protocol::Error),
    #[error(transparent)]
    Receiver(#[from] RecvError),
    #[cfg(feature = "websocket")]
    #[error(transparent)]
    Open(#[from] OpenError),
    #[error("stream ended")]
    Ended,
}

struct Fixture {
    host: Runtime,
    client: Client,
    repo: TestWorkspace,
}

impl Fixture {
    async fn open(repo: TestWorkspace) -> TestResult<Self> {
        let host = workspace::builder(repo.root()).await?.build()?;
        Self::connect(repo, host).await
    }

    async fn connect(repo: TestWorkspace, host: Runtime) -> TestResult<Self> {
        let client = crate::client(&host).await?;
        Ok(Self { host, client, repo })
    }

    async fn tree(&self, root: Option<&str>) -> TestResult<BlockHandle<FileTree>> {
        let root = root.map(RepoPath::parse).transpose()?;
        Ok(self.client.create::<FileTree>(TreeConfig { root }).await?)
    }

    async fn diff(&self) -> TestResult<BlockHandle<Diff>> {
        Ok(self.client.create::<Diff>(DiffConfig::default()).await?)
    }

    async fn shutdown(self) -> TestResult {
        drop(self.client);
        Ok(self.host.shutdown().await?)
    }
}

pub(crate) async fn wait_for_review(session: &mut BlockSession) {
    loop {
        if let ViewInput::GitReview(state) = session.next().await {
            assert!(!matches!(state.connection, ConnectionState::Failed(_)), "{state:?}");
            assert!(!state.capabilities.repository);
            if state.snapshot.is_some() {
                return;
            }
        }
    }
}

async fn ready(diff: &BlockHandle<Diff>, path: &str) -> TestResult<DocumentRevision> {
    Ok(wait_for_document(&mut diff.watch().await?, &RepoPath::parse(path)?).await?)
}

struct AttachedSession {
    session: BlockSession,
    core: SessionView,
}

impl AttachedSession {
    async fn open(client: &Client, lease: Option<SessionLease>) -> TestResult<Self> {
        let (config, mut session) = BlockSession::open(client.clone(), lease).await?;
        assert_eq!(config.model.workspace_access(), WorkspaceAccess::Remote);
        let mut core = SessionView::new(config);
        core.on_input(session.try_next().ok_or(TestError::Ended)?);
        Ok(Self { session, core })
    }
}
