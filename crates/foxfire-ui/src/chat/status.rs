use super::usage::usage_meter;
use crate::thread::{Thread, ThreadStatus};
use crate::ui::spawn_in;
use crate::ui::tokens::{HAIRLINE, ICON_SIZE_SMALL, Pace, ROW_HEIGHT, Radius, Space, UNIT};
use crate::ui::{ActivityMotion, ActivityState, Hint, Icon, IconName, Theme, UiStyles, activity};
use agent_client_protocol::v2::schema as acp;
use foxfire_acp::conversation::{Activity, Conversation, ConversationContent, ToolStatus, is_plan_entry_finished};
use rouge::core::{
    Cursor, Div, Ease, Ground, Ink, Keyframes, Placement, Pose, Styled, View, anchor, div, dynamic, each, show, switch,
    text, view, window_focused,
};
use rouge::reactive::{Memo, Scope, Signal, effect, memo, signal, sleep, stored, untrack};
use rouge::widgets::popover;
use std::cell::Cell;
use std::time::Duration;
use web_time::Instant;

#[derive(Clone, Copy)]
pub struct StatusLine {
    thread: Thread,
    running_since: Signal<Option<Instant>>,
    last_turn: Signal<Option<Duration>>,
    elapsed: Signal<Duration>,
    plan_open: Signal<bool>,
    scope: Scope,
}

impl StatusLine {
    pub fn new(thread: Thread) -> Self {
        let status = Self {
            thread,
            running_since: signal(None),
            last_turn: signal(None),
            elapsed: signal(Duration::ZERO),
            plan_open: signal(false),
            scope: Scope::new(),
        };
        let running = memo(move || doing(thread).is_some());
        effect(move || {
            let running = running.get();
            untrack(|| status.sync(running));
        });
        status
    }

    fn sync(self, running: bool) {
        if !running {
            if let Some(since) = self.running_since.get_untracked() {
                self.running_since.set(None);
                self.last_turn.set(Some(since.elapsed()));
            }
            return;
        }
        if self.running_since.with_untracked(Option::is_some) {
            return;
        }
        let since = Instant::now();
        self.running_since.set(Some(since));
        self.elapsed.set(Duration::ZERO);
        spawn_in(self.scope, async move {
            loop {
                sleep(TICK).await;
                if !self.running_since.is_alive() || self.running_since.get_untracked() != Some(since) {
                    return;
                }
                self.elapsed.set(since.elapsed());
            }
        });
    }

    pub fn view(self) -> impl View {
        let thread = self.thread;
        let plan = memo(move || thread.with_core(|core| visible_plan(core.conversation())).flatten());
        let usage = memo(move || thread.with_core(|core| core.conversation().context_usage().cloned()).flatten());
        let doing = memo(move || {
            self.running_since.get()?;
            doing(thread)
        });
        let activity = memo(move || doing.get().is_some() || self.last_turn.get().is_some());
        let planned = memo(move || plan.with(Option::is_some));
        let timing = memo(move || self.running_since.with(Option::is_some));
        let metered = memo(move || usage.with(Option::is_some));
        let working = memo(move || doing.get().is_some_and(|doing| doing != ActivityState::Waiting));
        let reporting = memo(move || activity.get() || planned.get() || metered.get());
        view! {
            <show when={move || reporting.get()}>
                <div test_id="status" flex_grow=1.0 min_w=0.0 min_h=ROW_HEIGHT
                     flex flex_wrap items_center justify_end gap=Space::X1 body secondary>
                    <show when={move || activity.get()}>{self.activity(doing, plan)}</show>
                    <show when={move || planned.get()}>{self.plan(plan)}</show>
                    <show when={move || timing.get()}>{elapsed(self.elapsed)}</show>
                    <show when={move || metered.get()}>{usage_meter(usage, working)}</show>
                </div>
            </show>
        }
    }

