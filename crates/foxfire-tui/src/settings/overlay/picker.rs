use super::{SettingsChange, SettingsMenuEntry, value_option};
use crate::surfaces::input::UiOutput;
use crate::theme::Theme;
use crate::view::filterable_list::FilterableList;
use crate::view::selection::Nav;
use crate::view::wrap::truncate_to_width;
use crossterm::event::Event;
use foxfire_core::session_config_view::LocalConfigValue;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, StatefulWidget, Widget};

/// Single-select pane: a search box over one config option's values.
pub(super) struct SettingsPicker {
    config_id: String,
    title: String,
    current_value: String,
    values: FilterableList<LocalConfigValue>,
}

impl SettingsPicker {
    pub(super) fn from_entry(entry: &SettingsMenuEntry) -> Option<Self> {
        let select = &entry.select;
        let current_value_index =
            select.values.iter().position(|value| value.value == select.current_value).unwrap_or(0);
        let current_value = select.values.get(current_value_index)?.value.clone();
        let mut values = FilterableList::new(select.values.clone(), value_option);
        values.select_index(current_value_index);

        Some(Self { config_id: entry.config_id.clone(), title: entry.title.clone(), current_value, values })
    }

    pub(crate) fn on_ui_event(&mut self, event: &Event) -> Vec<UiOutput> {
        let (Nav::Activate | Nav::Clicked) = self.values.on_nav_event(event) else {
            return Vec::new();
        };
        let picked = self.values.selected_entry().filter(|value| value.value != self.current_value);
        let change = picked.map(|value| {
            UiOutput::ConfigChange(SettingsChange { config_id: self.config_id.clone(), new_value: value.value.clone() })
        });
        change.into_iter().chain([UiOutput::Close]).collect()
    }

    pub(super) fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        let [header_area, list_area] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
        Paragraph::new(truncate_to_width(
            &format!(" {} search: {}", self.title, self.values.query()),
            usize::from(header_area.width),
        ))
        .style(theme.text_secondary)
        .render(header_area, buf);

        let (view, selection) = self.values.view(theme, |value| {
            let label = if value.name == value.value {
                value.name.clone()
            } else {
                format!("{} ({})", value.name, value.value)
            };
            Line::styled(label, if value.is_disabled { theme.text_secondary } else { theme.text_primary })
        });
        StatefulWidget::render(view.pane(" (no matches found)"), list_area, buf, selection);
    }
}
