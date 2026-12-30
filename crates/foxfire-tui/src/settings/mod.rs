#[cfg(feature = "testing")]
pub mod overlay;
#[cfg(not(feature = "testing"))]
pub(crate) mod overlay;
mod settings_model;
mod themes;

use clankerdiff_ratatui::theme::ReviewTheme;
pub(crate) use settings_model::SettingsModel;
pub(crate) use themes::{builtin_review_theme_choices, review_theme_choices};
pub use themes::{list_theme_files, load_theme_file};

use foxfire_core::path::app_home;
use foxfire_core::settings::SettingsFile;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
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
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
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
    ToggleGitDiff,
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
            clankerdiff_ratatui::theme::ReviewTheme::builtin(id)?;
            Ok(Self::Builtin { id: id.into() })
        } else if let Some(file) = value.strip_prefix("file:") {
            themes::validate_file_name(file)?;
            Ok(Self::File { file: file.into() })
        } else {
            Err(ThemeLoadError::InvalidFile(value.into()))
        }
    }
}

fn deserialize_theme_file<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let file = String::deserialize(deserializer)?;
    themes::validate_file_name(&file).map_err(serde::de::Error::custom)?;
    Ok(file)
}

fn deserialize_builtin_theme<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let id = String::deserialize(deserializer)?;
    ReviewTheme::builtin(&id).map_err(serde::de::Error::custom)?;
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
            separator: self.separator.unwrap_or_else(default_separator),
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

fn deserialize_segments<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<StatusLineSegmentConfig>>, D::Error> {
    let segments = Option::<Vec<SegmentWire>>::deserialize(deserializer)?;
    let parse = |segment| match segment {
        SegmentWire::Name(name) => {
            serde_json::from_value(serde_json::json!({ "type": name })).map_err(serde::de::Error::custom)
        }
        SegmentWire::Config(config) => Ok(config),
    };
    segments.map(|segments| segments.into_iter().map(parse).collect()).transpose()
}

fn default_separator() -> String {
    " · ".to_string()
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

pub fn resolve_status_line_settings(settings: &UiSettings) -> ResolvedStatusLineSettings {
    settings.status_line.clone().unwrap_or_default().resolve()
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

pub fn save_settings(settings: &UiSettings) -> std::io::Result<()> {
    let file = SettingsFile::user()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "Unable to resolve Foxfire settings path"))?;
    file.write(TUI_SECTION, settings).map_err(std::io::Error::other)
}

fn foxfire_home() -> Option<PathBuf> {
    app_home("FOXFIRE_HOME", ".foxfire")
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

#[cfg(test)]
mod tests {
    use super::*;
    use StatusLineSegmentConfig::{Agent, Cwd, GitRef, Model, Text};
    use serde_json::json;

    #[test]
    fn launcher_defaults_fill_only_missing_status_line_fields() {
        let settings = UiSettings {
            status_line: Some(StatusLineSettings {
                separator: Some(" | ".to_string()),
                left: None,
                right: Some(Vec::new()),
            }),
            ..UiSettings::default()
        };
        let defaults = StatusLineSettings {
            separator: Some(" · ".to_string()),
            left: Some(vec![StatusLineSegmentConfig::GitRef]),
            right: Some(vec![StatusLineSegmentConfig::Agent]),
        };

        assert_eq!(
            settings.with_default_status_line(defaults).status_line,
            Some(StatusLineSettings {
                separator: Some(" | ".into()),
                left: Some(vec![GitRef]),
                right: Some(Vec::new()),
            })
        );
    }

    #[test]
    fn tagged_and_shorthand_segments_preserve_other_settings() -> serde_json::Result<()> {
        let tagged = json!({
            "left": [{"type": "cwd"}, {"type": "gitRef"}],
            "right": [{"type": "agent"}, {"type": "model", "maxWidth": 32}]
        });
        let mixed = json!({"left": ["cwd", "gitRef"], "right": ["agent", {"type": "model", "maxWidth": 32}]});
        let expected = StatusLineSettings {
            left: Some(vec![Cwd { max_width: None }, GitRef]),
            right: Some(vec![Agent, Model { max_width: Some(32) }]),
            ..Default::default()
        };
        for status_line in [&tagged, &mixed] {
            let settings: UiSettings = serde_json::from_value(json!({
                "contentPadding": 4,
                "theme": {"source": "file", "file": "nord.json"},
                "statusLine": status_line
            }))?;
            assert_eq!(settings.content_padding, Some(4));
            assert_eq!(settings.theme, ThemeSettings::File { file: "nord.json".into() });
            assert_eq!(settings.status_line.as_ref(), Some(&expected), "{status_line}");
            assert_eq!(serde_json::to_value(settings.status_line)?, tagged);
        }
        Ok(())
    }

    #[test]
    fn status_line_preserves_segment_options_and_omits_missing_fields() -> serde_json::Result<()> {
        for (wire, expected) in [
            (
                json!({"left": [{"type": "cwd"}, {"type": "gitRef"}]}),
                StatusLineSettings { left: Some(vec![Cwd { max_width: None }, GitRef]), ..Default::default() },
            ),
            (
                json!({"right": [{"type": "cwd", "maxWidth": 30}]}),
                StatusLineSettings { right: Some(vec![Cwd { max_width: Some(30) }]), ..Default::default() },
            ),
            (
                json!({"left": [{"type": "text", "value": "hello", "style": "warning"}]}),
                StatusLineSettings {
                    left: Some(vec![Text { value: "hello".into(), style: Some(StatusLineStyle::Warning) }]),
                    ..Default::default()
                },
            ),
        ] {
            let settings: UiSettings = serde_json::from_value(json!({"statusLine": wire}))?;
            assert_eq!(settings.status_line, Some(expected), "{wire}");
            assert_eq!(serde_json::to_value(settings.status_line)?, wire);
        }
        Ok(())
    }

    #[test]
    fn rejects_unknown_status_line_fields_and_invalid_styles() {
        for (wire, expected) in [
            (json!({"left": [{"type": "cwd"}], "unknownField": true}), &["unknown field"][..]),
            (json!({"left": [{"type": "cwd", "maxWidth": 30, "foo": 42}]}), &["unknown field", "did not match"]),
            (
                json!({"left": [{"type": "text", "value": "hi", "style": "notARealStyle"}]}),
                &["unknown variant", "did not match"],
            ),
        ] {
            let Err(error) = serde_json::from_value::<UiSettings>(json!({"statusLine": wire})) else {
                panic!("accepted {wire}");
            };
            let message = error.to_string();
            assert!(expected.iter().any(|part| message.contains(part)), "{wire}: {message}");
        }
    }
}
