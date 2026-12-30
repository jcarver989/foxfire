use super::{EntryKind, FileTree, FileTreeExt, TreeError};
use crate::files::RepoPath;
use foxfire_runtime::{BlockHandle, CallError};

/// Lists regular files under the tree's configured root in workspace path order.
/// The caller retains the handle. Symlinks and special files are skipped.
pub async fn list_files(tree: &BlockHandle<FileTree>) -> Result<Vec<RepoPath>, CallError<TreeError>> {
    let mut directories = vec![None];
    let mut paths = Vec::new();
    while let Some(directory) = directories.pop() {
        let mut cursor = None;
        loop {
            let page = tree.list(directory.clone(), cursor).await?;
            for entry in page.entries {
                match entry.kind {
                    EntryKind::Directory => directories.push(Some(entry.path)),
                    EntryKind::File => paths.push(entry.path),
                    EntryKind::Symlink | EntryKind::Other => (),
                }
            }
            let Some(next) = page.next else { break };
            cursor = Some(next);
        }
    }
    paths.sort_unstable();
    Ok(paths)
}
