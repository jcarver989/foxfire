use crate::chat::composer::CommentDrafts;
use crate::thread::Thread;
use crate::ui::spawn_in;
use crate::ui::tokens::Space;
use crate::ui::{ControlSize, IconName, UiStyles, button, chip, icon_button, segment, segmented_control};
use foxfire_acp::artifact::comment::{Anchor, ArtifactComment};
use foxfire_acp::artifact::{Artifact, ArtifactId};
use rouge::core::{Color, FocusHandle, Role, Styled, Theme, View, div, dynamic, focus_handle, show, text, view};
use rouge::reactive::{Memo, Scope, Signal, Stored, effect, memo, signal, stored, untrack};
use rouge::webview::{WebContent, WebPage, WebViewOptions};
use rouge_widgets::tokens::MotionScale;
use rouge_widgets::{Materials, Slotted, UiStyle};
use serde::Deserialize;
use serde_json::json;
use std::fmt::Write;

/// What the person says about an artifact's page, drawn on the page and kept in the composer
/// until it is sent.
#[derive(Clone, Copy)]
pub(super) struct Annotations {
    pub(super) page: WebPage,
    thread: Thread,
    drafts: CommentDrafts,
    artifact: Signal<Artifact>,
    viewing: Signal<Option<u32>>,
    pub(super) annotating: Memo<bool>,
    pub(super) showing: Stored<ArtifactId>,
    counts: Signal<[usize; FILTERS.len()]>,
    filter: Signal<Option<&'static str>>,
    theme: Memo<String>,
    pub(super) focus: FocusHandle,
    pub(super) scope: Scope,
}

const FILTERS: [(&str, &str); 4] =
    [("addressed", "addressed"), ("question", "needs you"), ("outdated", "outdated"), ("sent", "waiting")];

#[derive(Deserialize)]
#[serde(tag = "foxfire", rename_all = "camelCase")]
enum Heard {
    Ready,
    Annotating { on: bool },
    Comment { anchor: Anchor, note: String },
    Edit { number: u32, note: String },
    Remove { number: u32 },
    Reply { number: u32, note: String },
    Resolve { number: u32, resolved: bool },
    Hover { number: Option<u32> },
    Counts { counts: [usize; FILTERS.len()] },
}

impl Annotations {
    pub(super) fn open(
        thread: Thread,
        drafts: CommentDrafts,
        artifact: &Artifact,
        theme: Memo<String>,
        scope: Scope,
    ) -> Self {
        let page = WebViewOptions::default().content_script(ANNOTATOR).open(WebContent::html(String::new()));
        drafts.commentable.set_if_changed(page.has_content_script());
        let slot = artifact.slot.clone();
        let annotating = memo({
            let slot = slot.clone();
            move || drafts.annotating.with(|on| on.as_ref() == Some(&slot))
        });
        let this = Self {
            page,
            thread,
            drafts,
            artifact: signal(artifact.clone()),
            viewing: signal(None),
            annotating,
            showing: stored(artifact.id),
            counts: signal([0; FILTERS.len()]),
            filter: signal(None),
            theme,
            focus: focus_handle(),
            scope,
        };
        effect(move || {
            if this.focus.is_focused() {
                drafts.selected.set_if_changed(Some(slot.clone()));
            }
        });
        page.on_script_message(move |message: String| untrack(|| this.hear(&message)));
        let told = memo(move || this.told());
        effect(move || this.post(told.get()));
        effect(move || this.post(json!({ "foxfire": "theme", "css": theme.get() }).to_string()));
        // Comments go on the newest version, so turning them on elsewhere brings it back.
        effect(move || {
            if this.annotating.get() && this.viewing.get().is_some() {
                untrack(|| this.view(this.artifact.with_untracked(|a| a.version)));
            }
        });
        this.load(artifact.id);
        this
    }

    fn post(self, message: String) {
        if self.page.has_content_script() {
            self.page.post_to_script(message);
        }
    }

