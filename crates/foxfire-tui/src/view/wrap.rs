use ratatui::style::Style;
use ratatui::text::{Line, Span};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Splits a styled line across `width` columns, expanding tabs, honouring
/// embedded newlines, and preferring word boundaries. Long words still wrap at
/// the available width.
pub(crate) fn wrap_line(line: Line<'static>, width: u16) -> Vec<Line<'static>> {
    let max_width = usize::from(width.max(1));
    let characters = line_characters(line.spans, max_width);

    let mut output = Vec::new();
    let mut row_start = 0;
    loop {
        let (row_end, next_row_start) = next_wrapped_row(&characters, row_start, max_width);
        output.push(Line {
            spans: styled_runs(
                characters[row_start..row_end].iter().map(|character| (character.character, character.style)),
            ),
            style: line.style,
            alignment: line.alignment,
        });
        if next_row_start >= characters.len() {
            return output;
        }
        row_start = next_row_start;
    }
}

/// Characters joined into one span per run of the same style.
pub(crate) fn styled_runs(characters: impl IntoIterator<Item = (char, Style)>) -> Vec<Span<'static>> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    for (character, style) in characters {
        match spans.last_mut() {
            Some(span) if span.style == style => span.content.to_mut().push(character),
            _ => spans.push(Span::styled(character.to_string(), style)),
        }
    }
    spans
}

/// Length in bytes, and display width, of the longest prefix of `text` that fits
/// within `max_width` columns.
///
/// Truncation and cursor placement are both built on this walk so that they can
/// never disagree about where a column falls.
pub(crate) fn fit_prefix(text: &str, max_width: usize) -> (usize, usize) {
    let mut width = 0;
    let mut bytes = 0;
    for (index, character) in text.char_indices() {
        let character_width = character.width().unwrap_or(0);
        if width + character_width > max_width {
            break;
        }
        width += character_width;
        bytes = index + character.len_utf8();
    }
    (bytes, width)
}

/// Byte offset where the longest suffix of `text` that fits within `max_width`
/// columns begins.
pub(crate) fn fit_suffix(text: &str, max_width: usize) -> usize {
    let mut width = 0;
    let mut start = text.len();
    for (index, character) in text.char_indices().rev() {
        let character_width = character.width().unwrap_or(0);
        if width + character_width > max_width {
            break;
        }
        width += character_width;
        start = index;
    }
    start
}