    fn activity(self, doing: Memo<Option<ActivityState>>, plan: Memo<Option<Vec<acp::PlanEntry>>>) -> impl View {
        let theme = Theme::current();
        let motion = ActivityMotion::current();
        let details = signal(false);
        let restoring_focus = stored(false);
        let open_details = move || {
            restoring_focus.set(true);
            details.set(true);
        };
        let label = move || doing.get().map_or_default(|doing| label(doing, plan.get().as_deref()));
        let last_turn = memo(move || self.last_turn.get().filter(|_| doing.get().is_none()));
        let busy = move || doing.get().is_some();
        let mark = switch(
            move || motion.reduced(),
            move |reduced| {
                let mark = show(busy, move || indicator(doing, plan));
                if reduced { mark } else { mark.enter(UNSUMMONED, Pace::Enter).exit(UNSUMMONED, Pace::Exit) }
            },
        );
        let detail = memo(move || activity_details(self.thread, doing, plan));
        let trigger = view! {
            <div test_id="activity-details-trigger" min_h=ROW_HEIGHT px=Space::X2 flex items_center gap=Space::X2 rounded=Radius::Inner
                 on_activate=open_details
                 on_focus={move |event| {
                     // Popover dismissal restores focus; that must not reopen it.
                     if restoring_focus.get() {
                         restoring_focus.set(false);
                     } else if event.visible {
                         open_details();
                     }
                 }}>
                {mark}
                <dynamic>{
                    let detail: Vec<_> = detail.get().into_iter().map(|(_, text)| text).collect();
                    view! {
                        <div>
                            <show when=busy>
                                <div test_id="status-label">
                                    <text truncate color={move || {
                                        if doing.get() == Some(ActivityState::Waiting) { theme.get().warning } else { theme.get().text_secondary }
                                    }}>{label}</text>
                                </div>
                            </show>
                            <dynamic>{last_turn.get().map(|took| view! {
                                <div test_id="last-turn"><text muted truncate>{format!("Took {}", clock(took))}</text></div>
                            })}</dynamic>
                        </div>
                    }.tooltip(detail.join("\n"))
                }</dynamic>
            </div>
        };
        let trigger = trigger.focus_visible(move |style| style.bg(Ground::SurfaceHover));
        popover(details, trigger, move || {
            view! {
                <div test_id="activity-details" w=PLAN_PANEL_WIDTH p=Space::X3 flex col gap=Space::X2>
                    <each items={move || detail.get()} key=Clone::clone let:detail>
                        {let (part, text) = detail.get_untracked();
                         detail_line(part, text)}
                    </each>
                </div>
            }
        })
        .placement(Placement::Above)
        .flex()
        .w(0.0)
        .min_w(ACTIVITY_MIN_WIDTH)
        .flex_grow(1.0)
    }

    fn plan(self, plan: Memo<Option<Vec<acp::PlanEntry>>>) -> impl View {
        let open = self.plan_open;
        let toggle = dynamic(move || {
            let entries = plan.get().unwrap_or_default();
            let done = entries.iter().filter(|entry| is_plan_entry_finished(&entry.status)).count();
            let chevron = if open.get() { IconName::ChevronDown } else { IconName::ChevronRight };
            view! {
                <div test_id="plan-toggle" flex_none min_h=ROW_HEIGHT px=Space::X2 flex items_center gap=Space::X2 cursor=Cursor::Pointer
                     on_click={move |event| {
                         event.stop_propagation();
                         open.update(bool::toggle);
                     }}>
                    <text no_wrap>{format!("{done}/{}", entries.len())}</text>
                    {Icon::new(chevron, Ink::Muted).size(ICON_SIZE_SMALL)}
                </div>
            }
        });
        popover(open, toggle, move || plan_entries(&plan.get_untracked().unwrap_or_default()))
            .placement(Placement::Above)
    }
}

/// What the agent is doing about a prompt it has not answered yet.
pub(super) fn doing(thread: Thread) -> Option<ActivityState> {
    match thread.status() {
        ThreadStatus::NeedsInput => Some(ActivityState::Waiting),
        ThreadStatus::Running => {
            let activity = thread.with_core(|core| core.conversation().activity());
            Some(match activity {
                Some(Activity::Compacting) => ActivityState::Compacting,
                Some(Activity::Thinking) => ActivityState::Thinking,
                Some(Activity::Responding) => ActivityState::Writing,
                Some(Activity::RequiresAction) => ActivityState::Waiting,
                Some(Activity::Switching | Activity::Working | Activity::Idle) | None => ActivityState::Working,
            })
        }
        _ => None,
    }
}

fn label(doing: ActivityState, plan: Option<&[acp::PlanEntry]>) -> String {
    match plan.and_then(step) {
        Some(step) if !matches!(doing, ActivityState::Waiting | ActivityState::Compacting) => step.content.clone(),
        _ => doing.label().to_owned(),
    }
}

/// The part of the plan the agent is working on.
fn step(entries: &[acp::PlanEntry]) -> Option<&acp::PlanEntry> {
    entries.iter().find(|entry| entry.status == acp::PlanEntryStatus::InProgress)
}

