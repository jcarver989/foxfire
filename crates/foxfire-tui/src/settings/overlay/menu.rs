use super::{PaneKind, SettingsChange, SettingsMenuEntry};
use crate::surfaces::modal::frame::MODAL_HORIZONTAL_PADDING;
use crate::theme::Theme;
use crate::view::filterable_list::FilterableList;
use crate::view::input::Nav;
use agent_client_protocol::v2::schema::SessionConfigOptionCategory;
use crossterm::event::Event;
use foxfire_core::session_config_view::{LocalConfigOption, LocalConfigView};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::Line;
use ratatui::widgets::StatefulWidget;

/// The menu's rows in display order: the client's own options, the agent's, then
/// the panes. Each source is replaced on its own, so an update to one never moves
/// the others.
pub(super) struct SettingsMenu {
    local: Vec<SettingsMenuEntry>,
    agent: Vec<SettingsMenuEntry>,
    panes: Vec<PaneKind>,
    rows: FilterableList<MenuRow>,
}

/// One row of the settings menu.
#[derive(Clone)]
pub(super) enum MenuRow {
    /// A config option, opening a picker over its values.
    Select(SettingsMenuEntry),
    /// A row that opens a pane rather than picking a value, summarizing the
    /// pane's live data beside its title.
    Pane(PaneKind),
}

impl MenuRow {
    fn key(&self) -> String {
        match self {
            Self::Select(entry) => entry.config_id.clone(),
            Self::Pane(kind) => kind.title().to_owned(),
        }
    }

    /// The `title: value` line drawn for this row, with `summary` describing a
    /// pane's live data.
    fn label(&self, summary: impl Fn(PaneKind) -> String) -> String {
        match self {
            Self::Select(entry) => {
                let select = &entry.select;
                let current = select.selected_names().unwrap_or_else(|| match select.current_values().count() {
                    count if count > 1 => format!("{count} models"),
                    _ => select.values.first().map_or_else(|| "?".to_owned(), |value| value.name.clone()),
                });
                format!("{}: {current}", entry.title)
            }
            Self::Pane(kind) => format!("{}: {}", kind.title(), summary(*kind)),
        }
    }
}

impl SettingsMenu {
    pub(super) fn new(local: Vec<SettingsMenuEntry>, options: &[LocalConfigOption], panes: Vec<PaneKind>) -> Self {
        let rows = FilterableList::new(Vec::new(), |_| String::new());
        let mut menu = Self { local, agent: agent_entries(options), panes, rows };
        menu.rebuild();
        menu
    }

    pub(super) fn selected_row(&self) -> Option<&MenuRow> {
        self.rows.selected_entry()
    }

    pub(super) fn navigate(&mut self, event: &Event) -> Nav {
        self.rows.navigate(event)
    }

    pub(super) fn set_local_entries(&mut self, entries: Vec<SettingsMenuEntry>) {
        self.local = entries;
        self.rebuild();
    }

    pub(super) fn update_options(&mut self, options: &[LocalConfigOption]) {
        self.agent = agent_entries(options);
        self.rebuild();
    }

    pub(super) fn apply_change(&mut self, change: &SettingsChange) {
        let mut entries = self.local.iter_mut().chain(&mut self.agent);
        if let Some(entry) = entries.find(|entry| entry.config_id == change.config_id) {
            entry.select.current_value.clone_from(&change.new_value);
            self.rebuild();
        }
    }

    pub(super) fn render(
        &mut self,
        area: Rect,
        buffer: &mut Buffer,
        theme: &Theme,
        summary: impl Fn(PaneKind) -> String,
    ) {
        let (view, selection) =
            self.rows.view(theme, |row| Line::styled(format!(" {}", row.label(&summary)), theme.text_primary));
        let view = view.pane(" (no settings options)").highlight_horizontal_padding(MODAL_HORIZONTAL_PADDING);
        StatefulWidget::render(view, area, buffer, selection);
    }

    fn rebuild(&mut self) {
        let entries = self.local.iter().chain(&self.agent).cloned().map(MenuRow::Select);
        let panes = self.panes.iter().copied().map(MenuRow::Pane);
        self.rows.replace_entries(entries.chain(panes).collect(), MenuRow::key);
    }
}

fn agent_entries(options: &[LocalConfigOption]) -> Vec<SettingsMenuEntry> {
    let reasoning_controls = !LocalConfigView::new(options).reasoning_levels().is_empty();
    options
        .iter()
        .filter(|option| !(reasoning_controls && option.category == Some(SessionConfigOptionCategory::ThoughtLevel)))
        .filter_map(|option| {
            let select = option.select().filter(|select| !select.values.is_empty())?;
            Some(SettingsMenuEntry { config_id: option.id.clone(), title: option.name.clone(), select: select.clone() })
        })
        .collect()
}