/// Truncates `spans` to `max_width` columns, appending an ellipsis in
/// `ellipsis_style` when content was dropped. Returns the spans unchanged when
/// they already fit.
pub(crate) fn truncate_spans(spans: &[Span<'static>], max_width: usize, ellipsis_style: Style) -> Vec<Span<'static>> {
    let display_width: usize = spans.iter().map(Span::width).sum();
    if display_width <= max_width {
        return spans.to_vec();
    }
    if max_width < ELLIPSIS_WIDTH {
        return Vec::new();
    }

    let mut result = Vec::new();
    let mut remaining = max_width - ELLIPSIS_WIDTH;
    for span in spans {
        if remaining == 0 {
            break;
        }
        let (bytes, width) = fit_prefix(&span.content, remaining);
        if bytes > 0 {
            result.push(Span::styled(span.content[..bytes].to_string(), span.style));
        }
        remaining -= width;
    }
    result.push(Span::styled(ELLIPSIS, ellipsis_style));
    result
}

/// Keeps the *last* `max_width` columns of `text`, prefixing an ellipsis when
/// content was dropped. The mirror of [`truncate_to_width`], for tickers that
/// scroll leftwards as new text arrives.
pub(crate) fn tail_to_width(text: &str, max_width: usize) -> String {
    if text.width() <= max_width {
        return text.to_string();
    }
    if max_width == 0 {
        return String::new();
    }
    let bytes = fit_suffix(text, max_width - ELLIPSIS_WIDTH);
    let mut result = ELLIPSIS.to_string();
    result.push_str(&text[bytes..]);
    result
}

/// Truncates `text` to `max_width` columns, appending an ellipsis when content
/// was dropped.
pub(crate) fn truncate_to_width(text: &str, max_width: usize) -> String {
    if text.width() <= max_width {
        return text.to_string();
    }
    if max_width == 0 {
        return String::new();
    }
    let (bytes, _) = fit_prefix(text, max_width - ELLIPSIS_WIDTH);
    let mut result = text[..bytes].to_string();
    result.push_str(ELLIPSIS);
    result
}

/// Word-wraps `text` to `max_width` columns, breaking words that cannot fit. The
/// plain-text view of [`wrap_line`], so styled and unstyled content can never
/// wrap differently.
pub(crate) fn wrap_text(text: &str, max_width: usize) -> Vec<String> {
    wrap_line(Line::from(Span::raw(text.to_string())), as_u16(max_width))
        .iter()
        .map(|line| line.spans.iter().map(|span| span.content.as_ref()).collect())
        .collect()
}

/// Hard-wraps `text` at `max_width` columns, ignoring word boundaries. Always
/// returns at least one (possibly empty) line.
pub(crate) fn wrap_text_char(text: &str, max_width: usize) -> Vec<String> {
    if max_width == 0 || text.is_empty() {
        return vec![String::new()];
    }
    let mut lines = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let (bytes, _) = fit_prefix(rest, max_width);
        // A single character wider than the budget would otherwise loop forever.
        let bytes = if bytes == 0 { rest.chars().next().map_or(rest.len(), char::len_utf8) } else { bytes };
        lines.push(rest[..bytes].to_string());
        rest = &rest[bytes..];
    }
    lines
}

/// Forces `line` to occupy exactly `width` columns, truncating with an ellipsis
/// or padding with `fill_style`.
pub(crate) fn fit_line(mut line: Line<'static>, width: usize, fill_style: Style) -> Line<'static> {
    if width == 0 {
        return Line::default();
    }
    if line.width() > width {
        line.spans = truncate_spans(&line.spans, width, fill_style);
    }
    if line.width() < width {
        line.spans.push(Span::styled(" ".repeat(width - line.width()), fill_style));
    }
    line
}

/// `count` as a terminal row or column count, saturating rather than wrapping
/// on the terminals nobody has.
pub(crate) fn as_u16(count: usize) -> u16 {
    u16::try_from(count).unwrap_or(u16::MAX)
}

const TAB_WIDTH: usize = 4;
const ELLIPSIS: &str = "…";
const ELLIPSIS_WIDTH: usize = 1;

struct WrappedCharacter {
    character: char,
    width: usize,
    style: Style,
    breakable_whitespace: bool,
}

fn line_characters(spans: Vec<Span<'static>>, max_width: usize) -> Vec<WrappedCharacter> {
    let mut characters = Vec::new();
    let mut source_column = 0;
    for span in spans {
        for character in span.content.chars() {
            match character {
                '\n' => {
                    characters.push(WrappedCharacter {
                        character,
                        width: 0,
                        style: span.style,
                        breakable_whitespace: false,
                    });
                    source_column = 0;
                }
                '\t' => {
                    let spaces = TAB_WIDTH - source_column % TAB_WIDTH;
                    // Indentation is not a break opportunity: breaking inside it
                    // would emit a row holding nothing but leading whitespace.
                    characters.extend((0..spaces).map(|_| WrappedCharacter {
                        character: ' ',
                        width: 1,
                        style: span.style,
                        breakable_whitespace: false,
                    }));
                    source_column += spaces;
                }
                _ => {
                    let width = character.width().unwrap_or(0);
                    let (character, width) =
                        if width > max_width { ('…', ELLIPSIS_WIDTH) } else { (character, width) };
                    characters.push(WrappedCharacter {
                        character,
                        width,
                        style: span.style,
                        breakable_whitespace: character.is_whitespace(),
                    });
                    source_column += width;
                }
            }
        }
    }
    characters
}

/// The half-open range of `characters` forming the row that starts at
/// `row_start`, and the index the row after it starts at. A next-start at or
/// past the end means there is no further row.
fn next_wrapped_row(characters: &[WrappedCharacter], row_start: usize, max_width: usize) -> (usize, usize) {
    let mut row_width = 0;
    let mut last_whitespace = None;

    for (index, character) in characters.iter().enumerate().skip(row_start) {
        if character.character == '\n' {
            return (index, index + 1);
        }

        if character.width > 0 && row_width + character.width > max_width && row_width > 0 {
            return if character.breakable_whitespace {
                (index, index + 1)
            } else if let Some(whitespace) = last_whitespace {
                (whitespace, whitespace + 1)
            } else {
                (index, index)
            };
        }

        row_width += character.width;
        if character.breakable_whitespace {
            last_whitespace = Some(index);
        }
    }

    (characters.len(), characters.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::line_text;
    use ratatui::layout::Alignment;
    use ratatui::style::{Color, Style};
    use ratatui::text::Span;

    #[test]
    fn prefixes_and_tails_fit_the_display_width_without_splitting_characters() {
        for (width, prefix) in [(0, (0, 0)), (1, (1, 1)), (2, (1, 1)), (3, (4, 3)), (4, (5, 4))] {
            assert_eq!(fit_prefix("a界b", width), prefix, "{width}");
        }
        for (text, width, head, tail) in [
            ("hello", 10, "hello", "hello"),
            ("hello", 0, "", ""),
            ("hello world", 7, "hello …", "… world"),
            ("界界界界", 5, "界界…", "…界界"),
        ] {
            assert_eq!(truncate_to_width(text, width), head, "{text:?} at {width}");
            assert_eq!(tail_to_width(text, width), tail, "{text:?} at {width}");
        }
    }

    #[test]
    fn wrapping_breaks_at_whitespace_newlines_and_overlong_words() {
        for (text, width, rows) in [
            ("line1\nline2\nline3", 80, &["line1", "line2", "line3"][..]),
            ("the quick brown fox jumps over", 10, &["the quick", "brown fox", "jumps over"]),
            ("hello world", 7, &["hello", "world"]),
            ("hello world foo", 12, &["hello world", "foo"]),
            ("superlongword next", 5, &["super", "longw", "ord", "next"]),
            ("a\n\nb", 10, &["a", "", "b"]),
            ("a\n", 10, &["a"]),
            ("", 10, &[""]),
            ("\tabc def", 6, &["    ab", "c def"]),
            ("界界界", 1, &["…", "…", "…"]),
        ] {
            assert_eq!(wrapped(text, width), rows, "{text:?} at {width}");
        }
        assert_eq!(wrap_line(Line::default(), 10).len(), 1, "an empty line stays one blank row");
    }

    #[test]
    fn text_and_lines_wrap_alike_and_never_exceed_the_width() {
        for text in ["the quick brown\tfox jumps over the lazy dog", "界 the quick\tbrown fox jumps", "a\n\nb"] {
            for width in 1..24 {
                let rows = wrapped(text, width);
                assert_eq!(wrap_text(text, usize::from(width)), rows, "{text:?} at {width}");
                assert!(rows.iter().all(|row| row.width() <= usize::from(width)), "{rows:?} at {width}");
            }
        }
    }

    #[test]
    fn wrap_text_char_wraps_by_character() {
        for (text, width, rows) in [
            ("abcdefghij", 3, &["abc", "def", "ghi", "j"][..]),
            ("", 10, &[""]),
            ("text", 0, &[""]),
            ("界界", 1, &["界", "界"]),
        ] {
            assert_eq!(wrap_text_char(text, width), rows, "{text:?} at {width}");
        }
    }

    #[test]
    fn wrapped_rows_keep_span_styles_and_merge_equal_neighbours() {
        use Color::{Blue, Green, Red};
        for (spans, width, rows) in [
            (&[("@aaaaa", Red), (" ", Green), ("@bbbbbb", Blue)][..], 10, &[("@aaaaa", Red), ("@bbbbbb", Blue)][..]),
            (&[("abcdefghij", Red), (" klm", Blue)], 10, &[("abcdefghij", Red), ("klm", Blue)]),
            (&[("@abcdefghijk", Green)], 5, &[("@abcd", Green), ("efghi", Green), ("jk", Green)]),
            (&[("hello ", Red), ("world", Red)], 20, &[("hello world", Red)]),
        ] {
            let line: Line<'_> = spans.iter().map(|&(text, color)| Span::styled(text, color)).collect();
            let wrapped = wrap_line(line, width);
            let found: Vec<_> =
                wrapped.iter().map(|row| (row.spans[0].content.trim_end(), row.spans[0].style.fg)).collect();
            let expected: Vec<_> = rows.iter().map(|&(text, color)| (text, Some(color))).collect();
            assert_eq!(found, expected, "{spans:?} at {width}");
        }
    }

    #[test]
    fn wrap_line_carries_line_style_and_alignment_onto_every_row() {
        let line = Line::from("hello world").style(Color::Red).alignment(Alignment::Center);

        let rows = wrap_line(line, 7);

        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|row| row.style.fg == Some(Color::Red) && row.alignment == Some(Alignment::Center)));
    }

    #[test]
    fn overflowing_spans_and_lines_end_in_an_ellipsis_styled_by_the_caller() {
        let fill = Style::from(Color::Red);
        for (text, width, spans, line) in [
            ("hi", 10, "hi", "hi        "),
            ("hello world", 7, "hello …", "hello …"),
            ("hello world", 5, "hell…", "hell…"),
            ("hello world", 8, "hello w…", "hello w…"),
            ("abc", 0, "", ""),
        ] {
            let truncated = Line::from(truncate_spans(&[Span::raw(text)], width, fill));
            let fitted = fit_line(Line::from(text), width, fill);
            assert_eq!(line_text(&truncated), spans, "{text:?} at {width}");
            assert_eq!(line_text(&fitted), line, "{text:?} at {width}");
            for last in [&truncated, &fitted].map(|line| line.spans.last()).into_iter().flatten() {
                assert!(!last.content.contains('…') || (last.content == "…" && last.style == fill), "{last:?}");
            }
        }
    }

    /// A line that keeps its newlines, which `Line::raw` would split into spans.
    fn wrapped(text: &str, width: u16) -> Vec<String> {
        wrap_line(Line::from(Span::raw(text.to_string())), width).iter().map(line_text).collect()
    }
}