    fn load(self, id: ArtifactId) {
        self.showing.set(id);
        spawn_in(self.scope, async move { self.thread.load_artifact(id) });
    }

    fn annotate(self, on: bool) {
        let slot = self.artifact.with_untracked(|a| a.slot.clone());
        if on {
            self.drafts.annotating.set(Some(slot));
        } else if self.drafts.annotating.with_untracked(|cur| cur.as_ref() == Some(&slot)) {
            self.drafts.annotating.set(None);
        }
    }

    pub(super) fn update(self, artifact: &Artifact) {
        let newer = self.artifact.with_untracked(|a| a.version) != artifact.version;
        self.artifact.set_if_changed(artifact.clone());
        if newer {
            self.viewing.set(None);
            self.load(artifact.id);
        }
    }

    pub(super) fn open_pin(self, number: u32) {
        self.post(json!({ "foxfire": "open", "number": number }).to_string());
    }

    pub(super) fn actions(self, index: usize) -> impl View {
        let versions = dynamic(move || {
            let count = self.artifact.with(|a| a.versions.len());
            (count > 1).then(|| {
                let segments = (1..=count).map(|v| {
                    let version = u32::try_from(v).unwrap_or(u32::MAX);
                    segment(format!("v{version}"))
                        .test_id(format!("artifact-{index}-v{version}"))
                        .selected(move || self.viewed() == version)
                        .on_click(move || self.view(version))
                });
                segmented_control().test_id(format!("artifact-{index}-versions")).children(segments)
            })
        });
        let toggle = view! {
            <show when={move || self.page.has_content_script()}>
                <icon_button test_id={format!("artifact-{index}-comment")} icon=IconName::MessageSquareText
                             label="Comment on the page" selected={move || self.annotating.get()}
                             disabled={move || self.viewing.get().is_some()}
                             on_click={move || self.annotate(!untrack(|| self.annotating.get()))}/>
            </show>
        };
        vec![versions.into_any(), toggle.into_any()]
    }

    pub(super) fn footer(self, index: usize) -> impl View {
        let hint = move || match (self.viewing.get(), self.annotating.get()) {
            (Some(version), _) => format!("Viewing v{version}, as it was commented on"),
            (None, true) => "Click to comment. On a picture, drag for a region. ⌥ picks the exact element".to_owned(),
            (None, false) => "Click to interact".to_owned(),
        };
        let chips = move || {
            self.counts
                .get()
                .into_iter()
                .zip(FILTERS)
                .filter(|(count, _)| *count > 0)
                .map(|(count, (kind, label))| {
                    chip(label.to_owned())
                        .count(count)
                        .selected(move || self.filter.get() == Some(kind))
                        .on_click(move || self.filter.update(|on| *on = (*on != Some(kind)).then_some(kind)))
                        .test_id(format!("artifact-{index}-{label}"))
                })
                .collect::<Vec<_>>()
        };
        view! {
            <div flex items_center gap=Space::X2 min_w=0.0 w_full>
                <div flex_1 min_w=0.0><text small muted truncate>{hint}</text></div>
                <dynamic>{view! { <div flex items_center gap=Space::X1>{..chips()}</div> }}</dynamic>
                <show when={move || self.viewing.get().is_some()}>
                    <button test_id={format!("artifact-{index}-latest")} label="Back to the newest"
                            control_size=ControlSize::Small
                            on_click={move || self.view(self.artifact.with_untracked(|a| a.version))}/>
                </show>
            </div>
        }
    }

    fn view(self, version: u32) {
        let (latest, id) = self.artifact.with_untracked(|a| {
            (
                a.version,
                usize::try_from(version).ok().and_then(|v| v.checked_sub(1)).and_then(|i| a.versions.get(i).copied()),
            )
        });
        let Some(id) = id else { return };
        self.viewing.set((version != latest).then_some(version));
        if version != latest {
            self.annotate(false);
        }
        if self.showing.get() != id {
            self.load(id);
        }
    }

    fn viewed(self) -> u32 {
        self.viewing.get().unwrap_or_else(|| self.artifact.with(|a| a.version))
    }

