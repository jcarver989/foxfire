//! The user's choice among the built-in review themes.

use super::ActiveReviewTheme;
use clankerdiff_ui_core::{Appearance, ReviewTheme, ThemePair, ThemePreference};
use rouge::core::appearance;
use rouge::persist::Storage;
use rouge::reactive::spawn;

pub fn name(id: &str) -> String {
    ReviewTheme::catalog().into_iter().find(|theme| theme.id == id).map_or_else(|| id.to_owned(), |theme| theme.name)
}

/// The theme a preference chooses for one appearance, or the default if there is no such theme.
pub fn chosen(preference: &ThemePreference, slot: Appearance) -> ReviewTheme {
    let chosen = find(preference.pair.id(slot), slot);
    chosen.or_else(|| find(ThemePair::default().id(slot), slot)).unwrap_or_default()
}

/// Shows what a preference chooses while the system looks as it does now.
pub fn apply(preference: &ThemePreference, active: ActiveReviewTheme) {
    active.set(chosen(preference, preference.appearance(appearance().get())));
}

/// Reads a saved preference, replacing any theme it names that does not exist.
pub async fn load(storage: &dyn Storage, key: &str) -> ThemePreference {
    let saved = storage.read(key).await;
    let mut preference: ThemePreference = saved.and_then(|json| serde_json::from_str(&json).ok()).unwrap_or_default();
    for slot in [Appearance::Light, Appearance::Dark] {
        if find(preference.pair.id(slot), slot).is_none() {
            preference.pair.set(slot, ThemePair::default().id(slot));
        }
    }
    preference
}

pub fn save(storage: &dyn Storage, key: &str, preference: &ThemePreference) {
    if let Ok(json) = serde_json::to_string(preference) {
        drop(spawn(storage.write(key, json)));
    }
}

fn find(id: &str, slot: Appearance) -> Option<ReviewTheme> {
    ReviewTheme::builtin(id).ok().filter(|theme| theme.appearance() == slot)
}
