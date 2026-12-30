pub use foxfire_shell::ui::*;
pub use foxfire_ui::ui::*;

use crate::ui::tokens::{MODAL_WIDTH, PICKER_LIST_HEIGHT};
use rouge::core::{Styled, View, px, view};
use rouge::reactive::Signal;

pub(crate) fn search_modal(
    id: &'static str,
    handle: SearchPickerHandle,
    searchable: &'static str,
    empty: &'static str,
    status: Signal<Option<String>>,
    on_dismiss: impl Fn() + 'static,
) -> impl View {
    let picker = move || {
        view! {
            <search_picker test_id=id handle material={Material::SeaGlass} searchable=searchable empty=empty
                           footer={key_hints([("↑↓", "Move"), ("↵", "Open"), ("Esc", "Close")])}
                           w={px(MODAL_WIDTH)} h={px(PICKER_LIST_HEIGHT)} status=status/>
        }
    };
    backdrop(|| true, picker).test_id(format!("{id}-backdrop")).align_top().on_dismiss(on_dismiss)
}
