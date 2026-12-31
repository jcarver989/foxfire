use crate::theme::Theme;
use foxfire_review_ratatui::highlighted_line;
use ratatui::style::Style;
use ratatui::text::Line;
use rouge_syntax::{HighlightLine, analyze};
use std::rc::Rc;

pub fn highlight(code: &str, language: &str, theme: &Theme) -> Rc<[Line<'static>]> {
    let syntax = analyze(language, code);
    let base = Style::from((theme.code_fg, theme.code_bg));
    code.split('\n')
        .enumerate()
        .map(|(index, source)| {
            highlighted_line(
                source,
                syntax.highlights.line(index).iter().flat_map(HighlightLine::iter),
                &theme.review().syntax,
                base,
            )
        })
        .collect::<Vec<_>>()
        .into()
}
