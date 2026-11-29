use crate::thread::Thread;
use crate::ui::tokens::{Radius, Space};
use crate::ui::{IconName, UiStyles, icon_button};
use agent_client_protocol::v2::schema::ContentBlock;
use foxfire_acp::artifact::ArtifactSlot;
use foxfire_acp::artifact::comment::{ArtifactComment, comment_number};
use foxfire_acp::conversation::{Conversation, ConversationContent};
use rouge::core::{AnyView, Cursor, Div, FocusHandle, Role, Styled, View, div, show, text, view};
use rouge::reactive::{Memo, Signal, batch, memo, signal};

/// Comments on artifacts waiting to be sent, each a chip above the composer's text.
#[derive(Clone, Copy)]
pub(crate) struct CommentDrafts {
    drafts: Signal<Vec<ArtifactComment>>,
    live: Memo<Vec<ArtifactComment>>,
    focus: FocusHandle,
    pub(crate) hovered: Signal<Option<u32>>,
    pub(crate) opened: Signal<Option<(ArtifactSlot, u32)>>,
    pub(crate) annotating: Signal<Option<ArtifactSlot>>,
    pub(crate) commentable: Signal<bool>,
    pub(crate) selected: Signal<Option<ArtifactSlot>>,
    pub(crate) newest: Memo<Option<ArtifactSlot>>,
}

pub(crate) type SentComment = (u32, ArtifactSlot, String, String);

impl CommentDrafts {
    pub(crate) fn new(thread: Thread, focus: FocusHandle) -> Self {
        let first = memo(move || thread.with_core(|core| core.conversation().next_comment()).unwrap_or(1));
        let selected: Signal<Option<ArtifactSlot>> = signal(None);
        let newest = memo(move || {
            let member = selected.get();
            thread
                .with_core(|core| {
                    core.conversation().items().iter().rev().find_map(|item| match item.content() {
                        ConversationContent::Artifact(set) => Some(
                            member
                                .as_ref()
                                .filter(|s| set.contains(s))
                                .cloned()
                                .unwrap_or_else(|| set.first.slot.clone()),
                        ),
                        _ => None,
                    })
                })
                .flatten()
        });
        let drafts = signal(Vec::<ArtifactComment>::new());
        let live = memo(move || {
            let mut next = first.get();
            drafts.with(|all| {
                all.iter()
                    .cloned()
                    .map(|mut c| {
                        if !c.follow_up {
                            c.number = next;
                            next += 1;
                        }
                        c
                    })
                    .collect()
            })
        });
        Self {
            drafts,
            live,
            focus,
            hovered: signal(None),
            opened: signal(None),
            annotating: signal(None),
            commentable: signal(false),
            selected,
            newest,
        }
    }

    pub(crate) fn comment_button(self) -> impl View {
        let toggle = move || {
            let on = self.annotating.with_untracked(Option::is_some);
            self.annotating.set(if on { None } else { self.newest.get_untracked() });
        };
        view! {
            <show when={move || self.commentable.get() && self.newest.with(Option::is_some)}>
                <icon_button test_id="composer-comment" icon=IconName::MessageSquareText label="Comment on the page"
                             selected={move || self.annotating.with(Option::is_some)} on_click=toggle/>
            </show>
        }
    }

    pub(crate) fn staged(self) -> Vec<ArtifactComment> {
        self.live.get()
    }

    pub(crate) fn is_empty(self) -> bool {
        self.drafts.with(Vec::is_empty)
    }

    pub(crate) fn stage(self, comment: ArtifactComment) {
        self.drafts.update(|all| all.push(comment));
        self.focus.focus();
    }

    pub(crate) fn edit(self, number: u32, note: String) {
        if let Some(i) = self.index(number) {
            self.drafts.update(|all| all[i].note = note);
        }
    }

    pub(crate) fn remove(self, number: u32) {
        if let Some(i) = self.index(number) {
            self.drafts.update(|all| drop(all.remove(i)));
        }
    }

    pub(crate) fn take(self) -> Vec<ArtifactComment> {
        let staged = self.live.get_untracked();
        batch(|| {
            self.drafts.set(Vec::new());
            self.hovered.set(None);
        });
        staged
    }

    pub(crate) fn restore(self, comments: &[ArtifactComment]) {
        self.drafts.update(|all| all.extend_from_slice(comments));
    }

    pub(crate) fn chips(self) -> Option<AnyView> {
        let staged = self.live.get();
        (!staged.is_empty()).then(|| {
            let chips = staged.into_iter().map(|c| {
                let (number, id) = (c.number, format!("composer-comment-{}", c.number));
                let label = if c.follow_up { "Reply" } else { &c.anchor.label }.to_owned();
                let named = view! {
                    <div flex items_center gap=Space::X1 min_w=0.0 pl=Space::X2 py=Space::X1>
                        {badge(number)}
                        <div min_w=0.0 overflow_hidden><text small secondary no_wrap>{label}</text></div>
                    </div>
                };
                view! {
                    <div test_id={id.clone()} flex items_center min_w=0.0 rounded=Radius::Inner bg=Role::SurfaceSelected unselectable>
                        {self.link(named, c.slot, number)}
                        <icon_button test_id={format!("{id}-remove")} icon=IconName::X label="Remove comment"
                                     on_click={move || self.remove(number)}/>
                    </div>
                }
            });
            view! { <div px=Space::X2 pt=Space::X2 flex flex_wrap gap=Space::X1>{..chips}</div> }.into_any()
        })
    }

    pub(crate) fn extract_sent(blocks: &[ContentBlock], conversation: &Conversation) -> Vec<SentComment> {
        blocks
            .iter()
            .filter_map(|block| match ArtifactComment::from_block(block) {
                Some(c) => {
                    let label = if c.follow_up { "Reply" } else { &c.anchor.label }.to_owned();
                    Some((c.number, c.slot, label, c.note))
                }
                None => conversation
                    .thread(comment_number(block)?)
                    .map(|(slot, t)| (t.number, slot.clone(), t.anchor.label.clone(), t.note().to_owned())),
            })
            .collect()
    }

    pub(crate) fn sent(self, row: usize, comments: Vec<SentComment>) -> Option<AnyView> {
        (!comments.is_empty()).then(|| {
            let rows = comments.into_iter().map(|(number, slot, label, note)| {
                let line = view! {
                    <div test_id={format!("prompt-{row}-comment-{number}")} flex items_start gap=Space::X2>
                        {badge(number)}
                        <div flex col min_w=0.0>
                            <text small muted truncate>{label}</text>
                            {(!note.is_empty()).then(|| view! { <text>{note}</text> })}
                        </div>
                    </div>
                };
                self.link(line, slot, number)
            });
            view! { <div flex col gap=Space::X2>{..rows}</div> }.into_any()
        })
    }

    fn link(self, view: Div, slot: ArtifactSlot, number: u32) -> Div {
        view.cursor(Cursor::Pointer)
            .on_hover(move |inside| {
                let other = self.hovered.get_untracked().filter(|on| *on != number);
                self.hovered.set_if_changed(if inside { Some(number) } else { other });
            })
            .on_click(move |_| self.opened.set(Some((slot.clone(), number))))
    }

    fn index(self, number: u32) -> Option<usize> {
        self.live.with_untracked(|live| live.iter().position(|c| c.number == number))
    }
}

fn badge(number: u32) -> Div {
    view! {
        <div flex_none px=Space::X1 rounded=Radius::Inner bg=Role::Accent>
            <text small color=Role::AccentForeground>{number.to_string()}</text>
        </div>
    }
}
