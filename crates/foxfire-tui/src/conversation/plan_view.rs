use crate::theme::Theme;
use agent_client_protocol::v2::schema::{PlanEntry, PlanEntryStatus};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

const CHECKBOX_EMPTY: &str = "\u{2610}";
const CHECKBOX_FILLED: &str = "\u{2611}";
const SQUARE_FILLED: &str = "\u{25A0}";

/// The plan checklist, or nothing when there is no plan.
pub(crate) fn plan_lines(entries: &[PlanEntry], theme: &Theme) -> Vec<Line<'static>> {
    if entries.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![Line::default(), Line::from(Span::styled("Plan", theme.muted))];
    let crossed_out = Style::from((theme.muted, Modifier::CROSSED_OUT));
    for entry in entries {
        let (glyph, color, style) = match &entry.status {
            PlanEntryStatus::Completed => (CHECKBOX_FILLED, theme.muted, crossed_out),
            PlanEntryStatus::Cancelled => ("×", theme.muted, crossed_out),
            PlanEntryStatus::InProgress => (SQUARE_FILLED, theme.info, Style::from(theme.text_primary)),
            _ => (CHECKBOX_EMPTY, theme.muted, Style::from(theme.muted)),
        };
        lines.push(Line::from(vec![
            Span::styled(format!("  {glyph} "), color),
            Span::styled(entry.content.clone(), style),
        ]));
    }
    lines
}
