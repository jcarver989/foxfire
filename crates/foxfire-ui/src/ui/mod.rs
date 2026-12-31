mod activity;
mod cells;
mod components;
mod foxfire;
mod kindling;
mod settings;
mod shell;
mod side_panel;
pub mod themes;
pub mod tokens;

pub use activity::{ActivityMotion, ActivityState, activity, may_animate};
pub use cells::cells;
pub use components::{
    StyledExt, chord, dispatch, hint, icon_slot, picker_closed, popping, presence, scroll_edge, selection,
    thread_header,
};
#[cfg(any(test, feature = "testing"))]
pub use kindling::KINDLED_AFTER;
pub use kindling::kindling;
pub use settings::{SettingsField, SettingsModel, settings, settings_button};
pub use shell::{
    TOGGLE_SIDEBAR_KEYS, ThreadShell, ToggleSidebar, cloud_section, sidebar_group, sidebar_thread_row, tagged,
    thread_status_icon,
};
pub use side_panel::{MIN_MAIN_WIDTH, PanelWidth};

pub use foxfire_review_rouge::theme::{ActiveReviewTheme, ThemePickerEvent, theme_picker};
pub use foxfire_review_ui::{ThemeChoice, ThemePair, ThemePreference};
pub use rouge::core::{Theme, appearance};
pub use rouge_widgets::*;

use rouge::reactive::{Scope, Task, spawn};
use std::future::Future;

pub fn spawn_in<T: 'static>(scope: Scope, future: impl Future<Output = T> + 'static) -> Task<T> {
    scope.run(|| spawn(future))
}
