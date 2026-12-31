use crate::app::{
    NewCloudThread, NewThread, OpenFile, OpenSettings, OpenThreadSwitcher, SETTINGS_KEYS, SWITCHER_KEYS,
    SelectNextThread, SelectPreviousThread, ShowChat, ShowFiles, TOGGLE_SIDEBAR_KEYS, ToggleSidebar, chord,
};
use crate::branding::APP_NAME;
use crate::ui::SizeAction;
use rouge::core::{Menu, MenuItem};

/// The menu bar, whose shortcuts are the app's only bindings for most of its actions.
#[must_use]
pub fn all() -> Vec<Menu> {
    let view = Menu::new(
        "View",
        vec![
            MenuItem::action("Toggle Sidebar", ToggleSidebar).shortcut(chord(TOGGLE_SIDEBAR_KEYS)),
            MenuItem::Separator,
            MenuItem::action("Bigger", SizeAction::Increase),
            MenuItem::action("Smaller", SizeAction::Decrease),
            MenuItem::action("Actual Size", SizeAction::Reset),
        ],
    );
    let threads = Menu::new(
        "Threads",
        vec![
            MenuItem::action("New Thread", NewThread).shortcut(chord("secondary-n")),
            MenuItem::action("New Cloud Thread", NewCloudThread).shortcut(chord("secondary-alt-n")),
            MenuItem::action("Switch Thread…", OpenThreadSwitcher).shortcut(chord(SWITCHER_KEYS)),
            MenuItem::Separator,
            MenuItem::action("Next Thread", SelectNextThread).shortcut(chord("secondary-]")),
            MenuItem::action("Previous Thread", SelectPreviousThread).shortcut(chord("secondary-[")),
            MenuItem::Separator,
            MenuItem::action("Show Chat", ShowChat).shortcut(chord("secondary-1")),
            MenuItem::action("Show Files", ShowFiles).shortcut(chord("secondary-2")),
            MenuItem::action("Open File…", OpenFile).shortcut(chord("secondary-p")),
        ],
    );
    let app = vec![MenuItem::action("Settings…", OpenSettings).shortcut(chord(SETTINGS_KEYS))];
    vec![Menu::app(APP_NAME, app), view, threads]
}
