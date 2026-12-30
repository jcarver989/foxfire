use super::summarize;
use crate::surfaces::input::{UiOutput, one};
use crate::theme::Theme;
use crate::view::filterable_list::FilterableList;
use crate::view::selection::Nav;
use clankerdiff_ui_core::PickerOption;
use crossterm::event::Event;
use foxfire_core::aether::{McpServerStatus, McpServerStatusEntry};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::Line;
use ratatui::widgets::StatefulWidget;

/// Read-only view of MCP server health, with authentication for OAuth servers.
pub(super) struct ServerStatusPane {
    servers: FilterableList<Server>,
}

struct Server {
    entry: McpServerStatusEntry,
    /// Which tools the server's are, once some server has deferred ones to tell
    /// apart from the rest.
    group: Option<&'static str>,
}

impl ServerStatusPane {
    pub(super) fn new(entries: &[McpServerStatusEntry]) -> Self {
        Self {
            servers: FilterableList::new(grouped(entries), |server| PickerOption {
                group: server.group.map(str::to_owned),
                ..PickerOption::new("")
            }),
        }
    }

    pub(crate) fn refresh(&mut self, servers: &[McpServerStatusEntry]) {
        self.servers.replace_entries(grouped(servers), |server| server.entry.name.clone());
    }

    pub(crate) fn on_ui_event(&mut self, event: &Event) -> Vec<UiOutput> {
        let (Nav::Activate | Nav::Clicked) = self.servers.navigate(event) else {
            return Vec::new();
        };
        let server = self.servers.selected_entry().filter(|server| server.entry.can_authenticate());
        one(server.map(|server| UiOutput::AuthenticateServer(server.entry.name.clone())))
    }

    pub(super) fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        let (view, selection) = self.servers.view(theme, |Server { entry, group }| {
            let (indicator, detail) = server_status_detail(entry);
            let prefix = if group.is_some() { "  " } else { "" };
            let color = match &entry.status {
                McpServerStatus::Connected { .. } | McpServerStatus::Connecting => theme.text_primary,
                McpServerStatus::Failed { .. } => theme.error,
                McpServerStatus::Authenticating | McpServerStatus::NeedsOAuth => theme.warning,
            };
            let (row_prefix, name_separator) = if area.width > 30 { (" ", "  ") } else { ("", " ") };
            Line::styled(format!("{row_prefix}{prefix}{}{name_separator}{indicator} {detail}", entry.name), color)
        });
        StatefulWidget::render(view.pane(" (no MCP servers configured)"), area, buf, selection);
    }
}

/// Groups servers under Model-visible/Deferred headings, but only when deferred
/// tools exist — a model-visible-only list needs no headings.
fn grouped(entries: &[McpServerStatusEntry]) -> Vec<Server> {
    let any_deferred = entries.iter().any(|entry| entry.deferred_tools);
    let (deferred, model_visible): (Vec<_>, Vec<_>) = entries.iter().cloned().partition(|entry| entry.deferred_tools);
    let server = |entry: McpServerStatusEntry| Server {
        group: any_deferred.then_some(if entry.deferred_tools { "Deferred" } else { "Model-visible" }),
        entry,
    };
    model_visible.into_iter().chain(deferred).map(server).collect()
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