    fn stage(self, number: u32, anchor: Anchor, note: String, follow_up: bool) {
        let comment = self.artifact.with_untracked(|a| ArtifactComment {
            number,
            slot: a.slot.clone(),
            name: a.name.clone(),
            version: a.version,
            anchor,
            note,
            follow_up,
        });
        self.drafts.stage(comment);
    }

    fn hear(self, message: &str) {
        let Ok(heard) = serde_json::from_str::<Heard>(message) else { return };
        let latest = self.viewing.get_untracked().is_none();
        match heard {
            Heard::Ready => {
                self.post(json!({ "foxfire": "theme", "css": self.theme.get_untracked() }).to_string());
                self.post(self.told());
            }
            Heard::Annotating { on } => self.annotate(on && latest),
            Heard::Comment { anchor, note } if latest => self.stage(0, anchor, note, false),
            Heard::Comment { .. } => {}
            Heard::Edit { number, note } => self.drafts.edit(number, note),
            Heard::Remove { number } => self.drafts.remove(number),
            Heard::Reply { number, note } => {
                if let Some(anchor) = self
                    .artifact
                    .with_untracked(|a| a.comments.iter().find(|t| t.number == number).map(|t| t.anchor.clone()))
                {
                    self.stage(number, anchor, note, true);
                }
            }
            Heard::Resolve { number, resolved } => self.thread.update_core(|c| {
                c.resolve_comment(foxfire_acp::artifact::comment::ResolveCommentParams {
                    session_id: c.session_id().clone(),
                    number,
                    resolved,
                });
            }),
            Heard::Hover { number } => {
                self.drafts.hovered.set_if_changed(number);
            }
            Heard::Counts { counts } => {
                self.counts.set_if_changed(counts);
            }
        }
    }

    fn told(self) -> String {
        self.artifact.with(|a| {
            let drafts: Vec<_> = self.drafts.staged().into_iter().filter(|c| c.slot == a.slot).collect();
            json!({
                "foxfire": "sync", "annotating": self.annotating.get() && self.viewing.get().is_none(),
                "version": self.viewed(), "latest": a.version, "threads": a.comments,
                "drafts": drafts, "hovered": self.drafts.hovered.get(), "filter": self.filter.get(),
            })
            .to_string()
        })
    }
}

pub(super) fn theme_css() -> String {
    let (theme, style) = (Theme::current(), UiStyle::current());
    let hex = |c: Color| {
        let [r, g, b, a] = c.to_rgba8();
        format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
    };
    let canvas = theme.color(Role::Canvas).get().to_rgba8();
    let dark = canvas[..3].iter().map(|&c| u32::from(c)).sum::<u32>() < 3 * 128;
    let mut css = format!("color-scheme:{};", if dark { "dark" } else { "light" });
    for (name, role) in [
        ("accent", Role::Accent),
        ("accent-foreground", Role::AccentForeground),
        ("text", Role::Text),
        ("text-secondary", Role::TextSecondary),
        ("text-muted", Role::TextMuted),
        ("elevated", Role::Elevated),
        ("border", Role::Border),
        ("positive", Role::Positive),
        ("info", Role::Info),
        ("destructive", Role::Destructive),
    ] {
        let _ = write!(css, "--rouge-{name}:{};", hex(theme.color(role).get()));
    }
    let tint = if matches!(style.materials, Materials::Water) { 0.5 } else { 1.0 };
    let _ = write!(
        css,
        "--rouge-glass-tint:{};--rouge-font:\"{}\",system-ui,sans-serif;--rouge-font-code:\"{}\",ui-monospace,monospace;--rouge-radius-floating:{}px;{}",
        hex(theme.color(Role::Elevated).get().with_alpha(tint)),
        style.fonts.ui,
        style.fonts.code,
        style.radii.panel,
        if MotionScale::current() == MotionScale::None { "--rouge-pace-enter-duration:0s;" } else { "" },
    );
    css
}

const ANNOTATOR: &str = include_str!("annotator.js");
