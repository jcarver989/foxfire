use super::BlockSession;
use crate::file_tree::{EntryKind, FileTree, FileTreeExt, TreeConfig, TreeError};
use clankerdiff_core::RepoPath;
use foxfire_core::composer::file_listing::{FileListing, RepoFiles};
use foxfire_core::session_core::Input;
use foxfire_runtime::{BlockHandle, CallError, Client, Lifetime};
use std::path::PathBuf;

impl BlockSession {
    pub(super) fn start_file_listing(&mut self) {
        if self.status.current().state.review_available {
            return;
        }
        self.ready.push_back(Input::WorkspaceFiles(FileListing::Pending));
        let client = self.client.clone();
        let root = self.cwd.clone();
        self.reads.push(Box::pin(async move {
            let listing = match list(client, root).await {
                Ok(files) => FileListing::Listed(files),
                Err(error) => FileListing::Failed(error.to_string()),
            };
            Some(Input::WorkspaceFiles(listing))
        }));
    }
}

async fn list(client: Client, root: PathBuf) -> Result<RepoFiles, CallError<TreeError>> {
    let tree = client
        .create::<FileTree>(TreeConfig::default())
        .lifetime(Lifetime::Session)
        .await
        .map_err(CallError::Runtime)?;
    let paths = walk(&tree).await;
    let _ = tree.close().await;
    Ok(RepoFiles { root, paths: paths?.into() })
}

async fn walk(tree: &BlockHandle<FileTree>) -> Result<Vec<RepoPath>, CallError<TreeError>> {
    let mut directories = vec![None];
    let mut paths = Vec::new();
    while let Some(directory) = directories.pop() {
        let mut cursor = None;
        loop {
            let page = tree.list(directory.clone(), cursor).await?;
            for entry in page.entries {
                match entry.kind {
                    EntryKind::Directory => directories.push(Some(entry.path)),
                    EntryKind::File => {
                        if let Ok(path) = RepoPath::new(entry.path.as_str()) {
                            paths.push(path);
                        }
                    }
                    EntryKind::Symlink | EntryKind::Other => (),
                }
            }
            let Some(next) = page.next else { break };
            cursor = Some(next);
        }
    }
    paths.sort_unstable_by(|a, b| a.as_str().cmp(b.as_str()));
    Ok(paths)
}
