use crate::registry::Registry;
use crate::ui::{AppearanceField, InterfaceSize, SettingsField, SettingsModel, ThemeSet};
use foxfire_shell::ui::settings as settings_view;
use rouge::core::View;
use rouge::reactive::{Callback, memo};

pub(crate) fn settings(registry: Registry, edit_remotes: Option<Callback>, on_close: impl Fn() + 'static) -> impl View {
    let theme = SettingsField::new(memo(move || registry.with(|state| state.theme.clone())), move |theme| {
        registry.update(|state| state.theme = theme);
    });
    let model = SettingsModel {
        appearance: AppearanceField::new(ThemeSet::default(), theme),
        reduced_motion: Some(SettingsField::new(
            memo(move || registry.with(|state| state.reduced_motion)),
            move |reduced| registry.update(|state| state.reduced_motion = reduced),
        )),
        interface_size: Some(InterfaceSize::current()),
        display_name: Some(SettingsField::new(
            memo(move || registry.with(|state| state.display_name.clone())),
            move |name: String| {
                registry.update(|state| name.trim().clone_into(&mut state.display_name));
            },
        )),
        edit_remotes,
    };
    settings_view(model, on_close)
}