fn indicator(doing: Memo<Option<ActivityState>>, plan: Memo<Option<Vec<acp::PlanEntry>>>) -> impl View {
    let theme = Theme::current();
    let motion = ActivityMotion::current();
    let focused = window_focused();
    let frame = anchor();
    let previous = stored(None::<Vec<acp::PlanEntry>>);
    let completed = Cell::new(0_u64);
    let milestones = memo(move || {
        let entries = plan.get();
        let advanced = previous.with(|previous| {
            previous.as_ref().zip(entries.as_ref()).is_some_and(|(before, after)| {
                before.iter().any(|entry| {
                    entry.status == acp::PlanEntryStatus::InProgress
                        && after
                            .iter()
                            .any(|next| next.content == entry.content && next.status == acp::PlanEntryStatus::Completed)
                })
            })
        });
        previous.set(entries);
        if advanced {
            completed.set(completed.get() + 1);
        }
        completed.get()
    });
    let seen = Cell::new(0);
    let active = Cell::new(None);
    let cue_generation = memo(move || {
        let milestone = milestones.get();
        let fresh = milestone > seen.replace(milestone);
        let allowed = !motion.reduced()
            && focused.get()
            && !frame.paint_region().bounds.is_empty()
            && doing.get().is_some_and(|doing| doing != ActivityState::Waiting);
        let generation = if !allowed {
            None
        } else if fresh {
            Some(milestone)
        } else {
            active.get()
        };
        active.set(generation);
        generation
    });
    let cue = switch(
        move || cue_generation.get(),
        move |generation| {
            generation.map(|_| {
                div()
                    .test_id("activity-milestone")
                    .absolute()
                    .inset(0.0)
                    .rounded(Radius::Full)
                    .border(HAIRLINE)
                    .border_color(Ink::Info)
                    .pass_through()
                    .animate(
                        Keyframes::new()
                            .at(0.0, |pose| pose.scale(1.0).opacity(0.25))
                            .at(1.0, |pose| pose.scale(1.3).opacity(0.0))
                            .duration(0.4)
                            .ease(Ease::Out),
                    )
            })
        },
    );
    let tint = move || if doing.get() == Some(ActivityState::Waiting) { theme.get().warning } else { theme.get().info };
    view! {
        <div test_id="activity" flex_none relative size=ICON_SIZE_SMALL flex items_center justify_center anchor=frame>
            {activity(ICON_SIZE_SMALL, tint, move || doing.get().unwrap_or(ActivityState::Waiting))}
            {cue}
            <dynamic>{doing.get().map(|doing| view! {
                <div test_id={format!("activity-{}", format!("{doing:?}").to_lowercase())} absolute top=0.0 left=0.0 size_full pass_through/>
            })}</dynamic>
        </div>
    }
}

fn current_tool(thread: Thread) -> Option<String> {
    thread
        .with_core(|core| {
            core.conversation().items().iter().rev().find_map(|item| match item.content() {
                ConversationContent::Tool(tool) if tool.status == ToolStatus::Running => {
                    Some(tool.headline().unwrap_or("Tool running").to_owned())
                }
                _ => None,
            })
        })
        .flatten()
}

/// The activity, then the step of the plan and the tool it is on, with what each is called in the popover.
fn activity_details(
    thread: Thread,
    doing: Memo<Option<ActivityState>>,
    plan: Memo<Option<Vec<acp::PlanEntry>>>,
) -> Vec<(&'static str, String)> {
    let state = doing.get().map_or("Turn ended", ActivityState::label).to_owned();
    let step = plan.with(|plan| Some(format!("Working on: {}", step(plan.as_deref()?)?.content)));
    [("state", Some(state)), ("plan", step), ("tool", current_tool(thread))]
        .into_iter()
        .filter_map(|(part, text)| Some((part, text?)))
        .collect()
}

fn detail_line(part: &str, detail: String) -> Div {
    let line = div().test_id(format!("activity-detail-{part}"));
    if part == "state" {
        line.child(text(detail).label().primary())
    } else {
        line.child(text(detail).body().secondary())
    }
}

fn plan_entries(entries: &[acp::PlanEntry]) -> Div {
    let rows = entries.iter().enumerate().map(|(index, entry)| {
        let (icon, color) = match entry.status {
            acp::PlanEntryStatus::InProgress => (IconName::CircleDot, Ink::Accent),
            acp::PlanEntryStatus::Completed => (IconName::CircleCheck, Ink::Positive),
            acp::PlanEntryStatus::Cancelled => (IconName::CircleSlash, Ink::Muted),
            _ => (IconName::Circle, Ink::Muted),
        };
        let done = is_plan_entry_finished(&entry.status);
        view! {
            <div test_id={format!("plan-entry-{index}")} flex items_center gap=Space::X2>
                {Icon::new(icon, color).size(ICON_SIZE_SMALL)}
                <div flex_1 min_w=0.0>
                    <text color={if done { Ink::Muted } else { Ink::Secondary }}>{entry.content.clone()}</text>
                </div>
            </div>
        }
    });
    view! {
        <div test_id="plan-panel" w=PLAN_PANEL_WIDTH px=Space::X3 py=Space::X2 flex col gap=Space::X1>{..rows}</div>
    }
}

fn elapsed(elapsed: Signal<Duration>) -> impl View {
    view! {
        <div test_id="elapsed" flex_none min_h=ROW_HEIGHT px=Space::X2 min_w=ELAPSED_MIN_WIDTH flex items_center justify_end>
            <text muted no_wrap>{move || clock(elapsed.get())}</text>
        </div>
    }
}

fn clock(duration: Duration) -> String {
    let seconds = duration.as_secs();
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn visible_plan(conversation: &Conversation) -> Option<Vec<acp::PlanEntry>> {
    let entries = conversation.plan()?.entries.as_slice();
    let finished = conversation.turn().is_idle() && entries.iter().all(|entry| is_plan_entry_finished(&entry.status));
    (!entries.is_empty() && !finished).then(|| entries.to_vec())
}

const TICK: Duration = Duration::from_secs(1);
const PLAN_PANEL_WIDTH: f32 = 90.0 * UNIT;
const ELAPSED_MIN_WIDTH: f32 = 13.0 * UNIT;
const ACTIVITY_MIN_WIDTH: f32 = 22.0 * UNIT;

const UNSUMMONED: Pose = Pose::new().scale(0.96).opacity(0.0);
