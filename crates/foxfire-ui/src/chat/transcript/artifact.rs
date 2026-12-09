use super::Transcript;
use super::annotation::{Annotations, theme_css};
use crate::chat::composer::CommentDrafts;
use crate::thread::Thread;
use crate::ui::{IconName, UiStyles, web_card};
use foxfire_acp::artifact::{Artifact, ArtifactContent, ArtifactKind, ArtifactSet, ArtifactSlot};
use foxfire_acp::conversation::{ConversationContent, ConversationItem};
use rouge::core::{AnyView, Styled, View, div, dynamic, switch, text, view};
use rouge::reactive::{Memo, Scope, Stored, memo, stored, untrack};
use rouge::webview::WebContent;
use rouge_widgets::{Artboard, Chromed, board};
use std::collections::HashMap;

#[derive(Clone, Copy)]
pub(super) struct ArtifactPages {
    pages: Stored<HashMap<ArtifactSlot, Annotations>>,
    theme: Memo<String>,
}

impl Transcript {
    pub(super) fn artifact(self, index: usize) -> AnyView {
        let thread = self.thread;
        let revision = memo(move || {
            thread.with_core(|core| core.conversation().items().get(index).map(ConversationItem::revision)).flatten()
        });
        let set = memo(move || {
            revision.get();
            untrack(|| {
                thread
                    .with_core(|core| match core.conversation().items().get(index)?.content() {
                        ConversationContent::Artifact(set) => Some(set.clone()),
                        _ => None,
                    })
                    .flatten()
            })
        });
        let obscured = move || self.preview.with(Option::is_some) || self.full_diff.with(Option::is_some);
        switch(
            move || (set.with(|s| s.as_ref().is_some_and(|s| !s.related.is_empty())), obscured()),
            move |(multiple, obscured)| match (multiple, obscured) {
                (true, false) => self.artifact_board(index, set),
                (true, true) => {
                    dynamic(move || set.get().map(|s| text(format!("{} variations", s.related.len() + 1)).small()))
                        .into_any()
                }
                (false, _) => dynamic(move || {
                    let artifact = set.get()?.first;
                    let tag = format!("v{}", artifact.version);
                    let icon = match artifact.kind {
                        ArtifactKind::Html if !obscured => IconName::FileText,
                        ArtifactKind::Image(_) if !obscured => IconName::Image,
                        _ => return Some(text(format!("{} ({tag})", artifact.name)).small().into_any()),
                    };
                    let annotations = self.pages.show(&artifact, thread, self.composer.drafts(), self.scope);
                    Some(
                        web_card(annotations.page, artifact.name)
                            .icon(icon)
                            .tag(tag)
                            .track_focus(annotations.focus)
                            .awake(annotations.annotating)
                            .action(move || annotations.actions(index))
                            .footer(move || annotations.footer(index))
                            .bottom_dock(self.dock)
                            .test_id(format!("artifact-{index}"))
                            .into_any(),
                    )
                })
                .into_any(),
            },
        )
        .into_any()
    }

    fn artifact_board(self, index: usize, set: Memo<Option<ArtifactSet>>) -> AnyView {
        let drafts = self.composer.drafts();
        let cards = move || {
            set.get().map_or_default(|s| {
                s.members()
                    .map(|a| {
                        let ann = untrack(|| self.pages.show(a, self.thread, drafts, self.scope));
                        Artboard::new(a.slot.as_str(), format!("{} · v{}", a.title, a.version), ann.page)
                            .track_focus(ann.focus)
                            .awake(ann.annotating)
                    })
                    .collect()
            })
        };
        let controls = dynamic(move || {
            let set = set.get()?;
            let member = drafts
                .selected
                .with(|selected| set.members().find(|a| selected.as_ref() == Some(&a.slot)))
                .unwrap_or(&set.first);
            let ann = untrack(|| self.pages.show(member, self.thread, drafts, self.scope));
            Some(view! {
                <div flex col>
                    <div flex items_center><text small>{member.title.clone()}</text>{ann.actions(index)}</div>
                    {ann.footer(index)}
                </div>
            })
        });
        let name = untrack(|| set.get()).map_or_default(|s| s.first.name);
        view! {
            <div flex col w_full test_id={format!("artifact-{index}")}>
                <board artboards=cards name h=420.0 w_full test_id={format!("artifact-{index}-board")}/>
                {controls}
            </div>
        }
        .into_any()
    }
}

impl ArtifactPages {
    pub(super) fn new() -> Self {
        Self { pages: stored(HashMap::new()), theme: memo(theme_css) }
    }

    pub(super) fn show(self, artifact: &Artifact, thread: Thread, drafts: CommentDrafts, parent: Scope) -> Annotations {
        if let Some(page) = self.pages.with(|pages| pages.get(&artifact.slot).copied()) {
            page.update(artifact);
            return page;
        }
        let scope = parent.child();
        let ann = scope.run(|| Annotations::open(thread, drafts, artifact, self.theme, scope));
        self.pages.update(|pages| pages.insert(artifact.slot.clone(), ann));
        ann
    }

    pub(super) fn open(self, slot: &ArtifactSlot, number: u32) {
        if let Some(page) = self.pages.with(|pages| pages.get(slot).copied()) {
            page.open_pin(number);
        }
    }

    pub(super) fn loaded(self, content: &ArtifactContent) {
        let web = match content {
            ArtifactContent::Html(html) => WebContent::html(html),
            ArtifactContent::Image(..) => WebContent::html(format!(
                r#"<body style="margin:0"><img src="{}" style="display:block;max-width:100%"></body>"#,
                content.data_url()
            )),
            _ => return,
        };
        let id = content.id();
        let pages: Vec<_> = self
            .pages
            .with(|pages| pages.values().filter(|shown| shown.showing.get() == id).map(|shown| shown.page).collect());
        for page in pages {
            page.load(web.clone());
        }
    }

    pub(super) fn clear(self) {
        self.pages.update(|pages| pages.drain().for_each(|(_, shown)| shown.scope.dispose()));
    }
}
