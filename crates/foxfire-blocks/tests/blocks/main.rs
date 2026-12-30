#![cfg(all(feature = "host", not(target_arch = "wasm32")))]

mod code_review_test;
mod diff_test;
mod file_tree_test;
mod workspace_test;

use foxfire_blocks::diff::{Diff, DiffConfig, DiffError, DiffView, DocumentRevision, Side};
use foxfire_blocks::file_tree::{FileTree, TreeConfig, TreeError};
use foxfire_blocks::files::{InvalidPath, RepoPath};
use foxfire_blocks::prelude::*;
use foxfire_blocks::workspace::WorkspaceError;
use foxfire_blocks::{CodeReview, wait_for_document, workspace};
use foxfire_core::testing::TestWorkspace;
use foxfire_runtime::{BlockHandle, CallError, Client, Runtime, RuntimeError, StreamError};
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::{fs, io};
use thiserror::Error;

type TestResult<T = ()> = Result<T, TestError>;

#[derive(Debug, Error)]
enum TestError {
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
    #[error("selection stream ended")]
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
        Ok(Self { client: host.client(), host, repo })
    }
    async fn tree(&self, root: Option<&str>) -> TestResult<BlockHandle<FileTree>> {
        let root = root.map(RepoPath::parse).transpose()?;
        Ok(self.client.create::<FileTree>(TreeConfig { root }).await?)
    }
    async fn diff(&self) -> TestResult<BlockHandle<Diff>> {
        Ok(self.client.create::<Diff>(DiffConfig::default()).await?)
    }
    async fn shutdown(self) -> TestResult {
        Ok(self.host.shutdown().await?)
    }
}

async fn ready(diff: &BlockHandle<Diff>, path: &str) -> TestResult<DocumentRevision> {
    Ok(wait_for_document(&mut diff.watch().await?, &RepoPath::parse(path)?).await?)
}
