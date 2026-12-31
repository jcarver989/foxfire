use crate::ReviewHandle;
use clankerdiff_core::{BaseOption, BaseSelection, DiffReviewCommand, InteractionPhase, base_options};
use rouge_core::{Styled, Theme, view};
use rouge_reactive::{Stored, stored};
use rouge_widgets::{PickerItem, PickerMarker, SearchPicker, SearchPickerEvent, SearchPickerHandle, search_picker};

pub(crate) fn base_picker(
    handle: &ReviewHandle,
    active: Stored<Option<SearchPickerHandle>>,
) -> (SearchPickerHandle, SearchPicker) {
    let handle = *handle;
    let stack = handle.with(|state| state.session().commits().cloned()).unwrap_or_default();
    let initial = base_options(&stack, "");
    let current = initial.iter().position(|option| option.current).unwrap_or(0);
    let choices = stored(Vec::new());
    let picker = SearchPickerHandle::new(items(initial, choices), move |event| match event {
        SearchPickerEvent::Query(query) => {
            if let Some(picker) = active.get() {
                picker.set_items(items(base_options(&stack, &query), choices));
            }
        }
        SearchPickerEvent::Chose(index) => {
            if let Some(base) = choices.with(|rows| rows.get(index).cloned()) {
                handle.handle_command(DiffReviewCommand::SetBase(base));
            }
        }
        SearchPickerEvent::Dismissed => handle.dismiss_picker(InteractionPhase::BasePicker),
        SearchPickerEvent::Highlighted(_) => (),
    })
    .unfiltered()
    .highlighted(current);
    let bases = view! {
        <search_picker test_id="base-picker" handle=picker searchable="Search branches, or type a ref…"
                       empty="No matching branches"/>
    };
    (picker, bases)
}

fn items(options: Vec<BaseOption>, choices: Stored<Vec<BaseSelection>>) -> Vec<PickerItem> {
    let warning = Theme::current().get().warning;
    let (items, bases) = options
        .into_iter()
        .enumerate()
        .map(|(index, row)| {
            let item =
                PickerItem::new(format!("base-option-{index}"), row.name()).detail(row.detail).checked(row.current);
            (if row.stale { item.marker(PickerMarker::Dot(warning)) } else { item }, row.selection)
        })
        .unzip();
    choices.set(bases);
    items
}
