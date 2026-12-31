use foxfire_tui::platform::terminal::{inline_viewport_height, inline_viewport_needs_resync};

#[test]
fn inline_viewport_reserves_two_rows_for_scrollback() {
    for (window, viewport) in [(20, 18), (15, 13), (10, 8), (3, 1), (2, 1), (1, 1), (0, 0)] {
        assert_eq!(inline_viewport_height(window), viewport, "window {window}");
    }
}

#[test]
fn only_a_resized_window_resyncs_the_viewport() {
    for (window, viewport, resyncs) in
        [(15, 13, false), (3, 1, false), (1, 1, false), (0, 0, false), (10, 13, true), (20, 8, true)]
    {
        assert_eq!(inline_viewport_needs_resync(window, viewport), resyncs, "window {window}, viewport {viewport}");
    }
}
