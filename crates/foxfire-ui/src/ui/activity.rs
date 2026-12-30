use super::foxfire::foxfire;
use rouge::core::{Anchor, Div, Fill, IntoProp, window_focused};
use rouge::reactive::{Memo, Signal, expect_context, memo, provide_context, signal, use_context};

/// What an agent is doing, for its mark to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ActivityState {
    Connecting,
    Thinking,
    Compacting,
    Working,
    Writing,
    Waiting,
}

/// A shared, reactive preference for activity indicators. Reduced motion removes their clocks.
#[derive(Clone, Copy)]
pub struct ActivityMotion(Signal<bool>);

/// An agent's activity. Pair it with a label rather than relying on its color or motion.
pub fn activity<T>(size: f32, tint: impl IntoProp<Fill, T>, state: impl Fn() -> ActivityState + 'static) -> Div {
    foxfire(size, tint.into_prop(), memo(state))
}

/// Whether something that moves should: its window has focus, it is in view and motion is not reduced.
pub fn may_animate(frame: Anchor) -> Memo<bool> {
    let focused = window_focused();
    let motion = use_context::<ActivityMotion>();
    memo(move || {
        focused.get() && !motion.is_some_and(ActivityMotion::reduced) && !frame.paint_region().bounds.is_empty()
    })
}

impl ActivityState {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Connecting => "Connecting",
            Self::Thinking => "Thinking",
            Self::Compacting => "Compacting the conversation",
            Self::Working => "Working",
            Self::Writing => "Writing",
            Self::Waiting => "Waiting for you",
        }
    }
}

impl ActivityMotion {
    #[must_use]
    pub fn install(reduced: bool) -> Self {
        let motion = Self(signal(reduced));
        provide_context(motion);
        motion
    }

    #[must_use]
    pub fn current() -> Self {
        expect_context()
    }

    pub fn set_reduced(self, reduced: bool) {
        self.0.set_if_changed(reduced);
    }

    #[must_use]
    pub fn reduced(self) -> bool {
        self.0.get()
    }
}
