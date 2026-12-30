use foxfire_tui::testing::buffer_text;
use foxfire_tui::theme::Theme;
use foxfire_tui::view::list_view::ListView;
use foxfire_tui::view::selection::SelectionState;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::Line;
use ratatui::widgets::StatefulWidget;

#[test]
fn list_view_is_stateful_without_embedding_selection() {
    let theme = Theme::default();
    let mut state = SelectionState::new(20);
    state.select(Some(12), 20);
    let area = Rect::new(0, 0, 12, 4);
    let mut buffer = Buffer::empty(area);

    let view = ListView::lazy(20, |index| Line::raw(format!("row {index}")), &theme).bordered("Rows");
    StatefulWidget::render(view, area, &mut buffer, &mut state);

    assert_eq!(state.selected(), Some(12));
    assert!(state.offset() > 0);
    assert_eq!(state.rows_area().y, 1);
    assert!(buffer_text(&buffer).contains("row 12"));
}

#[test]
fn list_view_builds_only_the_rows_it_draws() {
    let theme = Theme::default();
    let mut state = SelectionState::new(50_000);
    state.select(Some(1_000), 50_000);
    let mut built = Vec::new();
    let area = Rect::new(0, 0, 8, 3);

    let rows = |index: usize| {
        built.push(index);
        Line::raw(index.to_string())
    };
    ListView::lazy(50_000, rows, &theme).render(area, &mut Buffer::empty(area), &mut state);

    assert_eq!(built, [999, 1_000, 1_001], "only the visible window is formatted");
}

#[test]
fn list_view_scrolls_to_keep_context_around_the_selection() {
    let theme = Theme::default();
    for (offset, selected, height, expected, why) in [
        (0, Some(4), 5, 1, "one past the selection moving down"),
        (5, Some(5), 5, 4, "one before the selection moving up"),
        (0, Some(2), 5, 0, "a selection with context either side stays put"),
        (0, Some(1), 2, 0, "no context in a short viewport: already visible"),
        (0, Some(2), 2, 1, "no context in a short viewport: only as far as the selection"),
        (0, Some(19), 5, 15, "the last row cannot scroll past the end"),
        (30, Some(19), 5, 18, "an offset past the end is pulled back to the rows"),
        (3, None, 5, 3, "an unselected list keeps its offset"),
    ] {
        let mut state = SelectionState::new(20);
        state.select(selected, 20);
        state.set_offset(offset);
        let area = Rect::new(0, 0, 8, height);
        let rows = |index: usize| Line::raw(index.to_string());
        ListView::lazy(20, rows, &theme).render(area, &mut Buffer::empty(area), &mut state);
        assert_eq!(state.offset(), expected, "{why}");
    }
}
