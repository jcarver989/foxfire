use crate::threads::Thread;
use crate::ui::{PickerItem, SearchPickerEvent, SearchPickerHandle, search_modal};
use clankerdiff_core::RepoPath;
use rouge::core::View;
use rouge::reactive::{Callback, signal, watch};

pub(crate) fn file_picker(thread: Thread, on_picked: impl Fn(Option<RepoPath>) + 'static) -> impl View {
    let on_picked = Callback::from(on_picked);
    let handle = SearchPickerHandle::new(Vec::new(), move |event| match event {
        SearchPickerEvent::Chose(index) => {
            let path = thread.listed_files().ok().and_then(|files| files.paths.get(index).cloned());
            if path.is_some() {
                on_picked.call(path);
            }
        }
        SearchPickerEvent::Dismissed => on_picked.call(None),
        SearchPickerEvent::Query(_) | SearchPickerEvent::Highlighted(_) => {}
    })
    .max_matches(MAX_MATCHES);
    let status = signal(None);
    watch(
        move || thread.listed_files(),
        move |listing, _| {
            let items = listing.as_ref().map_or_default(|files| files.paths.iter().map(item).collect());
            status.set(listing.as_ref().err().cloned());
            handle.set_items(items);
        },
    );
    let dismiss = move || on_picked.call(None);
    search_modal("file-picker", handle, "Search files…", "No matching files", status, dismiss)
}

const MAX_MATCHES: usize = 50;

fn item(path: &RepoPath) -> PickerItem {
    let item = PickerItem::new(format!("file-picker-{path}"), path.file_name().to_owned());
    match path.directory() {
        Some(directory) => item.detail(directory.to_owned()),
        None => item,
    }
}
