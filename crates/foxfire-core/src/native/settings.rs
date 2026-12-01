use crate::fs::{JsonFileError, write_atomic};
use crate::path::app_home;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use thiserror::Error;

pub const SETTINGS_FILE: &str = "settings.json";

pub const EMPTY_SETTINGS: &str = "{}\n";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsFile {
    path: PathBuf,
}

#[derive(Debug, Error)]
pub enum ReplaceError {
    #[error("{} changed since it was opened", .path.display())]
    Changed { path: PathBuf, current: String },
    #[error(transparent)]
    File(#[from] JsonFileError),
}

impl SettingsFile {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn user() -> Option<Self> {
        app_home("FOXFIRE_HOME", ".foxfire").map(|home| Self::new(home.join(SETTINGS_FILE)))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn text(&self) -> Result<String, JsonFileError> {
        match fs::read_to_string(&self.path) {
            Ok(text) => Ok(text),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(EMPTY_SETTINGS.to_owned()),
            Err(source) => Err(JsonFileError::Io { path: self.path.clone(), source }),
        }
    }

    pub fn read<T: DeserializeOwned + Default>(&self, key: &str) -> Result<T, JsonFileError> {
        let Some(section) = self.sections()?.remove(key) else {
            return Ok(T::default());
        };
        serde_json::from_value(section).map_err(|source| JsonFileError::Section {
            path: self.path.clone(),
            key: key.to_owned(),
            source,
        })
    }

    pub fn write<T: Serialize + ?Sized>(&self, key: &str, value: &T) -> Result<(), JsonFileError> {
        let value = serde_json::to_value(value).map_err(|source| JsonFileError::Section {
            path: self.path.clone(),
            key: key.to_owned(),
            source,
        })?;
        self.update(|sections| {
            sections.insert(key.to_owned(), value);
        })
    }

    pub fn update(&self, change: impl FnOnce(&mut Map<String, Value>)) -> Result<(), JsonFileError> {
        let mut sections = self.sections()?;
        let before = sections.clone();
        change(&mut sections);
        if sections == before && self.path.exists() {
            return Ok(());
        }
        self.write_text(&pretty(&sections))
    }

    pub fn replace(&self, text: &str, opened: &str) -> Result<(), ReplaceError> {
        serde_json::from_str::<Map<String, Value>>(text)
            .map_err(|source| JsonFileError::Json { path: self.path.clone(), source })?;
        let current = self.text()?;
        if current != opened {
            return Err(ReplaceError::Changed { path: self.path.clone(), current });
        }
        Ok(self.write_text(text)?)
    }

    fn sections(&self) -> Result<Map<String, Value>, JsonFileError> {
        let text = self.text()?;
        serde_json::from_str(&text).map_err(|source| JsonFileError::Json { path: self.path.clone(), source })
    }

    fn write_text(&self, text: &str) -> Result<(), JsonFileError> {
        write_atomic(&self.path, text.as_bytes())
            .map_err(|source| JsonFileError::Io { path: self.path.clone(), source })
    }
}

fn pretty(sections: &Map<String, Value>) -> String {
    let mut text = serde_json::to_string_pretty(sections).unwrap_or_else(|_| EMPTY_SETTINGS.trim_end().to_owned());
    text.push('\n');
    text
}
