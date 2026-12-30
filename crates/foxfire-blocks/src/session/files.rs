use super::BlockSession;
use crate::file_tree::{FileTree, TreeConfig, TreeError, list_files};
use clankerdiff_core::RepoPath;
use foxfire_core::composer::file_listing::{FileListing, RepoFiles};
use foxfire_core::session_core::ViewInput;
use foxfire_runtime::{CallError, Client, Lifetime};
use std::path::PathBuf;

impl BlockSession {
    pub(super) fn start_file_listing(&mut self) {
        if self.status.current().state.review_available {
            return;
        }
        self.ready.push_back(ViewInput::WorkspaceFiles(FileListing::Pending));
        let client = self.client.clone();
        let root = self.cwd.clone();
        self.reads.push(Box::pin(async move {
            let listing = match list(client, root).await {
                Ok(files) => FileListing::Listed(files),
                Err(error) => FileListing::Failed(error.to_string()),
            };
            Some(ViewInput::WorkspaceFiles(listing))
        }));
    }
}

async fn list(client: Client, root: PathBuf) -> Result<RepoFiles, CallError<TreeError>> {
    let tree = client
        .create::<FileTree>(TreeConfig::default())
        .lifetime(Lifetime::Session)
        .await
        .map_err(CallError::Runtime)?;
    let paths = list_files(&tree).await;
    let _ = tree.close().await;
    let paths = paths?.into_iter().filter_map(|path| RepoPath::new(path.as_str()).ok()).collect::<Vec<_>>();
    Ok(RepoFiles { root, paths: paths.into() })
}
