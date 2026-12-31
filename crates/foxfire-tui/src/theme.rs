use crate::settings::{ThemeSettings, load_theme_file};
use foxfire_review_ratatui::theme::{ReviewTheme, SelectionState, ThemeError, ThemeId};
use foxfire_review_ratatui::{RatatuiUiTheme, composite_color, layered_style};
use ratatui::style::{Color, Style};
use std::path::Path;
use std::sync::Arc;
use std::{fs, io};
use thiserror::Error;
use tokio::task::JoinError;

#[derive(Clone, Debug)]
pub struct Theme {
    pub text_primary: Color,
    pub text_secondary: Color,
    pub background: Color,
    pub accent: Color,
    pub heading: Color,
    pub blockquote: Color,
    pub code_fg: Color,
    pub code_bg: Color,
    pub success: Color,
    pub warning: Color,
    pub error: Color,
    pub info: Color,
    pub muted: Color,
    review: Arc<ReviewTheme>,
}

#[derive(Debug, Error)]
pub enum ThemeLoadError {
    #[error("Could not read theme: {0}")]
    Io(#[from] io::Error),
    #[error(transparent)]
    Theme(#[from] ThemeError),
    #[error("Invalid theme file name: {0}")]
    InvalidFile(String),
}

#[derive(Debug, Error)]
pub enum ThemeApplicationError {
    #[error(transparent)]
    Load(#[from] ThemeLoadError),
    #[error("Could not save theme settings: {0}")]
    Save(#[source] io::Error),
    #[error("Theme task failed: {0}")]
    Task(#[from] JoinError),
}

impl Theme {
    pub fn load_selection(selection: &ThemeSettings) -> Result<Self, ThemeLoadError> {
        match selection {
            ThemeSettings::Builtin { id } => Ok(Self::from_review(ReviewTheme::builtin(id)?)),
            ThemeSettings::File { file } => load_theme_file(file),
        }
    }

    pub fn load_from_path(path: &Path) -> Result<Self, ThemeLoadError> {
        if path.extension().is_none_or(|extension| extension != "json") {
            return Err(ThemeLoadError::InvalidFile(path.display().to_string()));
        }
        let bytes = fs::read(path)?;
        Ok(Self::from_review(ReviewTheme::from_bytes(
            ThemeId::Custom(path.file_name().unwrap_or_default().to_string_lossy().into_owned()),
            &bytes,
        )?))
    }

    pub fn review(&self) -> &ReviewTheme {
        &self.review
    }

    pub fn surface_style(&self) -> Style {
        let ui = self.review.ui;
        layered_style(ui.text, ui.surface, ui.canvas)
    }

    pub fn selection_style(&self, state: SelectionState) -> Style {
        RatatuiUiTheme::from(&self.review.ui).selection_style(state)
    }

    pub fn from_review(review: ReviewTheme) -> Self {
        let ui = RatatuiUiTheme::from(&review.ui);
        let color = |value| composite_color(value, review.diff.background);
        Self {
            text_primary: ui.text,
            text_secondary: ui.text_secondary,
            background: ui.canvas,
            accent: ui.accent,
            heading: color(review.markdown.heading),
            blockquote: color(review.markdown.quote),
            code_fg: color(review.markdown.code),
            code_bg: color(review.markdown.code_background),
            success: ui.positive,
            warning: ui.warning,
            error: ui.destructive,
            info: ui.info,
            muted: ui.text_muted,
            review: Arc::new(review),
        }
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::from_review(ReviewTheme::default())
    }
}
