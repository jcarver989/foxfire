use super::summarize;
use crate::surfaces::input::{UiOutput, one};
use crate::surfaces::modal::frame::MODAL_HORIZONTAL_PADDING;
use crate::theme::Theme;
use crate::view::filterable_list::FilterableList;
use crate::view::input::Nav;
use crossterm::event::Event;
use foxfire_core::aether::{McpServerStatus, McpServerStatusEntry};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::Line;
use ratatui::widgets::StatefulWidget;

/// Read-only view of MCP server health, with authentication for OAuth servers.
pub(super) struct ServerStatusPane {
    rows: FilterableList<ServerStatusRow>,
}

#[derive(Clone)]
pub(super) enum ServerStatusRow {
    Header(&'static str),
    Spacer,
    Server { entry: McpServerStatusEntry, indented: bool },
}

impl ServerStatusRow {
    fn server(&self) -> Option<&McpServerStatusEntry> {
        match self {
            Self::Server { entry, .. } => Some(entry),
            Self::Header(_) | Self::Spacer => None,
        }
    }
}

impl ServerStatusPane {
    pub(super) fn new(entries: &[McpServerStatusEntry]) -> Self {
        let rows = FilterableList::new(build_rows(entries), |_| String::new());
        Self { rows: rows.selectable(|row| row.server().is_some()) }
    }

    pub(crate) fn refresh(&mut self, servers: &[McpServerStatusEntry]) {
        self.rows.replace_entries(build_rows(servers), |row| row.server().map(|entry| entry.name.clone()));
    }

    pub(crate) fn on_ui_event(&mut self, event: &Event) -> Vec<UiOutput> {
        match self.rows.navigate(event) {
            Nav::Activate | Nav::Clicked => one(self
                .rows
                .selected_entry()
                .and_then(ServerStatusRow::server)
                .filter(|entry| entry.can_authenticate())
                .map(|entry| UiOutput::AuthenticateServer(entry.name.clone()))),
            Nav::Close | Nav::Moved | Nav::Unhandled => Vec::new(),
        }
    }

    pub(super) fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        let (view, selection) = self.rows.view(theme, |row| match row {
            ServerStatusRow::Header(label) => Line::styled(*label, theme.heading),
            ServerStatusRow::Spacer => Line::default(),
            ServerStatusRow::Server { entry, indented } => {
                let (indicator, detail) = server_status_detail(entry);
                let prefix = if *indented { "  " } else { "" };
                let color = match &entry.status {
                    McpServerStatus::Connected { .. } | McpServerStatus::Connecting => theme.text_primary,
                    McpServerStatus::Failed { .. } => theme.error,
                    McpServerStatus::Authenticating | McpServerStatus::NeedsOAuth => theme.warning,
                };
                let (row_prefix, name_separator) = if area.width > 30 { (" ", "  ") } else { ("", " ") };
                Line::styled(format!("{row_prefix}{prefix}{}{name_separator}{indicator} {detail}", entry.name), color)
            }
        });
        let view = view.pane(" (no MCP servers configured)").highlight_horizontal_padding(MODAL_HORIZONTAL_PADDING);
        StatefulWidget::render(view, area, buf, selection);
    }
}

/// Groups servers under Model-visible/Deferred headings, but only when deferred
/// tools exist — a model-visible-only list needs no headings.
fn build_rows(entries: &[McpServerStatusEntry]) -> Vec<ServerStatusRow> {
    let (deferred, model_visible): (Vec<_>, Vec<_>) = entries.iter().cloned().partition(|entry| entry.deferred_tools);
    let indented = !deferred.is_empty();
    let server = |entry| ServerStatusRow::Server { entry, indented };
    let mut rows = Vec::new();
    if indented && !model_visible.is_empty() {
        rows.push(ServerStatusRow::Header("Model-visible"));
        rows.extend(model_visible.into_iter().map(server));
        rows.push(ServerStatusRow::Spacer);
    } else {
        rows.extend(model_visible.into_iter().map(server));
    }
    if indented {
        rows.push(ServerStatusRow::Header("Deferred"));
        rows.extend(deferred.into_iter().map(server));
    }
    rows
}

fn server_status_detail(entry: &McpServerStatusEntry) -> (&'static str, String) {
    match &entry.status {
        McpServerStatus::Connected { tool_count } if entry.can_authenticate() => {
            ("✓", format!("{tool_count} tools, authenticated"))
        }
        McpServerStatus::Connected { tool_count } => ("✓", format!("{tool_count} tools")),
        McpServerStatus::Failed { error } => ("✗", error.clone()),
        McpServerStatus::Connecting => ("…", "connecting".to_string()),
        McpServerStatus::Authenticating => ("…", "authenticating".to_string()),
        McpServerStatus::NeedsOAuth => ("⚡", "needs authentication".to_string()),
    }
}

pub(super) fn summary(statuses: &[McpServerStatusEntry]) -> String {
    let count = |matches: fn(&McpServerStatus) -> bool| statuses.iter().filter(|e| matches(&e.status)).count();
    summarize(
        &[
            (count(|s| matches!(s, McpServerStatus::Connected { .. })), "connected"),
            (count(|s| matches!(s, McpServerStatus::Connecting)), "connecting"),
            (count(|s| matches!(s, McpServerStatus::Authenticating)), "authenticating"),
            (count(|s| matches!(s, McpServerStatus::NeedsOAuth)), "needs auth"),
            (count(|s| matches!(s, McpServerStatus::Failed { .. })), "failed"),
        ],
        "none",
    )
}
