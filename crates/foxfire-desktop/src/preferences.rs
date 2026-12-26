use clankerdiff_ui_core::ThemePreference;
use foxfire_core::settings::SettingsFile;
use rouge::reactive::{Signal, Stored, signal, stored};
use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};

pub const DESKTOP_SECTION: &str = "desktop";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct DesktopSettings {
    pub theme: ThemePreference,
    pub reduced_motion: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interface_size: Option<f32>,
    /// Earlier versions always wrote one, and refusing it would discard the rest of the section.
    #[serde(skip_serializing)]
    display_name: IgnoredAny,
}

#[derive(Clone, Copy)]
pub struct Preferences {
    file: Stored<Option<SettingsFile>>,
    settings: Signal<DesktopSettings>,
    readable: Stored<bool>,
}

impl Preferences {
    pub fn load(file: Option<SettingsFile>) -> Self {
        let preferences =
            Self { file: stored(file), settings: signal(DesktopSettings::default()), readable: stored(true) };
        preferences.reload();
        preferences
    }

    pub fn with<T>(&self, read: impl FnOnce(&DesktopSettings) -> T) -> T {
        self.settings.with(read)
    }

    pub fn with_untracked<T>(&self, read: impl FnOnce(&DesktopSettings) -> T) -> T {
        self.settings.with_untracked(read)
    }

    pub fn update(&self, change: impl FnOnce(&mut DesktopSettings)) {
        let mut next = self.settings.get_untracked();
        change(&mut next);
        if self.settings.with_untracked(|settings| settings == &next) {
            return;
        }
        self.save(&next);
        self.settings.set(next);
    }

    pub fn reload(&self) {
        let read = self.file.with(|file| file.as_ref().map(|file| file.read::<DesktopSettings>(DESKTOP_SECTION)));
        match read.transpose() {
            Ok(settings) => {
                self.readable.set(true);
                self.settings.set_if_changed(settings.unwrap_or_default());
            }
            Err(error) => {
                tracing::warn!(%error, "keeping the desktop settings as they were");
                self.readable.set(false);
            }
        }
    }

    fn save(&self, settings: &DesktopSettings) {
        if !self.readable.get() {
            tracing::warn!("not saving the desktop settings over a section that cannot be read");
            return;
        }
        self.file.with(|file| {
            if let Some(Err(error)) = file.as_ref().map(|file| file.write(DESKTOP_SECTION, settings)) {
                tracing::warn!(%error, "could not save the desktop settings");
            }
        });
    }
}
