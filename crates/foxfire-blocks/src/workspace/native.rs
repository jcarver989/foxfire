use std::io;
use std::path::{Path, PathBuf};

use foxfire_core::native::local_status;
use foxfire_core::session_model::WorkspaceStatus;
use foxfire_runtime::{Context, Factory, Instance, Runtime, RuntimeBuilder, RuntimeError, block_impl};
use tokio::task::spawn_blocking;
use uuid::Uuid;

use super::{Workspace, WorkspaceError, WorkspaceState};
use crate::{diff, file_tree, review};

/// Build the workspace catalog for one granted directory. Git is optional.
pub async fn builder(root: &Path) -> io::Result<RuntimeBuilder> {
    let root = tokio::fs::canonicalize(root).await?;
    let path = root.clone();
    let fs = spawn_blocking(move || file_tree::WorkspaceFs::open(&path)).await.map_err(io::Error::other)??;
    let repository = diff::Repository::discover(&root).await;
    let review_available = repository.is_some();
    let id = Uuid::new_v4();
    let workspace = Workspace::bind(Factory::new(move |_| WorkspaceActor::open(root.clone(), id, review_available)));
    Ok(Runtime::builder()
        .register(workspace)
        .register(file_tree::definition(fs))
        .register(diff::definition(repository))
        .register(review::definition()))
}

struct WorkspaceActor {
    root: PathBuf,
    initial: WorkspaceState,
}

impl WorkspaceActor {
    async fn open(root: PathBuf, id: Uuid, review_available: bool) -> Result<Self, RuntimeError> {
        let WorkspaceStatus { display_dir, git_ref } =
            status(&root).await.map_err(|e| RuntimeError::Factory(e.to_string()))?;
        let initial = WorkspaceState { workspace_id: id.to_string(), display_dir, git_ref, review_available };
        Ok(Self { root, initial })
    }
}

async fn status(root: &Path) -> Result<WorkspaceStatus, WorkspaceError> {
    let path = root.to_owned();
    spawn_blocking(move || local_status(&path)).await.map_err(|_| WorkspaceError::Unavailable)
}

impl Instance for WorkspaceActor {
    type Contract = Workspace;
    fn initial_state(&self) -> WorkspaceState {
        self.initial.clone()
    }
}

#[block_impl(super::Workspace)]
impl WorkspaceActor {
    async fn refresh(&mut self, cx: &mut Context<Self>) -> Result<(), WorkspaceError> {
        let status = status(&self.root).await?;
        let state = cx.state_mut();
        state.display_dir = status.display_dir;
        state.git_ref = status.git_ref;
        Ok(())
    }
}
