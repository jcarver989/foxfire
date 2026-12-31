use foxfire_tui::view::selection::{Direction, SelectionState, scroll_into_view};
use ratatui::layout::Rect;

#[test]
fn scroll_into_view_moves_the_least_it_can() {
    for (offset, row, height, expected, why) in [
        (10, 12, 5, 10, "already visible"),
        (10, 4, 5, 4, "above the viewport"),
        (10, 20, 5, 16, "below the viewport"),
        (10, 14, 5, 10, "the last visible row stays put"),
        (3, 99, 0, 3, "a zero-height viewport shows nothing to scroll to"),
    ] {
        assert_eq!(scroll_into_view(offset, row, height), expected, "{why}");
    }
}

#[test]
fn step_wraps_skips_unselectable_rows_and_stops_at_the_ends_when_clamped() {
    use Direction::{Backward, Forward};
    let wrapping = SelectionState::new;
    let clamped = |len| SelectionState::new(len).clamped();
    let any: fn(usize) -> bool = |_| true;
    let odd: fn(usize) -> bool = |index| index % 2 == 1;
    for (mut state, len, from, direction, selectable, expected) in [
        (wrapping(3), 3, 0, Backward, any, 2),
        (wrapping(3), 3, 2, Forward, any, 0),
        (wrapping(5), 5, 1, Forward, odd, 3),
        (wrapping(5), 5, 3, Forward, odd, 1),
        (wrapping(5), 5, 1, Backward, odd, 3),
        (wrapping(4), 4, 2, Forward, |_| false, 2),
        (clamped(3), 3, 2, Forward, any, 2),
        (clamped(3), 3, 0, Backward, any, 0),
    ] {
        state.select(Some(from), len);
        state.step(len, direction, selectable);
        assert_eq!(state.selected(), Some(expected), "{direction:?} from {from} of {len}");
    }
}

#[test]
fn a_visible_row_counts_from_the_offset_and_an_emptied_list_selects_nothing() {
    let mut state = SelectionState::new(10);
    state.set_offset(4);
    state.set_rows_area(Rect::new(0, 0, 1, 5));
    assert!(state.select_at(2, 10, |_| true));
    assert_eq!(state.selected(), Some(6));

    state.select(state.selected(), 0);
    assert_eq!(state.selected(), None);
}
