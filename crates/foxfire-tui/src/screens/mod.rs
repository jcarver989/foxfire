pub mod artifact_review;
pub mod git_diff;

use crate::settings::overlay::{SettingsChange, THEME_CONFIG_ID};
use crate::surfaces::input::UiOutput;
use clankerdiff_ratatui::theme::ThemeId;

fn theme_change(id: ThemeId) -> UiOutput {
    let new_value = match id {
        ThemeId::Custom(name) => format!("file:{name}"),
        id => format!("builtin:{id}"),
    };
    UiOutput::ConfigChange(SettingsChange { config_id: THEME_CONFIG_ID.to_string(), new_value })
}
