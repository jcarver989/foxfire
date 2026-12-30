use crossterm::event::{Event, KeyCode, MouseEventKind};
use ratatui::layout::Rect;

/// Cursor and scroll offset for a list of `len` items.
///
/// `len` is supplied per call rather than stored, so one state can outlive the
/// collection it indexes: filters, reloads, and live updates all change `len`
/// without invalidating the selection.
///
/// Scrolling the selection into view belongs to whoever draws the rows, because
/// only it knows how many fit; [`ListView`](crate::view::list_view::ListView) writes
/// the window it settled on back through [`SelectionState::set_offset`].
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SelectionState {
    selected: Option<usize>,
    offset: usize,
    rows_area: Rect,
    clamped: bool,
}

impl SelectionState {
    pub fn new(len: usize) -> Self {
        let mut state = Self::default();
        state.select_first(len);
        state
    }

    pub fn clamped(self) -> Self {
        Self { clamped: true, ..self }
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub fn offset(&self) -> usize {
        self.offset
    }

    /// Records the window the rows were actually drawn from, so the next frame
    /// scrolls against it and a click hit-tests against the same rows.
    pub fn set_offset(&mut self, offset: usize) {
        self.offset = offset;
    }

    pub fn select(&mut self, selected: Option<usize>, len: usize) {
        self.selected = selected.filter(|index| *index < len);
        self.clamp(len);
        if selected.is_none() {
            self.selected = None;
        }
    }

    pub fn select_first(&mut self, len: usize) {
        self.selected = (len > 0).then_some(0);
        self.clamp(len);
    }

    pub fn select_row(&mut self, visible_row: usize, len: usize) {
        self.select(self.offset().checked_add(visible_row), len);
    }

    /// Records where the rows were drawn, so clicks can be mapped back to an
    /// index without every caller re-deriving the headers and borders above
    /// them. Called from rendering.
    pub fn set_rows_area(&mut self, area: Rect) {
        self.rows_area = area;
    }

    /// Where the rows were last drawn, for hit-testing a click against a pane.
    pub fn rows_area(&self) -> Rect {
        self.rows_area
    }

    pub fn select_at(&mut self, row: u16, len: usize, selectable: impl Fn(usize) -> bool) -> bool {
        let rows_area = self.rows_area();
        if row < rows_area.y || row >= rows_area.bottom() {
            return false;
        }
        let previous = self.selected;
        self.select_row(usize::from(row - rows_area.y), len);
        let hit = self.selected.is_some_and(selectable);
        if !hit {
            self.select(previous, len);
        }
        hit
    }

    pub fn step(&mut self, len: usize, direction: Direction, selectable: impl Fn(usize) -> bool) {
        if self.clamped
            && let Some(current) = self.selected.filter(|index| *index < len)
        {
            let next = match direction {
                Direction::Backward => (0..current).rev().find(|&index| selectable(index)),
                Direction::Forward => (current + 1..len).find(|&index| selectable(index)),
            };
            if let Some(next) = next {
                self.selected = Some(next);
            }
            return;
        }
        if len == 0 {
            self.selected = None;
            return;
        }
        let mut index = self.selected().unwrap_or_default().min(len - 1);
        for _ in 0..len {
            index = match direction {
                Direction::Backward => index.checked_sub(1).unwrap_or(len - 1),
                Direction::Forward => (index + 1) % len,
            };
            if selectable(index) {
                self.selected = Some(index);
                return;
            }
        }
    }

    pub(crate) fn on_nav_event(&mut self, event: &Event, len: usize, selectable: impl Fn(usize) -> bool) -> Nav {
        let direction = match event {
            Event::Key(key) => match key.code {
                KeyCode::Esc => return Nav::Close,
                KeyCode::Enter => return Nav::Activate,
                KeyCode::Up => Direction::Backward,
                KeyCode::Down => Direction::Forward,
                _ => return Nav::Unhandled,
            },
            Event::Mouse(mouse) if mouse.kind != MouseEventKind::Moved => match scroll_direction(mouse.kind) {
                Some(direction) => direction,
                None if self.select_at(mouse.row, len, selectable) => return Nav::Clicked,
                None => return Nav::Unhandled,
            },
            _ => return Nav::Unhandled,
        };
        self.step(len, direction, selectable);
        Nav::Moved
    }

    pub fn clamp(&mut self, len: usize) {
        if len == 0 {
            self.selected = None;
            self.offset = 0;
        } else if self.selected().is_none_or(|selected| selected >= len) {
            self.selected = Some(len - 1);
        }
        if self.offset >= len {
            self.offset = len.saturating_sub(1);
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction {
    Backward,
    Forward,
}

/// What a navigation event asked of the pane hosting a list.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Nav {
    /// The pane should close.
    Close,
    /// Enter chose the focused entry.
    Activate,
    /// A click moved the selection to an entry, which may also activate it.
    Clicked,
    /// The selection or filter query changed.
    Moved,
    /// Not a navigation event this list handles.
    Unhandled,
}

pub fn scroll_direction(kind: MouseEventKind) -> Option<Direction> {
    match kind {
        MouseEventKind::ScrollUp => Some(Direction::Backward),
        MouseEventKind::ScrollDown => Some(Direction::Forward),
        _ => None,
    }
}

/// `offset` moved the least it can to bring `row` inside a viewport `height`
/// rows tall.
///
/// The panes that scroll a document rather than a [`List`](ratatui::widgets::List)
/// keep their own offset, and all of them want this same nudge.
pub fn scroll_into_view(offset: usize, row: usize, height: usize) -> usize {
    if row < offset {
        row
    } else if height > 0 && row >= offset + height {
        row + 1 - height
    } else {
        offset
    }
}

/// Shifts `value` by `amount` rows in `direction`, stopping at zero and `max`.
pub fn step_clamped(value: usize, direction: Direction, amount: usize, max: usize) -> usize {
    match direction {
        Direction::Backward => value.saturating_sub(amount),
        Direction::Forward => value.saturating_add(amount).min(max),
    }
}
