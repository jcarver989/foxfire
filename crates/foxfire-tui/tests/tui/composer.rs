use super::support::*;

#[test]
fn layout_frames_wrapped_rows_between_rules_and_tracks_the_cursor() {
    let cases = [
        ("", 0, 80, 1, (2, 1)),
        ("abc", 0, 80, 1, (5, 1)),
        ("a🎉界", 0, 80, 1, (7, 1)),
        ("@main.rs @lib.rs", 0, 80, 1, (18, 1)),
        ("abcdefgh", 2, 80, 1, (8, 1)),
        ("abcdefgh", 2, 6, 2, (4, 2)),
        ("hello world", 5, 9, 2, (8, 1)),
        ("abcd", 0, 6, 2, (2, 2)),
        ("abcdefghijkl", 0, 8, 3, (2, 3)),
    ];
    for (text, moves_left, width, rows, cursor) in cases {
        let mut composer = Composer::new();
        composer.insert_str(text);
        for _ in 0..moves_left {
            composer.apply_edit_key(key(KeyCode::Left));
        }
        let layout = composer.layout(width, &Theme::default());
        let lines: Vec<String> = layout.lines.iter().map(line_text).collect();
        let rule = "─".repeat(usize::from(width));
        assert!(lines.first() == Some(&rule) && lines.last() == Some(&rule), "{text:?} at {width}: {lines:?}");
        assert_eq!(lines.len() - 2, rows, "{text:?} at {width}: {lines:?}");
        assert_eq!((layout.cursor.x, layout.cursor.y), cursor, "{text:?} at {width}");
    }
}

#[test]
fn composer_hard_newline_renders_top_and_bottom_rules() {
    let mut composer = Composer::new();
    composer.insert_str("one\ntwo");
    let layout = composer.layout(80, &Theme::default());

    let line_texts: Vec<String> = layout.lines.iter().map(line_text).collect();
    assert_eq!(line_texts, vec!["─".repeat(80), "> one".to_owned(), "  two".to_owned(), "─".repeat(80)]);
}

#[test]
fn narrow_unicode_wrap_preserves_characters_and_display_width() {
    let mut composer = Composer::new();
    composer.insert_str("界界界");

    let layout = composer.layout(5, &Theme::default());
    let content = &layout.lines[1..layout.lines.len() - 1];
    let rendered: String = content.iter().map(line_text).collect();

    assert_eq!(rendered.matches('界').count(), 3);
    assert!(content.iter().all(|line| line.width() <= 5), "wrapped row exceeds terminal width: {rendered:?}");
}

#[test]
fn vertical_movement_follows_wrapped_rows() {
    let mut composer = Composer::new();
    composer.insert_str("abcdefgh");
    composer.apply_edit_key(key(KeyCode::Left));
    composer.apply_edit_key(key(KeyCode::Left));
    composer.on_resize(6);

    assert!(composer.move_up(), "up should step onto the wrapped row above rather than recall history");
    assert_eq!(composer.cursor_position(), (0, 2));
    assert!(composer.move_down(), "down should step back onto the wrapped row below");
    assert_eq!(composer.cursor_position(), (0, 6));
}

#[test]
fn vertical_movement_stops_at_the_first_and_last_wrapped_rows() {
    let mut composer = Composer::new();
    composer.insert_str("abcdefgh");
    composer.on_resize(6);

    assert!(!composer.move_down(), "the cursor is already on the last row, so history recall takes over");
    while composer.move_up() {}
    assert_eq!(composer.cursor_position(), (0, 0));
}

#[test]
fn tiny_terminal_does_not_overwrite_status_line() {
    let mut ui = TestUi::new();
    ui.type_text("hello");

    ui.assert_viewport_contains("aether");
    ui.assert_viewport_contains("> hello");
}

