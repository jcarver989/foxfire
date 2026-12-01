use crate::preferences::Preferences;
use crate::ui::{AppearanceField, InterfaceSize, SettingsField, SettingsModel, ThemeSet};
use foxfire_shell::ui::settings as settings_view;
use rouge::core::View;
use rouge::reactive::{Callback, memo};

pub(crate) fn settings(
    preferences: Preferences,
    edit_file: Option<Callback>,
    on_close: impl Fn() + 'static,
) -> impl View {
    let theme = SettingsField::new(memo(move || preferences.with(|settings| settings.theme.clone())), move |theme| {
        preferences.update(|settings| settings.theme = theme);
    });
    let model = SettingsModel {
        appearance: AppearanceField::new(ThemeSet::default(), theme),
        reduced_motion: Some(SettingsField::new(
            memo(move || preferences.with(|settings| settings.reduced_motion)),
            move |reduced| preferences.update(|settings| settings.reduced_motion = reduced),
        )),
        interface_size: Some(InterfaceSize::current()),
        display_name: Some(SettingsField::new(
            memo(move || preferences.with(|settings| settings.display_name.clone())),
            move |name: String| {
                preferences.update(|settings| name.trim().clone_into(&mut settings.display_name));
            },
        )),
        edit_file,
    };
    settings_view(model, on_close)
}
