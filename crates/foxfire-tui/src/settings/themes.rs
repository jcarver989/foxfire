use crate::settings::foxfire_home;
use clankerdiff_ratatui::theme::{ReviewTheme, ThemeChoice};
use std::fs;
use tracing::warn;

use crate::theme::{Theme, ThemeLoadError};
use std::path::{Path, PathBuf};

/// A file in the user's theme directory. One that does not load is still listed,
/// so choosing it can say what is wrong with it.
#[derive(Debug, Clone)]
pub struct ThemeFile {
    pub name: String,
    pub theme: Option<ReviewTheme>,
}

impl ThemeFile {
    pub fn label(&self) -> &str {
        self.name.trim_end_matches(".json")
    }
}

/// The themes a review can preview: the built-in ones and every file that loads.
pub(crate) fn review_theme_choices(files: &[ThemeFile]) -> Vec<ThemeChoice> {
    let custom = files.iter().filter_map(|file| Some(ThemeChoice::new(file.label(), file.theme.clone()?)));
    ThemeChoice::catalog().iter().cloned().chain(custom).collect()
}

pub fn list_theme_files() -> Vec<ThemeFile> {
    let Some(directory) = themes_dir_path() else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut files = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            if !entry.file_type().ok()?.is_file() {
                return None;
            }
            let name = entry.file_name().into_string().ok()?;
            validate_file_name(&name).ok()?;
            Some(name)
        })
        .collect::<Vec<_>>();
    files.sort_unstable();
    files
        .into_iter()
        .map(|name| {
            let theme = load_theme_file(&name)
                .inspect_err(|error| warn!(%name, %error, "Could not load theme file"))
                .ok()
                .map(|theme| theme.review().clone());
            ThemeFile { name, theme }
        })
        .collect()
}

pub fn load_theme_file(file: &str) -> Result<Theme, ThemeLoadError> {
    let path = resolve_theme_file_path_from_name(file)?;
    if !fs::symlink_metadata(&path)?.file_type().is_file() {
        return Err(ThemeLoadError::InvalidFile(file.into()));
    }
    Theme::load_from_path(&path)
}

pub(super) fn validate_file_name(file: &str) -> Result<(), ThemeLoadError> {
    let path = Path::new(file);
    if file.is_empty()
        || file.trim() != file
        || path.file_name().and_then(|name| name.to_str()) != Some(file)
        || file.contains(['/', '\\'])
        || path.extension().is_none_or(|extension| extension != "json")
    {
        return Err(ThemeLoadError::InvalidFile(file.into()));
    }
    Ok(())
}

fn resolve_theme_file_path_from_name(file: &str) -> Result<PathBuf, ThemeLoadError> {
    validate_file_name(file)?;
    themes_dir_path().map(|directory| directory.join(file)).ok_or_else(|| ThemeLoadError::InvalidFile(file.into()))
}

fn themes_dir_path() -> Option<PathBuf> {
    foxfire_home().map(|home| home.join("themes"))
}