#[test]
fn overlay_does_not_duplicate_border_rows() -> Result<(), &'static str> {
    let mut composer = Composer::new();
    composer.insert_char('/');
    composer.open_command_picker(vec![SlashCommand::Agent(CommandEntry {
        name: "test".to_string(),
        description: "A test command".to_string(),
        has_input: false,
        hint: None,
        skill: false,
    })]);

    let layout = composer.layout(80, &Theme::default());

    assert!(line_text(&layout.lines[0]).chars().all(|c| c == '─'), "top rule present");
    assert!(line_text(layout.lines.last().ok_or("a last row")?).chars().all(|c| c == '─'), "bottom rule present");
    Ok(())
}

#[test]
fn paste_keeps_text_newlines_and_tabs_but_strips_other_control_characters() {
    for (pasted, kept) in [
        ("abc\x01def\x02ghi", "abcdefghi"),
        ("abc\r\x08\x7fdef", "abcdef"),
        ("line one\nline two", "line one\nline two"),
        ("col1\tcol2", "col1\tcol2"),
        ("héllo 🎉 wörld", "héllo 🎉 wörld"),
    ] {
        let mut composer = Composer::new();
        composer.insert_paste(pasted);
        assert_eq!(composer.text(), kept, "{pasted:?}");
    }
}

#[test]
fn line_keys_move_to_the_ends_of_the_logical_line() {
    let (left, home) = (key(KeyCode::Left), key(KeyCode::Home));
    let (start, end) = (ctrl('a'), ctrl('e'));
    for (text, keys, cursor) in [
        ("hello world", &[left, left, start][..], (0, 0)),
        ("hello world", &[start, end][..], (0, 11)),
        ("hello world", &[home, end][..], (0, 11)),
        ("first line\nsecond line", &[start][..], (1, 0)),
        ("first line\nsecond line", &[start, start, end][..], (1, 11)),
    ] {
        let mut ui = TestUi::new();
        ui.paste(text);
        for key in keys {
            ui.key(*key);
        }
        assert_eq!(ui.app().composer().cursor_position(), cursor, "{text:?} after {keys:?}");
    }
}

#[test]
fn newline_chords_close_the_completion_and_insert_a_newline() {
    for (trigger, chord) in [
        ("/", KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT)),
        ("/", KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT)),
        ("@", ctrl('j')),
    ] {
        let mut ui = TestUi::new();
        ui.type_text(trigger);
        assert!(ui.app().composer().completion().is_some(), "{trigger:?} opens a completion");

        ui.key(chord);
        assert!(ui.app().composer().completion().is_none(), "{chord:?} closes the completion");
        assert_eq!(ui.app().composer().text(), format!("{trigger}\n"), "{chord:?}");
    }
}

#[test]
fn composer_highlights_at_mentions_in_info_color() -> Result<(), &'static str> {
    let theme = Theme::default();
    let mut composer = Composer::new();
    composer.insert_str("fix ");
    composer.insert_char('@');
    open_file_picker(&mut composer, &["lib.rs"]);
    composer.accept_selected();

    let layout = composer.layout(80, &theme);
    let prompt_line = &layout.lines[1];
    let mention_span = prompt_line
        .spans
        .iter()
        .find(|span| span.content.contains("@lib.rs"))
        .ok_or("a span containing the mention should exist")?;
    assert_eq!(mention_span.style.fg, Some(theme.info), "@mention should be highlighted in the info colour");

    let plain_span = prompt_line.spans.iter().find(|span| span.content.contains("fix")).ok_or("plain text span")?;
    assert_eq!(plain_span.style.fg, Some(theme.text_primary), "non-mention text stays primary");
    Ok(())
}

#[test]
fn a_mention_that_wraps_stays_highlighted_on_every_row() {
    let theme = Theme::default();
    let mut composer = Composer::new();
    composer.insert_str("@src/surfaces/composer.rs");

    let layout = composer.layout(12, &theme);
    let rows = &layout.lines[1..layout.lines.len() - 1];
    assert!(rows.len() > 1, "the mention wraps");
    for row in rows {
        assert!(row.spans[1..].iter().all(|span| span.style.fg == Some(theme.info)), "{row:?}");
    }
}

