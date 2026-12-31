use foxfire_core::composer::completion_token::{CompletionToken, Trigger};

#[test]
fn a_trigger_that_starts_a_word_completes_the_text_before_the_cursor() {
    for (text, cursor, trigger, range, query) in [
        ("/rev", 4, Trigger::Command, 0..4, "rev"),
        ("fix /rev", 8, Trigger::Command, 4..8, "rev"),
        ("/git/log", 8, Trigger::Command, 0..8, "git/log"),
        ("fix @src/ma", 11, Trigger::File, 4..11, "src/ma"),
        ("@src fix", 4, Trigger::File, 0..4, "src"),
    ] {
        let token = CompletionToken::at(text, cursor);
        assert_eq!(token.as_ref().map(|token| token.query(text)), Some(query), "{text:?}");
        assert_eq!(token, Some(CompletionToken { trigger, range }), "{text:?}");
    }
}

#[test]
fn nothing_completes_inside_a_word_after_whitespace_or_off_a_char_boundary() {
    for (text, cursor) in [("and/or", 6), ("me@example", 10), ("@src fix", 8), ("@é", 2)] {
        assert_eq!(CompletionToken::at(text, cursor), None, "{text:?}");
    }
}
