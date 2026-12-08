use crate::agents::AgentConfig;
use crate::app::chord;
use crate::preferences::DesktopSettings;
use crate::remotes::RemoteSpec;
use crate::ui::tokens::Space;
use crate::ui::{
    ActiveReviewTheme, ButtonVariant, Material, MaterialExt, NoticeTone, UiStyles, backdrop, button, code_editor,
    muted_text, notification,
};
use foxfire_core::settings::{ReplaceError, SettingsFile};
use rouge::core::access::Role;
use rouge::core::editor::{Document, EditError, Editor, ReplicaId, Selection, ViewId};
use rouge::core::{AnyView, Styled, View, div, dynamic, px, text, view, window_focused, window_size};
use rouge::reactive::{Callback, Memo, Signal, Stored, effect, memo, signal, stored, untrack};
use rouge::syntax::{DocumentHighlights, analyze};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Clone, Copy)]
pub(crate) struct EditorActions {
    pub saved: Callback,
    pub open_elsewhere: Callback,
    pub close: Callback,
}

pub(crate) fn settings_editor(file: SettingsFile, actions: EditorActions) -> AnyView {
    let path = file.path().display().to_string();
    let close = actions.close;
    match SettingsEditor::open(file, actions) {
        Ok(editor) => panel(path, move || editor.dismiss(), move || editor.view()),
        Err(problem) => {
            let body = move || {
                view! {
                    <div flex col gap=Space::X2>
                        {notification(problem.clone(), NoticeTone::Error, None).test_id("settings-file-problem")}
                        <button test_id="settings-file-cancel" label="Close" variant=ButtonVariant::Secondary flex_none
                                self_end on_click={move || close.call()}/>
                    </div>
                }
                .into_any()
            };
            panel(path, move || close.call(), body)
        }
    }
}

fn panel(path: String, dismiss: impl Fn() + 'static, body: impl Fn() -> AnyView + 'static) -> AnyView {
    let size = window_size();
    let width = move || px((size.get().width - 2.0 * WINDOW_MARGIN).max(0.0));
    let height = move || px((size.get().height - 2.0 * WINDOW_MARGIN).max(0.0));
    let content = move || {
        view! {
            <div test_id="settings-editor" role=Role::Dialog access_label=TITLE flex col gap=Space::X2 p=Space::X4
                 w=width h=height overflow_hidden material=Material::Surface>
                <text heading primary>{TITLE}</text>
                <muted_text>{path.clone()}</muted_text>
                {body()}
            </div>
        }
    };
    backdrop(|| true, content).test_id("settings-editor-backdrop").on_dismiss(dismiss).into_any()
}

#[derive(Clone, Copy)]
struct SettingsEditor {
    file: Stored<SettingsFile>,
    editor: Signal<Editor>,
    view: ViewId,
    text: Memo<String>,
    opened: Signal<String>,
    notice: Signal<Option<Notice>>,
    saved: Callback,
    open_elsewhere: Callback,
    close: Callback,
}

#[derive(Clone, PartialEq)]
enum Notice {
    Problem(String),
    Unsaved,
}

impl SettingsEditor {
    fn open(file: SettingsFile, actions: EditorActions) -> Result<Self, String> {
        let opened = file.text().map_err(|error| error.to_string())?;
        let mut model = Editor::new(Document::source(ReplicaId::new(1), &opened));
        let view = model.attach(Selection::caret(0)).map_err(|error| error.to_string())?;
        let editor = signal(model);
        let text = memo(move || editor.with(|model| model.document().text().to_string()));
        let EditorActions { saved, open_elsewhere, close } = actions;
        let editor = Self {
            file: stored(file),
            editor,
            view,
            text,
            opened: signal(opened),
            notice: signal(None),
            saved,
            open_elsewhere,
            close,
        };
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
        let invalid = memo(move || self.text.with(|text| check(text).err().map(|error| error.to_string())));
        let notice = memo(move || self.notice.get());
        let save = chord(SAVE_KEYS);
        view! {
            <div flex col flex_1 min_h=0.0 gap=Space::X2>
                <code_editor binding={(self.editor, self.view)} test_id="settings-json" tab_size=2
                             highlights={highlights} syntax={theme.select(|theme| theme.syntax.clone())}
                             flex_1 min_h=0.0/>
                <dynamic>{invalid.get().map(|problem| view! {
                    <text small muted test_id="settings-file-invalid">{problem}</text>
                })}</dynamic>
                <dynamic>{notice.get().map(|notice| match notice {
                    Notice::Problem(problem) => notification(problem, NoticeTone::Error, None)
                        .test_id("settings-file-problem"),
                    Notice::Unsaved => notification(UNSAVED.to_owned(), NoticeTone::Warning, None)
                        .test_id("settings-file-unsaved"),
                })}</dynamic>
                <div flex gap=Space::X2>
                    <button test_id="settings-file-open-elsewhere" label="Open in Another App"
                            variant=ButtonVariant::Ghost on_click={move || self.open_elsewhere.call()}/>
                    <div flex_1/>
                    <button test_id="settings-file-cancel" label="Cancel" variant=ButtonVariant::Secondary
                            on_click={move || self.close.call()}/>
                    <button test_id="settings-file-save" label="Save" disabled={move || invalid.with(Option::is_some)}
                            on_click={move || self.save()}/>
                </div>
            </div>
        }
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
        if check(&text).is_err() {
            return;
        }
        let replaced = self.opened.with_untracked(|opened| self.file.with(|file| file.replace(&text, opened)));
        match replaced {
            Ok(()) => {
                self.saved.call();
                self.close.call();
            }
            Err(ReplaceError::Changed { current, .. }) => {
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
            self.close.call();
        }
    }

    fn is_edited(self) -> bool {
        self.text.with_untracked(|text| self.opened.with_untracked(|opened| text != opened))
    }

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
                let Ok(current) = self.file.with(SettingsFile::text) else { return };
                if self.opened.with_untracked(|opened| opened != &current) {
                    if let Err(error) = self.replace(&current) {
                        tracing::warn!(%error, "could not show the settings file's new text");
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

#[derive(Deserialize)]
struct Sections {
    #[serde(default, rename = "desktop")]
    _desktop: DesktopSettings,
    #[serde(default, rename = "agents")]
    _agents: BTreeMap<String, AgentConfig>,
    #[serde(default, rename = "remotes")]
    _remotes: Vec<RemoteSpec>,
}

fn check(text: &str) -> Result<(), serde_json::Error> {
    serde_json::from_str::<Sections>(text).map(drop)
}

const TITLE: &str = "settings.json";
const UNSAVED: &str = "You have unsaved changes. Save them, or press Esc again to discard them.";
const CHANGED: &str = "settings.json changed on disk since you opened it. Save again to replace it.";
const SAVE_KEYS: &str = "secondary-s";
const WINDOW_MARGIN: f32 = 32.0;
