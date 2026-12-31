use crate::theme::Theme;
use foxfire_core::session_core::QueuedPromptPreview;
use ratatui::text::{Line, Span};

const MAX_PROMPT_ROWS: usize = 3;

pub(crate) fn queued_prompt_lines(prompts: &[QueuedPromptPreview], theme: &Theme) -> Vec<Line<'static>> {
    let shown = if prompts.len() > MAX_PROMPT_ROWS + 1 { MAX_PROMPT_ROWS } else { prompts.len() };
    let mut lines: Vec<_> = prompts[..shown]
        .iter()
        .map(|prompt| {
            Line::from(vec![
                Span::styled("queued › ", theme.muted),
                Span::styled(summary(&prompt.preview), theme.text_secondary),
            ])
        })
        .collect();
    if shown < prompts.len() {
        lines.push(Line::styled(format!("+{} more queued", prompts.len() - shown), theme.muted));
    }
    lines
}

fn summary(text: &str) -> String {
    let mut lines = text.lines();
    let first = lines.next().unwrap_or_default();
    if lines.next().is_some() { format!("{first} …") } else { first.to_string() }
}
