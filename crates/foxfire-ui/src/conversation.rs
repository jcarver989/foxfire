//! The parts of a conversation, and how Foxfire arranges them.

use crate::platform::ChatPlatform;
use crate::thread::{Thread, ThreadStatus};
use crate::ui::tokens::{BAR_HEIGHT, CONTROL_HEIGHT_LARGE, ICON_SIZE_SMALL, ROW_HEIGHT, Space, UNIT};
use crate::ui::{ActivityState, UiStyles, activity, column_grid, kindling, popping, reading_cell, scroll_edge};
use crate::{Composer, ElicitationCard, SessionOptions, StatusLine, Transcript, reconnect_banner};
use agent_client_protocol::v2::schema::ToolCallLocation;
use rouge::core::{
    Anchor, Div, Ink, Motion, Rect, Styled, TextAlign, View, anchor, auto, div, input, px, show, text, view,
};
use rouge::reactive::memo;
use std::rc::Rc;

/// The parts of a conversation and what connects them, each of which is drawn at most once.
#[derive(Clone, Copy)]
pub struct ChatPane {
    pub thread: Thread,
    /// Where the host draws the conversation, which it tracks the bounds of.
    pub stage: Anchor,
    /// Where the host draws whatever covers the end of the transcript, which it tracks the bounds of.
    pub dock: Anchor,
    /// Where the host draws the composer, which it tracks the bounds of.
    pub composer_bounds: Anchor,
    pub composer: Composer,
    pub transcript: Transcript,
    pub options: SessionOptions,
    pub status: StatusLine,
    pub elicitation: ElicitationCard,
}

impl ChatPane {
    /// Creates a pane with host callbacks for workspace locations and artifact review.
    pub fn new(
        thread: Thread,
        platform: Rc<dyn ChatPlatform>,
        open_location: impl Fn(ToolCallLocation) + 'static,
        open_review: impl Fn() + 'static,
    ) -> Self {
        let (dock, stage) = (anchor(), anchor());
        let composer = Composer::new(thread, platform.clone());
        let transcript = Transcript::new(thread, platform.clone(), composer, dock, stage, open_location);
        Self {
            thread,
            stage,
            dock,
            composer_bounds: anchor(),
            transcript,
            options: SessionOptions::new(thread),
            status: StatusLine::new(thread),
            elicitation: ElicitationCard::new(thread, platform, open_review),
            composer,
        }
    }

    /// The composer and what surrounds it, with optional host-specific controls. A fresh thread centers it under a
    /// heading.
    pub fn dock(self, reveal: Motion, actions: impl View, tray: impl View) -> Div {
        let thread = self.thread;
        let fresh = memo(move || thread.is_fresh());
        let connecting = memo(move || fresh.get() && thread.status() == ThreadStatus::Connecting);
        let spacer = move || view! { <show when={move || fresh.get()}><div flex_1/></show> };
        let (reading, gutter) = (self.transcript.reading(), self.transcript.gutter());
        let controls_height = if input().get_untracked().is_touch() { CONTROL_HEIGHT_LARGE } else { ROW_HEIGHT };
        view! {
            <div absolute left=0.0 right={move || px(gutter.get())} bottom=0.0
                 top={move || if fresh.get() { px(0.0) } else { auto() }}
                 pb=Space::X3 flex col pass_through anchor={self.dock}>
                <show when={move || !fresh.get()}>{scroll_edge(false, BAR_HEIGHT, BAR_HEIGHT)}</show>
                {spacer()}
                <column_grid flex_none pass_through>
                    <reading_cell span=reading flex col>
                        <show when={move || fresh.get()}>
                            <div test_id="new-thread-heading" flex justify_center mb=HEADING_GAP>
                                <text display align=TextAlign::Center>"What do you want to build?"</text>
                            </div>
                        </show>
                        {self.reconnect_banner()}
                        {self.elicitation.view()}
                        <div anchor={self.composer_bounds} opacity=reveal>{self.composer.view()}</div>
                        <div flex col opacity=reveal>
                            <div test_id="composer-bar" min_h=controls_height mt=Space::X1 px=Space::X1
                                 flex flex_wrap items_center gap=Space::X1>
                                {self.options.view()}
                                {self.status.view()}
                                <show when={move || connecting.get()}>{connecting_message()}</show>
                                {actions}
                            </div>
                            {tray}
                        </div>
                    </reading_cell>
                </column_grid>
                {spacer()}
            </div>
        }
    }

    /// The fire a fresh thread kindles behind its composer.
    pub(crate) fn fire(self, reveal: Motion) -> Div {
        let (stage, composer) = (self.stage, self.composer_bounds);
        kindling(
            move || {
                let (stage, composer) = (stage.bounds(), composer.bounds());
                Rect::new(
                    composer.origin.x - stage.origin.x,
                    composer.origin.y - stage.origin.y + COMPOSER_MARGIN,
                    composer.size.width,
                    (composer.size.height - COMPOSER_MARGIN).max(0.0),
                )
            },
            reveal,
        )
    }

    /// Offers to reconnect while a transcript is shown that its agent has gone from.
    pub fn reconnect_banner(self) -> impl View {
        let thread = self.thread;
        let unreachable = memo(move || {
            let status = thread.status();
            let has_items = thread.with_core(|core| !core.conversation().items().is_empty()).unwrap_or(false);
            (status.has_problem() && has_items).then_some(status)
        });
        popping(unreachable, move |status| reconnect_banner(thread, status).map(|banner| banner.mt(Space::X2)))
    }
}

fn connecting_message() -> impl View {
    let muted = Ink::Muted;
    view! {
        <div test_id="new-thread-connecting" flex_none px=Space::X2 flex items_center gap=Space::X2>
            {activity(ICON_SIZE_SMALL, muted, || ActivityState::Connecting)}
            <text body muted>"Connecting…"</text>
        </div>
    }
}

/// Leaves room for the kindling effect above the composer.
const HEADING_GAP: f32 = 14.0 * UNIT;
const COMPOSER_MARGIN: f32 = Space::X2.px();
