use clankerdiff_core::{DiffError, RepoPathError};
use clankerdiff_markdown::MarkdownReviewError;
use foxfire_review_ui::ThemeError;
use rouge_core::testing::TestError;
use std::{fmt, io};

#[derive(Debug)]
pub(crate) enum ReviewTestError {
    Ui(TestError),
    Path(RepoPathError),
    Diff(DiffError),
    Markdown(MarkdownReviewError),
    Theme(ThemeError),
    Format(fmt::Error),
    Missing(io::Error),
}

impl fmt::Display for ReviewTestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ui(error) => error.fmt(f),
            Self::Path(error) => error.fmt(f),
            Self::Diff(error) => error.fmt(f),
            Self::Markdown(error) => error.fmt(f),
            Self::Theme(error) => error.fmt(f),
            Self::Format(error) => error.fmt(f),
            Self::Missing(error) => error.fmt(f),
        }
    }
}

impl From<TestError> for ReviewTestError {
    fn from(error: TestError) -> Self {
        Self::Ui(error)
    }
}

impl From<RepoPathError> for ReviewTestError {
    fn from(error: RepoPathError) -> Self {
        Self::Path(error)
    }
}

impl From<DiffError> for ReviewTestError {
    fn from(error: DiffError) -> Self {
        Self::Diff(error)
    }
}

impl From<MarkdownReviewError> for ReviewTestError {
    fn from(error: MarkdownReviewError) -> Self {
        Self::Markdown(error)
    }
}

impl From<ThemeError> for ReviewTestError {
    fn from(error: ThemeError) -> Self {
        Self::Theme(error)
    }
}

impl From<fmt::Error> for ReviewTestError {
    fn from(error: fmt::Error) -> Self {
        Self::Format(error)
    }
}

impl From<io::Error> for ReviewTestError {
    fn from(error: io::Error) -> Self {
        Self::Missing(error)
    }
}
