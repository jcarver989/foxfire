use clankerdiff_core::DiffError;
use foxfire_review_ratatui::MarkdownCommitError;
use foxfire_review_ui::ThemeError;
use std::{convert::Infallible, fmt, num::TryFromIntError, str::Utf8Error};

#[derive(Debug, thiserror::Error)]
pub(crate) enum TestError {
    #[error("{0}")]
    Missing(&'static str),
    #[error(transparent)]
    Diff(#[from] DiffError),
    #[error(transparent)]
    Commit(#[from] MarkdownCommitError),
    #[error(transparent)]
    Theme(#[from] ThemeError),
    #[error(transparent)]
    Terminal(#[from] Infallible),
    #[error(transparent)]
    Format(#[from] fmt::Error),
    #[error(transparent)]
    Utf8(#[from] Utf8Error),
    #[error(transparent)]
    Coordinate(#[from] TryFromIntError),
}

impl From<&'static str> for TestError {
    fn from(message: &'static str) -> Self {
        Self::Missing(message)
    }
}
