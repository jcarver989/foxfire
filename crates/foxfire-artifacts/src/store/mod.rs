mod tmp_dir;

use foxfire_acp::artifact::{ArtifactId, ContentError};
use std::io;
use std::path::PathBuf;
use thiserror::Error;

pub use tmp_dir::TmpDir;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("no artifact is kept under {0}")]
    Missing(ArtifactId),
    #[error("failed to use {}: {source}", path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error(transparent)]
    Content(#[from] ContentError),
}