#[test]
fn selected_mentions_match_whole_tokens_not_substrings() {
    let mut composer = Composer::new();
    composer.insert_char('@');
    open_file_picker(&mut composer, &["foo.rs"]);
    composer.accept_selected();
    assert_eq!(composer.text(), "@foo.rs ");

    composer.apply_edit_key(ctrl('e'));
    composer.backspace();
    composer.insert_char('x');
    assert_eq!(composer.text(), "@foo.rsx");

    assert!(
        composer.selected_mentions().is_empty(),
        "prefix mention should not be selected for a longer token: {:?}",
        composer.selected_mentions()
    );
}

#[test]
fn selected_matches_mention_with_exact_token() {
    let mut composer = Composer::new();
    composer.insert_char('@');
    open_file_picker(&mut composer, &["lib.rs"]);
    composer.accept_selected();

    let mentions = composer.selected_mentions();
    assert_eq!(mentions.len(), 1, "exact mention token should be selected");
    assert_eq!(mentions[0].display_name, "lib.rs");

    composer.backspace();
    composer.insert_char(',');
    assert_eq!(composer.text(), "@lib.rs,");
    assert_eq!(composer.selected_mentions(), mentions, "punctuation after a mention is not part of its name");
}

#[test]
fn file_picker_completes_from_the_workspace() {
    let mut ui = TestUiBuilder::new().file("src/main.rs", b"fn main() {}").file("readme.md", b"# readme").build();

    open_mention_picker(&mut ui);

    ui.assert_viewport_contains("readme.md");
    ui.assert_viewport_contains("src/main.rs");
}

#[test]
fn characters_held_with_a_platform_modifier_are_not_typed() {
    let mut ui = TestUi::new();

    for modifiers in [KeyModifiers::SUPER, KeyModifiers::HYPER, KeyModifiers::META] {
        ui.key(KeyEvent::new(KeyCode::Char('k'), modifiers));
    }
    ui.key(KeyEvent::new(KeyCode::Char('K'), KeyModifiers::SHIFT));

    assert_eq!(ui.app().composer().text(), "K");
}

#[test]
fn pasting_a_space_into_a_file_mention_ends_the_completion() {
    let mut ui = TestUiBuilder::new().file("src/main.rs", b"fn main() {}").build();

    ui.type_text("@");
    ui.paste("src fix");

    assert_eq!(ui.app().composer().text(), "@src fix");
    assert!(ui.app().composer().completion().is_none(), "a mention ends at whitespace, like a typed space");
}

#[test]
fn edit_keys_are_consumed_and_other_chords_are_not_typed() {
    let mut composer = Composer::new();
    composer.insert_str("ab");
    for (pressed, consumed, text, column) in [
        (key(KeyCode::Right), true, "ab", 2),
        (key(KeyCode::Delete), true, "ab", 2),
        (key(KeyCode::Home), true, "ab", 0),
        (key(KeyCode::Left), true, "ab", 0),
        (key(KeyCode::Backspace), true, "ab", 0),
        (key(KeyCode::Char('X')), true, "Xab", 1),
        (key(KeyCode::Delete), true, "Xb", 1),
        (ctrl('e'), true, "Xb", 2),
        (ctrl('x'), false, "Xb", 2),
        (key(KeyCode::Enter), false, "Xb", 2),
    ] {
        assert_eq!(composer.apply_edit_key(pressed), consumed, "{pressed:?}");
        assert_eq!((composer.text(), composer.cursor_position()), (text, (0, column)), "{pressed:?}");
    }

    assert_eq!(composer.take_submission().text, "Xb");
    assert_eq!((composer.text(), composer.cursor_position()), ("", (0, 0)));
}

#[test]
fn accepting_a_completion_inside_a_line_leaves_the_cursor_after_it() {
    let mut composer = Composer::new();
    composer.insert_str("say  here");
    for _ in " here".chars() {
        composer.apply_edit_key(key(KeyCode::Left));
    }
    composer.insert_char('@');
    open_file_picker(&mut composer, &["foo.rs"]);
    composer.insert_str("fo");
    composer.refresh_overlay_query();

    composer.accept_selected();

    assert_eq!(composer.text(), "say @foo.rs  here");
    assert_eq!(composer.cursor_position(), (0, 12));
}
