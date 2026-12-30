use std::collections::BTreeMap;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;

use cap_std::ambient_authority;
use cap_std::fs::{Dir, File, FileType};
use foxfire_runtime::prelude::*;
use tokio::task::spawn_blocking;

use super::{Entry, EntryKind, EntryPage, FileTree, PageCursor, TreeConfig, TreeError, TreeState};
use crate::files::{FileSelected, RepoPath};

const PAGE_SIZE: usize = 128;
const MAX_READ: u32 = 64 * 1024;

/// A directory capability shared by file trees, independent of the process working directory.
#[derive(Clone)]
pub struct WorkspaceFs {
    dir: Arc<Dir>,
    root: Option<RepoPath>,
}

impl WorkspaceFs {
    /// Grants access to the directory at `root` and its descendants.
    pub fn open(root: &Path) -> io::Result<Self> {
        let dir = Dir::open_ambient_dir(root, ambient_authority())?;
        Ok(Self { dir: Arc::new(dir), root: None })
    }

    async fn scoped(self, config: TreeConfig) -> Result<Self, RuntimeError> {
        let Some(root) = config.root else { return Ok(self) };
        let (dir, root) = spawn_blocking(move || self.dir.open_dir(root.as_str()).map(|dir| (dir, root)))
            .await
            .map_err(|_| RuntimeError::Unavailable)?
            .map_err(|_| RuntimeError::Factory("cannot open file tree root".into()))?;
        Ok(Self { dir: Arc::new(dir), root: Some(root) })
    }

    fn relative<'a>(&self, path: &'a RepoPath) -> Result<&'a str, TreeError> {
        let path = path.as_str();
        let Some(root) = &self.root else { return Ok(path) };
        path.strip_prefix(root.as_str()).and_then(|suffix| suffix.strip_prefix('/')).ok_or(TreeError::OutsideRoot)
    }

    async fn run<T: Send + 'static>(
        &self,
        op: impl FnOnce(&Self) -> Result<T, TreeError> + Send + 'static,
    ) -> Result<T, TreeError> {
        let fs = self.clone();
        spawn_blocking(move || op(&fs)).await.map_err(|_| TreeError::Unavailable)?
    }

    pub(crate) fn open_file(&self, path: &RepoPath) -> Result<File, TreeError> {
        let file = self.dir.open(self.check_file(path)?)?;
        if !file.metadata()?.is_file() {
            return Err(TreeError::NotFile);
        }
        Ok(file)
    }

    fn check_file<'a>(&self, path: &'a RepoPath) -> Result<&'a str, TreeError> {
        let relative = self.relative(path)?;
        self.dir.metadata(relative)?.is_file().then_some(relative).ok_or(TreeError::NotFile)
    }
}

/// Installs a file tree factory using the supplied workspace capability.
pub fn definition(fs: WorkspaceFs) -> Definition<TreeActor> {
    FileTree::bind(Factory::new(move |config| fs.clone().scoped(config)))
}

/// Each tree instance owns its scoped filesystem capability.
pub type TreeActor = WorkspaceFs;

impl Instance for WorkspaceFs {
    type Contract = FileTree;

    fn initial_state(&self) -> TreeState {
        TreeState::default()
    }
}

#[block_impl(super::FileTree)]
impl WorkspaceFs {
    async fn list(
        &self,
        directory: Option<RepoPath>,
        cursor: Option<PageCursor>,
        cx: &mut Context<Self>,
    ) -> Result<EntryPage, TreeError> {
        let directory = directory.or_else(|| self.root.clone());
        let revision = cx.state().listing_revision;
        if cursor.as_ref().is_some_and(|c| c.directory != directory || c.revision != revision) {
            return Err(TreeError::StaleCursor);
        }
        let cancellation = cx.cancellation();
        self.run(move |fs| {
            let children = match &directory {
                Some(path) if Some(path) != fs.root.as_ref() => fs.dir.read_dir(fs.relative(path)?)?,
                _ => fs.dir.entries()?,
            };
            let prefix = directory.as_ref().map_or_else(String::new, |path| format!("{}/", path.as_str()));
            // Keep only the smallest page and one lookahead, even for very large directories.
            let mut page = BTreeMap::new();
            for child in children {
                if cancellation.is_cancelled() {
                    return Err(TreeError::Unavailable);
                }
                let child = child?;
                let Ok(name) = child.file_name().into_string() else { continue };
                let Ok(path) = RepoPath::parse(format!("{prefix}{name}")) else { continue };
                if cursor.as_ref().is_some_and(|c| path <= c.after) {
                    continue;
                }
                page.insert(path, child);
                if page.len() > PAGE_SIZE + 1 {
                    page.pop_last();
                }
            }
            let more = page.len() > PAGE_SIZE;
            let mut entries = Vec::with_capacity(page.len().min(PAGE_SIZE));
            for (path, child) in page.into_iter().take(PAGE_SIZE) {
                entries.push(Entry { path, kind: child.file_type()?.into() });
            }
            let next = more.then(|| PageCursor { directory, revision, after: entries[PAGE_SIZE - 1].path.clone() });
            Ok(EntryPage { entries, next })
        })
        .await
    }

    fn select(&mut self, path: RepoPath, cx: &mut Context<Self>) -> Result<(), TreeError> {
        // A deleted file is still a valid review target.
        match self.check_file(&path) {
            Ok(_) | Err(TreeError::NotFound) => (),
            Err(error) => return Err(error),
        }
        cx.state_mut().selected = Some(path.clone());
        cx.emit(FileSelected { path, line: None });
        Ok(())
    }

    #[allow(clippy::unused_self)]
    fn refresh(&mut self, cx: &mut Context<Self>) -> Result<(), TreeError> {
        let revision = &mut cx.state_mut().listing_revision;
        *revision = revision.checked_add(1).ok_or(TreeError::LimitExceeded)?;
        Ok(())
    }

    async fn read(&self, path: RepoPath, offset: u64, length: u32) -> Result<Vec<u8>, TreeError> {
        if length > MAX_READ {
            return Err(TreeError::LimitExceeded);
        }
        self.run(move |fs| {
            let mut file = fs.open_file(&path)?;
            file.seek(SeekFrom::Start(offset))?;
            let mut bytes = Vec::new();
            file.take(u64::from(length)).read_to_end(&mut bytes)?;
            Ok(bytes)
        })
        .await
    }
}

impl From<FileType> for EntryKind {
    fn from(ty: FileType) -> Self {
        if ty.is_file() {
            Self::File
        } else if ty.is_dir() {
            Self::Directory
        } else if ty.is_symlink() {
            Self::Symlink
        } else {
            Self::Other
        }
    }
}

impl From<io::Error> for TreeError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::NotFound => Self::NotFound,
            io::ErrorKind::NotADirectory => Self::NotDirectory,
            _ => Self::Unavailable,
        }
    }
}
