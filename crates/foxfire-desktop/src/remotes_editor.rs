use crate::app::chord;
use crate::remotes::{Fleet, RemotesFileError, parse};
use crate::ui::tokens::{Space, UNIT};
use crate::ui::{
    ActiveReviewTheme, ButtonVariant, ModalSize, NoticeTone, UiStyles, button, code_editor, modal, notification,
};
use rouge::core::editor::{Document, EditError, Editor, ReplicaId, Selection, ViewId};
use rouge::core::{AnyView, Styled, View, div, dynamic, px, text, view, window_focused};
use rouge::reactive::{Callback, Memo, Signal, effect, memo, signal, untrack};
use rouge::syntax::{DocumentHighlights, analyze};
use std::sync::Arc;

/// The dialog that edits the remotes file in place.
pub(crate) fn remotes_editor(fleet: Fleet, on_close: impl Fn() + 'static) -> AnyView {
    let on_close = Callback::from(on_close);
    let hint = fleet.file().map(|file| file.display().to_string());
    let panel = modal(TITLE.to_owned()).test_id("remotes-editor").modal_size(ModalSize::Wide);
    let panel = match hint {
        Some(hint) => panel.hint(hint),
        None => panel,
    };
    match RemotesEditor::open(fleet, on_close) {
        Ok(editor) => panel.on_dismiss(move || editor.dismiss()).child(editor.view()).into_any(),
        Err(problem) => panel
            .on_dismiss(on_close)
            .child(notification(problem, NoticeTone::Error, None).test_id("remotes-problem"))
            .child(view! {
                <button test_id="remotes-cancel" label="Close" variant=ButtonVariant::Secondary flex_none self_end
                        on_click={move || on_close.call()}/>
            })
            .into_any(),
    }
}

#[derive(Clone, Copy)]
struct RemotesEditor {
    fleet: Fleet,
    editor: Signal<Editor>,
    view: ViewId,
    text: Memo<String>,
    // The file's text when the edit started, or when its change on disk was last seen.
    opened: Signal<String>,
    notice: Signal<Option<Notice>>,
    on_close: Callback,
}

#[derive(Clone, PartialEq)]
enum Notice {
    Problem(String),
    Unsaved,
}

impl RemotesEditor {
    fn open(fleet: Fleet, on_close: Callback) -> Result<Self, String> {
        let opened = fleet.source().map_err(|error| error.to_string())?;
        let mut model = Editor::new(Document::source(ReplicaId::new(1), &opened));
        let view = model.attach(Selection::caret(0)).map_err(|error| error.to_string())?;
        let editor = signal(model);
        let text = memo(move || editor.with(|model| model.document().text().to_string()));
        let editor = Self { fleet, editor, view, text, opened: signal(opened), notice: signal(None), on_close };
        editor.follow_the_file();
        Ok(editor)
    }

    fn view(self) -> AnyView {
        let highlights = signal(Arc::<DocumentHighlights>::default());
        effect(move || {
            let syntax = self.text.with(|text| analyze("json", text));
            highlights.set(syntax.highlights);
        });
        let theme = ActiveReviewTheme::current().review_signal();
        let invalid = memo(move || self.text.with(|text| parse(text).err().map(|error| error.to_string())));
        let notice = memo(move || self.notice.get());
        let save = chord(SAVE_KEYS);
        view! {
            <div flex col gap=Space::X2>
                <code_editor binding={(self.editor, self.view)} test_id="remotes-json" tab_size=2
                             highlights={highlights} syntax={theme.select(|theme| theme.syntax.clone())}
                             h={px(EDITOR_HEIGHT)}/>
                <dynamic>{invalid.get().map(|problem| view! {
                    <text small muted test_id="remotes-invalid">{problem}</text>
                })}</dynamic>
                <dynamic>{notice.get().map(|notice| match notice {
                    Notice::Problem(problem) => notification(problem, NoticeTone::Error, None)
                        .test_id("remotes-problem"),
                    Notice::Unsaved => notification(UNSAVED.to_owned(), NoticeTone::Warning, None)
                        .test_id("remotes-unsaved"),
                })}</dynamic>
                <div flex justify_end gap=Space::X2>
                    <button test_id="remotes-cancel" label="Cancel" variant=ButtonVariant::Secondary
                            on_click={move || self.on_close.call()}/>
                    <button test_id="remotes-save" label="Save" disabled={move || invalid.with(Option::is_some)}
                            on_click={move || self.save()}/>
                </div>
            </div>
        }
        // The modal's backdrop swallows keys on their way up, so this cannot be a key binding.
        .on_key_down(move |event| {
            if save.matches(event) {
                event.stop_propagation();
                self.save();
            }
        })
        .into_any()
    }

    fn save(self) {
        let text = self.text.get_untracked();
        let saved = self.opened.with_untracked(|opened| self.fleet.save(&text, opened));
        match saved {
            Ok(()) => self.on_close.call(),
            Err(RemotesFileError::Changed { current, .. }) => {
                self.opened.set(current);
                self.notice.set(Some(Notice::Problem(CHANGED.to_owned())));
            }
            Err(error) => self.notice.set(Some(Notice::Problem(error.to_string()))),
        }
    }

    fn dismiss(self) {
        if self.is_edited() && self.notice.with_untracked(|notice| notice != &Some(Notice::Unsaved)) {
            self.notice.set(Some(Notice::Unsaved));
        } else {
            self.on_close.call();
        }
    }

    fn is_edited(self) -> bool {
        self.text.with_untracked(|text| self.opened.with_untracked(|opened| text != opened))
    }

    // Edits made elsewhere while the window was away show up here, unless they would clobber edits made here.
    fn follow_the_file(self) {
        let focused = window_focused();
        effect(move || {
            if !focused.get() {
                return;
            }
            untrack(|| {
                if self.is_edited() {
                    return;
                }
                let Ok(current) = self.fleet.source() else { return };
                if self.opened.with_untracked(|opened| opened != &current) {
                    if let Err(error) = self.replace(&current) {
                        tracing::warn!(%error, "could not show the remotes file's new text");
                        return;
                    }
                    self.opened.set(current);
                }
            });
        });
    }

    fn replace(self, text: &str) -> Result<(), EditError> {
        let view = self.view;
        self.editor
            .try_update(|model| {
                let end = model.document().text().len_bytes();
                let edited = model.edit(view, |edit| {
                    edit.replace(0..end, text)?;
                    edit.select(Selection::caret(0));
                    Ok(())
                });
                edited.map(drop)
            })
            .unwrap_or(Ok(()))
    }
}

const TITLE: &str = "Remote connections";
const UNSAVED: &str = "You have unsaved changes. Save them, or press Esc again to discard them.";
const CHANGED: &str = "remotes.json changed on disk since you opened it. Save again to replace it.";
const SAVE_KEYS: &str = "secondary-s";
const EDITOR_HEIGHT: f32 = 100.0 * UNIT;
