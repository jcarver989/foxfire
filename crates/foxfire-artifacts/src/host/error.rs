use crate::store::StoreError;
use agent_client_protocol::Error;
use foxfire_acp::artifact::ContentError;
use std::io;
use std::path::PathBuf;
use thiserror::Error as ThisError;

#[derive(Debug, ThisError)]
pub(crate) enum ArtifactError {
    #[error("submit one or more artifacts")]
    Empty,
    #[error("file `{0}` occurs more than once in the submission")]
    Duplicate(String),
    #[error("these files belong to different artifact sets; submit each set separately")]
    DifferentSets,
    #[error("`{0}` is not a file:// URL or an absolute path")]
    Location(String),
    #[error("failed to read {}: {source}", path.display())]
    Read { path: PathBuf, source: io::Error },
    #[error("{} cannot be shown: {source}", path.display())]
    Content { path: PathBuf, source: ContentError },
    #[error("the session shows no such artifact")]
    NotShown,
    #[error("there is no comment {}; the comments waiting for an answer are {}", list(.unknown), list(.unanswered))]
    UnknownComments { unknown: Vec<u32>, unanswered: Vec<u32> },
    #[error("there is no comment {0}")]
    NoComment(u32),
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl From<ArtifactError> for Error {
    fn from(error: ArtifactError) -> Self {
        match error {
            ArtifactError::Store(_) => Self::internal_error(),
            _ => Self::invalid_params(),
        }
        .data(error.to_string())
    }
}

fn list(numbers: &[u32]) -> String {
    match numbers {
        [] => "none".to_owned(),
        numbers => numbers.iter().map(u32::to_string).collect::<Vec<_>>().join(", "),
    }
}
