//! Conversion of renderer-neutral syntax spans to Ratatui text.

use crate::color::native_color;
pub use foxfire_review_ui::Rgba;
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};
pub use rouge_syntax::{
    DocumentHighlights, FontStyle, HighlightId, HighlightLine, HighlightSpan, SourceSyntax, SyntaxError, SyntaxStream,
    SyntaxStreamUpdate, SyntaxStyle, SyntaxTheme, SyntaxWorkStats, analyze, resolve_language,
};
use std::ops::Range;

/// Converts ordered UTF-8 byte spans into a fully-owned Ratatui line.
///
/// Unhighlighted gaps retain `base`. Highlight styles patch `base`, so caller
/// backgrounds and modifiers are preserved rather than replaced.
#[must_use]
pub fn highlighted_line(
    source: &str,
    highlights: impl IntoIterator<Item = HighlightSpan>,
    theme: &SyntaxTheme,
    base: Style,
) -> Line<'static> {
    let valid = |range: &Range<usize>| {
        range.start < range.end
            && range.end <= source.len()
            && source.is_char_boundary(range.start)
            && source.is_char_boundary(range.end)
    };
    let mut spans = Vec::new();
    let mut position = 0;
    for highlight in highlights {
        let range = highlight.range;
        if !valid(&range) || range.start < position {
            continue;
        }
        let Some(style) = theme.highlight(highlight.highlight) else {
            continue;
        };
        if position < range.start {
            spans.push(Span::styled(source[position..range.start].to_owned(), base));
        }
        spans.push(Span::styled(source[range.clone()].to_owned(), base.patch(syntax_style(style, base))));
        position = range.end;
    }
    if position < source.len() || spans.is_empty() {
        spans.push(Span::styled(source[position..].to_owned(), base));
    }
    Line::from(spans)
}

fn syntax_style(style: SyntaxStyle, base: Style) -> Style {
    let mut modifiers = Modifier::empty();
    modifiers.set(Modifier::BOLD, style.font_style.bold);
    modifiers.set(Modifier::ITALIC, style.font_style.italic);
    modifiers.set(Modifier::UNDERLINED, style.font_style.underline);
    Style::new().fg(native_color(style.foreground, base.bg.unwrap_or(Color::Black))).add_modifier(modifiers)
}
