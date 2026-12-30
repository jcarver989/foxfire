#[path = "agent_test.rs"]
mod agent_test;
#[path = "code_review_test.rs"]
mod code_review_test;
#[path = "diff_test.rs"]
mod diff_test;
#[path = "file_tree_test.rs"]
mod file_tree_test;
#[path = "review_test.rs"]
mod review_test;
#[path = "transcript_test.rs"]
mod transcript_test;
#[path = "workspace_test.rs"]
mod workspace_test;

use foxfire_blocks::agent::{AgentError, TranscriptSyncError};
use foxfire_blocks::diff::{Diff, DiffConfig, DiffError, DiffView, DocumentRevision, Side};
use foxfire_blocks::file_tree::{FileTree, TreeConfig, TreeError};
use foxfire_blocks::files::{InvalidPath, RepoPath};
use foxfire_blocks::prelude::*;
use foxfire_blocks::review::{DeliveryError, ReviewError};
use foxfire_blocks::workspace::WorkspaceError;
use foxfire_blocks::{CodeReview, wait_for_document, workspace};
use foxfire_core::testing::TestWorkspace;
use foxfire_runtime::WatchError;
use foxfire_runtime::{BlockHandle, CallError, Client, RpcError, Runtime, RuntimeError, StreamError};
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::{fs, io};
use thiserror::Error;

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
    Receiver(#[from] tokio::sync::oneshot::error::RecvError),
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

async fn ready(diff: &BlockHandle<Diff>, path: &str) -> TestResult<DocumentRevision> {
    Ok(wait_for_document(&mut diff.watch().await?, &RepoPath::parse(path)?).await?)
}
