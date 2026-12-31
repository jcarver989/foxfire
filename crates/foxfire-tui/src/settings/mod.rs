pub(crate) mod overlay;
mod themes;

use foxfire_review_ratatui::theme::ReviewTheme;
use serde_json::json;
use std::io;
pub use themes::{ThemeFile, list_theme_files, load_theme_file};

use foxfire_core::settings::SettingsFile;
use serde::{Deserialize, Deserializer, Serialize, de};
use std::collections::BTreeMap;
use tracing::warn;

use crate::theme::ThemeLoadError;

pub const DEFAULT_CONTENT_PADDING: usize = 2;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UiSettings {
    pub theme: ThemeSettings,
    pub content_padding: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_line: Option<StatusLineSettings>,
    #[serde(default, deserialize_with = "deserialize_keybindings", skip_serializing_if = "BTreeMap::is_empty")]
    pub keybindings: BTreeMap<KeyAction, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KeyAction {
    Exit,
    Cancel,
    Submit,
    OpenCommandPicker,
    OpenFilePicker,
    CycleReasoning,
    CycleMode,
    OpenPromptSearch,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "lowercase", deny_unknown_fields)]
pub enum ThemeSettings {
    Builtin {
        #[serde(deserialize_with = "deserialize_builtin_theme")]
        id: String,
    },
    File {
        #[serde(deserialize_with = "deserialize_theme_file")]
        file: String,
    },
}

impl Default for ThemeSettings {
    fn default() -> Self {
        Self::Builtin { id: "sage".into() }
    }
}

impl ThemeSettings {
    pub fn selection_id(&self) -> String {
        match self {
            Self::Builtin { id } => format!("builtin:{id}"),
            Self::File { file } => format!("file:{file}"),
        }
    }

    pub fn from_selection_id(value: &str) -> Result<Self, ThemeLoadError> {
        if let Some(id) = value.strip_prefix("builtin:") {
            ReviewTheme::builtin(id)?;
            Ok(Self::Builtin { id: id.into() })
        } else if let Some(file) = value.strip_prefix("file:") {
            themes::validate_file_name(file)?;
            Ok(Self::File { file: file.into() })
        } else {
            Err(ThemeLoadError::InvalidFile(value.into()))
        }
    }
}

fn deserialize_keybindings<'de, T: Deserializer<'de>>(
    deserializer: T,
) -> Result<BTreeMap<KeyAction, String>, T::Error> {
    let mut bindings = BTreeMap::<String, String>::deserialize(deserializer)?;
    bindings.remove("toggleGitDiff");
    bindings
        .into_iter()
        .map(|(name, binding)| {
            let action = KeyAction::deserialize(de::value::StringDeserializer::<T::Error>::new(name))?;
            Ok((action, binding))
        })
        .collect()
}

fn deserialize_theme_file<'de, T: Deserializer<'de>>(deserializer: T) -> Result<String, T::Error> {
    let file = String::deserialize(deserializer)?;
    themes::validate_file_name(&file).map_err(de::Error::custom)?;
    Ok(file)
}

fn deserialize_builtin_theme<'de, T: Deserializer<'de>>(deserializer: T) -> Result<String, T::Error> {
    let id = String::deserialize(deserializer)?;
    ReviewTheme::builtin(&id).map_err(de::Error::custom)?;
    Ok(id)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StatusLineSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub separator: Option<String>,
    #[serde(default, deserialize_with = "deserialize_segments", skip_serializing_if = "Option::is_none")]
    pub left: Option<Vec<StatusLineSegmentConfig>>,
    #[serde(default, deserialize_with = "deserialize_segments", skip_serializing_if = "Option::is_none")]
    pub right: Option<Vec<StatusLineSegmentConfig>>,
}

