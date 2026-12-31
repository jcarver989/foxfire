use super::App;
use crate::command::HostCommand;
use crate::settings::overlay::{SettingsChange, SettingsMenuEntry, THEME_CONFIG_ID};
use crate::settings::{ThemeFile, ThemeSettings, UiSettings};
use crate::theme::{Theme, ThemeApplicationError};
use foxfire_core::session_config_view::{LocalConfigSelect, LocalConfigValue};
use foxfire_review_ratatui::theme::ReviewTheme;

impl App {
    /// Themes are loaded and persisted by the host. Only one change runs
    /// at a time, because two racing saves can finish in either order and leave
    /// both the renderer and the settings file on a choice the user moved past.
    pub(super) fn apply_theme_change(&mut self, value: &str) {
        let selection = match ThemeSettings::from_selection_id(value) {
            Ok(selection) => selection,
            Err(error) => {
                self.update_core(|core| core.notify(&format!("Invalid theme selection: {error}")));
                return;
            }
        };
        if self.ui.theme_in_flight {
            self.ui.queued_theme = Some(selection);
        } else {
            self.start_theme_change(selection);
        }
    }

    pub(super) fn finish_theme_change(&mut self, result: Result<(Box<UiSettings>, Theme), ThemeApplicationError>) {
        match result {
            Ok((settings, theme)) => {
                self.ui.theme = theme;
                self.ui.settings = *settings;
            }
            Err(error) => self.update_core(|core| core.notify(&format!("Failed to apply theme: {error}"))),
        }
        self.ui.theme_generation.bump();
        self.ui.theme_in_flight = false;
        if let Some(selection) = self.ui.queued_theme.take() {
            self.start_theme_change(selection);
        }
        self.apply_settings_change(&SettingsChange {
            config_id: THEME_CONFIG_ID.to_string(),
            new_value: self.ui.settings.theme.selection_id(),
        });
    }

    fn start_theme_change(&mut self, theme: ThemeSettings) {
        self.ui.theme_in_flight = true;
        let settings = Box::new(UiSettings { theme, ..self.ui.settings.clone() });
        self.queue(HostCommand::ApplyTheme { settings });
    }
}

pub(super) fn build_theme_entries(settings: &UiSettings, files: &[ThemeFile]) -> Vec<SettingsMenuEntry> {
    let builtin = ReviewTheme::catalog().into_iter().map(|descriptor| LocalConfigValue {
        value: format!("builtin:{}", descriptor.id),
        name: descriptor.name,
        description: Some("Built-in theme".into()),
        ..LocalConfigValue::default()
    });
    let custom = files.iter().map(|file| LocalConfigValue {
        value: format!("file:{}", file.name),
        name: file.label().to_string(),
        ..LocalConfigValue::default()
    });
    let values: Vec<LocalConfigValue> = builtin.chain(custom).collect();

    let current_file = settings.theme.selection_id();

    vec![SettingsMenuEntry {
        config_id: THEME_CONFIG_ID.to_string(),
        title: "Theme".to_string(),
        select: LocalConfigSelect { current_value: current_file, values, multi_select: false },
    }]
}
