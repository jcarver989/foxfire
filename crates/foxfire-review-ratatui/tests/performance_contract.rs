#![allow(missing_docs)]

#[path = "support/error.rs"]
mod error;

use error::TestError;
use foxfire_review_ratatui::testing::MarkdownStreamFixture;
use std::{fmt::Write, str};
#[test]
fn aether_streaming_prose_has_bounded_parser_work() -> Result<(), TestError> {
    let mut source = String::new();
    let mut sentence = 0;
    while source.len() < 16 * 1024 {
        for _ in 0..4 {
            write!(source, "Sentence {sentence} carries ordinary words so wrapping and parsing do real work. ")?;
            sentence += 1;
        }
        source.push_str("\n\n");
    }
    assert_streaming_budget(&source, false)
}

#[test]
fn aether_streaming_code_has_bounded_parser_and_highlight_work() -> Result<(), TestError> {
    let mut source = String::from("```rust\n");
    let mut line = 0;
    while source.len() < 24 * 1024 {
        writeln!(source, "let value_{line} = state.reconcile(incoming[{line}]).expect(\"delta accepted\");")?;
        line += 1;
    }
    source.push_str("```\n");
    assert_streaming_budget(&source, true)
}

fn assert_streaming_budget(source: &str, code: bool) -> Result<(), TestError> {
    let mut fixture = MarkdownStreamFixture::default();
    fixture.options.width = 120;
    for chunk in source.as_bytes().chunks(256) {
        fixture.stream.push(str::from_utf8(chunk)?);
        fixture.apply_update();
    }
    fixture.stream.finish();
    fixture.apply_update();
    let work = fixture.state.take_stats();
    let budget = 4 * source.len() + 64 * 1024;
    assert_eq!(work.rows_materialized, 0);
    assert!(work.parsed_bytes <= budget && (!code || work.highlighted_bytes <= budget), "{work:?}, budget {budget}");
    fixture.assert_equivalent();
    fixture.state.take_stats();
    fixture.apply_update();
    let settled = fixture.state.take_stats();
    assert_eq!(settled.parsed_bytes, 0);
    assert_eq!(settled.highlighted_bytes, 0);
    assert_eq!(settled.rows_generated, 0);
    Ok(())
}