/// A configured status-line segment, as a tagged object
/// (`{"type":"model","maxWidth":40}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum StatusLineSegmentConfig {
    Cwd {
        #[serde(default, rename = "maxWidth", skip_serializing_if = "Option::is_none")]
        max_width: Option<u16>,
    },
    GitRef,
    Agent,
    Mode,
    Model {
        #[serde(default, rename = "maxWidth", skip_serializing_if = "Option::is_none")]
        max_width: Option<u16>,
    },
    Reasoning,
    Context,
    ServerHealth,
    Text {
        value: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        style: Option<StatusLineStyle>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedStatusLineSettings {
    pub separator: String,
    pub left: Vec<StatusLineSegmentConfig>,
    pub right: Vec<StatusLineSegmentConfig>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StatusLineStyle {
    Primary,
    Secondary,
    Muted,
    Info,
    Success,
    Warning,
    Error,
}

impl UiSettings {
    /// Fill missing status-line fields while preserving explicit user settings.
    pub fn with_default_status_line(mut self, default: StatusLineSettings) -> Self {
        let current = self.status_line.unwrap_or_default();
        self.status_line = Some(StatusLineSettings {
            separator: current.separator.or(default.separator),
            left: current.left.or(default.left),
            right: current.right.or(default.right),
        });
        self
    }
}

impl StatusLineSettings {
    pub fn resolve(self) -> ResolvedStatusLineSettings {
        ResolvedStatusLineSettings {
            separator: self.separator.unwrap_or_else(|| " · ".to_string()),
            left: self.left.unwrap_or_else(default_left_segments),
            right: self.right.unwrap_or_else(default_right_segments),
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SegmentWire {
    Name(String),
    Config(StatusLineSegmentConfig),
}

fn deserialize_segments<'de, T: Deserializer<'de>>(
    deserializer: T,
) -> Result<Option<Vec<StatusLineSegmentConfig>>, T::Error> {
    let segments = Option::<Vec<SegmentWire>>::deserialize(deserializer)?;
    let parse = |segment| match segment {
        SegmentWire::Name(name) => serde_json::from_value(json!({ "type": name })).map_err(de::Error::custom),
        SegmentWire::Config(config) => Ok(config),
    };
    segments.map(|segments| segments.into_iter().map(parse).collect()).transpose()
}

fn default_left_segments() -> Vec<StatusLineSegmentConfig> {
    vec![StatusLineSegmentConfig::Cwd { max_width: None }, StatusLineSegmentConfig::GitRef]
}

fn default_right_segments() -> Vec<StatusLineSegmentConfig> {
    vec![
        StatusLineSegmentConfig::Agent,
        StatusLineSegmentConfig::Mode,
        StatusLineSegmentConfig::Model { max_width: None },
        StatusLineSegmentConfig::Reasoning,
        StatusLineSegmentConfig::Context,
        StatusLineSegmentConfig::ServerHealth,
    ]
}

pub fn resolve_content_padding(settings: &UiSettings) -> usize {
    settings.content_padding.map_or(DEFAULT_CONTENT_PADDING, |value| value.max(2) as usize)
}

pub const TUI_SECTION: &str = "tui";

pub fn load_or_create_settings() -> UiSettings {
    SettingsFile::user().map_or_else(
        || {
            warn!("Unable to resolve Foxfire settings path; using defaults");
            UiSettings::default()
        },
        |file| load_or_create(&file),
    )
}

pub fn save_settings(settings: &UiSettings) -> io::Result<()> {
    let file = SettingsFile::user()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Unable to resolve Foxfire settings path"))?;
    file.write(TUI_SECTION, settings).map_err(io::Error::other)
}

fn load_or_create(file: &SettingsFile) -> UiSettings {
    match file.read::<Option<UiSettings>>(TUI_SECTION) {
        Ok(Some(settings)) => settings,
        Ok(None) => {
            let defaults = UiSettings::default();
            if let Err(error) = file.write(TUI_SECTION, &defaults) {
                warn!("Failed to write default settings to {}: {error}", file.path().display());
            }
            defaults
        }
        Err(error) => {
            warn!("Failed to load settings: {error}");
            UiSettings::default()
        }
    }
}
