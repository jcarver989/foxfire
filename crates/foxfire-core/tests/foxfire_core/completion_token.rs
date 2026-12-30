use crate::support::TestError;
use foxfire_core::composer::completion_token::{CompletionToken, Trigger};

#[test]
fn a_slash_at_the_start_of_the_prompt_names_a_command() -> Result<(), TestError> {
    let token = CompletionToken::at("/rev", 4).ok_or("a completion token")?;

    assert_eq!(token, CompletionToken { trigger: Trigger::Command, range: 0..4 });
    assert_eq!(token.query("/rev"), "rev");
    Ok(())
}

#[test]
fn a_slash_that_starts_a_later_word_names_a_command() -> Result<(), TestError> {
    let token = CompletionToken::at("fix /rev", 8).ok_or("a completion token")?;

    assert_eq!(token, CompletionToken { trigger: Trigger::Command, range: 4..8 });
    assert_eq!(token.query("fix /rev"), "rev");
    Ok(())
}

#[test]
fn a_slash_inside_a_word_is_not_a_completion_token() {
    assert_eq!(CompletionToken::at("and/or", 6), None);
}

#[test]
fn a_command_may_contain_slashes() -> Result<(), TestError> {
    let token = CompletionToken::at("/git/log", 8).ok_or("a completion token")?;

    assert_eq!(token.query("/git/log"), "git/log");
    Ok(())
}

#[test]
fn an_at_sign_that_starts_a_word_mentions_a_file() -> Result<(), TestError> {
    let token = CompletionToken::at("fix @src/ma", 11).ok_or("a completion token")?;

    assert_eq!(token, CompletionToken { trigger: Trigger::File, range: 4..11 });
    assert_eq!(token.query("fix @src/ma"), "src/ma");
    Ok(())
}

#[test]
fn an_at_sign_inside_a_word_is_not_a_mention() {
    assert_eq!(CompletionToken::at("me@example", 10), None);
}

#[test]
fn a_mention_ends_at_whitespace() {
    assert_eq!(CompletionToken::at("@src fix", 8), None);
}

#[test]
fn only_the_text_before_the_cursor_counts() -> Result<(), TestError> {
    let token = CompletionToken::at("@src fix", 4).ok_or("a completion token")?;

    assert_eq!(token.query("@src fix"), "src");
    Ok(())
}

#[test]
fn a_cursor_off_a_char_boundary_has_no_token() {
    assert_eq!(CompletionToken::at("@é", 2), None);
}
