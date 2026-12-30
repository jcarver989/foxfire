use super::{KeyHint, SettingsChange, value_option};
use crate::surfaces::input::UiOutput;
use crate::theme::Theme;
use crate::view::filterable_list::FilterableList;
use crate::view::reasoning_bar::{reasoning_bar, reasoning_column_width, reasoning_label_width};
use crate::view::selection::{Direction, Nav};
use crate::view::wrap::truncate_to_width;
use clankerdiff_ui_core::PickerOption;
use crossterm::event::{Event, KeyCode};
use foxfire_acp::ReasoningEffort;
use foxfire_core::session_config_view::{LocalConfigSelect, LocalConfigValue};
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, StatefulWidget, Widget};
use std::collections::BTreeSet;

/// Multi-select pane for models, with a reasoning-effort control that follows
/// whichever model is focused.
pub(super) struct ModelSelector {
    config_id: String,
    /// Where reasoning effort changes go, when the agent offers a thought level.
    thought_level_id: Option<String>,
    models: FilterableList<Model>,
    selected_models: BTreeSet<String>,
    original_models: BTreeSet<String>,
    reasoning_effort: Option<ReasoningEffort>,
    original_reasoning_effort: Option<ReasoningEffort>,
    validation_error: Option<String>,
}

struct Model {
    value: LocalConfigValue,
    /// The heading naming its provider, set in one column like the rows below it.
    heading: String,
}

/// Header rows above the model list: search, current selection, and a blank
/// separator before the first provider heading.
const HEADER_ROWS: u16 = 3;
const CHECKBOX_WIDTH: usize = 6;
const CAPABILITY_WIDTH: usize = 11;
const STATUS_WIDTH: usize = 18;

impl ModelSelector {
    pub(super) fn new(
        config_id: String,
        select: &LocalConfigSelect,
        thought_level_id: Option<String>,
        current_reasoning_effort: Option<&str>,
    ) -> Self {
        let selected_models: BTreeSet<String> = select.current_values().map(str::to_owned).collect();
        let reasoning = current_reasoning_effort.and_then(|effort| effort.parse().ok());

        let mut models = FilterableList::new(by_provider(&select.values), |model| {
            let option = value_option(&model.value);
            PickerOption { text: format!("{} {}", model.heading, option.text), ..option.group(&model.heading) }
        })
        .preserve_order()
        .clamped();
        let selected = models.entries().position(|model| selected_models.contains(&model.value.value));
        if let Some(index) = selected {
            models.select_index(index);
        }

        Self {
            config_id,
            thought_level_id,
            models,
            original_models: selected_models.clone(),
            selected_models,
            reasoning_effort: reasoning,
            original_reasoning_effort: reasoning,
            validation_error: None,
        }
    }

    fn values(&self) -> impl Iterator<Item = &LocalConfigValue> {
        self.models.entries().map(|model| &model.value)
    }

    fn focused(&self) -> Option<&LocalConfigValue> {
        self.models.selected_entry().map(|model| &model.value)
    }

    fn toggle_focused(&mut self) {
        let Some(value) = self.focused().map(|value| value.value.clone()) else {
            return;
        };
        if !self.selected_models.remove(&value) {
            self.selected_models.insert(value);
        }
    }

    fn cycle_reasoning(&mut self, direction: Direction) {
        let levels = self.focused_reasoning_levels().unwrap_or_default();
        self.validation_error = None;
        self.reasoning_effort = match direction {
            Direction::Forward => ReasoningEffort::cycle_within(self.reasoning_effort, &levels),
            Direction::Backward => ReasoningEffort::cycle_within_back(self.reasoning_effort, &levels),
        };
    }

    /// Keeps the effort within what the focused model actually supports, so
    /// moving between models never leaves an impossible setting showing.
    fn clamp_reasoning_to_focused(&mut self) {
        let Some(effort) = self.reasoning_effort else {
            return;
        };
        if !effort.is_enabled() {
            return;
        }
        self.reasoning_effort = self
            .focused_reasoning_levels()
            .filter(|levels| levels.iter().any(|effort| effort.is_enabled()))
            .map(|levels| effort.clamp_to(&levels));
    }

    fn focused_reasoning_levels(&self) -> Option<Vec<ReasoningEffort>> {
        self.focused()
            .filter(|value| !value.meta.reasoning_levels.is_empty())
            .map(|value| value.meta.reasoning_levels.clone())
    }

    /// Enter toggles the focused model, and Tab cycles reasoning effort, so
    /// those never reach the shared picker navigation.
    pub(crate) fn on_ui_event(&mut self, event: &Event) -> Vec<UiOutput> {
        if let Event::Key(key) = event {
            match key.code {
                KeyCode::Tab => {
                    self.cycle_reasoning(Direction::Forward);
                    return Vec::new();
                }
                KeyCode::BackTab => {
                    self.cycle_reasoning(Direction::Backward);
                    return Vec::new();
                }
                KeyCode::Enter => {
                    self.toggle_focused();
                    return Vec::new();
                }
                _ => {}
            }
        }
        match self.models.on_nav_event(event) {
            Nav::Clicked => {
                self.clamp_reasoning_to_focused();
                self.toggle_focused();
                Vec::new()
            }
            Nav::Moved => {
                self.clamp_reasoning_to_focused();
                Vec::new()
            }
            Nav::Close | Nav::Activate | Nav::Unhandled => Vec::new(),
        }
    }

    /// Model changes are batched and committed when the pane closes, so
    /// toggling several models costs one round-trip instead of one each.
    fn pending_changes(&self) -> Vec<SettingsChange> {
        let models_changed = !self.selected_models.is_empty() && self.selected_models != self.original_models;
        if !models_changed {
            return Vec::new();
        }

        let models = SettingsChange {
            config_id: self.config_id.clone(),
            new_value: self.selected_models.iter().cloned().collect::<Vec<_>>().join(","),
        };
        let Some(thought_level_id) = self.thought_level_id.clone() else {
            return vec![models];
        };
        let reset_disabled = self.original_reasoning_effort == Some(ReasoningEffort::Disabled)
            && self.reasoning_effort != Some(ReasoningEffort::Disabled);
        let mut changes = Vec::new();
        if reset_disabled {
            changes.push(SettingsChange {
                config_id: thought_level_id.clone(),
                new_value: ReasoningEffort::Default.as_str().to_string(),
            });
        }
        changes.push(models);
        if self.reasoning_effort != self.original_reasoning_effort
            && !(reset_disabled && self.reasoning_effort.unwrap_or_default() == ReasoningEffort::Default)
        {
            changes.push(SettingsChange {
                config_id: thought_level_id,
                new_value: ReasoningEffort::config_str(self.reasoning_effort).to_string(),
            });
        }
        changes
    }

    pub(super) fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        let [header_area, list_area] =
            Layout::vertical([Constraint::Length(HEADER_ROWS), Constraint::Min(0)]).areas(area);
        let reasoning_width =
            self.values().map(|value| reasoning_column_width(&value.meta.reasoning_levels)).max().unwrap_or(0);
        let name_width = usize::from(list_area.width)
            .saturating_sub(CHECKBOX_WIDTH + CAPABILITY_WIDTH + STATUS_WIDTH + reasoning_width + 1)
            .max(12);
        let selected = &self.selected_models;
        let selected_names = self
            .values()
            .filter(|value| selected.contains(&value.value))
            .map(model_label)
            .collect::<Vec<_>>()
            .join(", ");
        let header = vec![
            labeled("Model search", self.models.query(), theme),
            labeled("Selected", &selected_names, theme),
            Line::default(),
        ];
        Paragraph::new(header).render(header_area, buf);

        let focused_value = self.focused().map(|value| value.value.clone());
        let reasoning_effort = self.reasoning_effort;
        let (view, selection) = self.models.view(theme, |Model { value, .. }| {
            let is_selected = selected.contains(&value.value);
            let is_focused = focused_value.as_deref() == Some(value.value.as_str());
            let status = if value.is_disabled {
                value
                    .description
                    .as_deref()
                    .and_then(|description| description.strip_prefix("Unavailable: "))
                    .unwrap_or("unavailable")
            } else if is_selected {
                "selected"
            } else {
                ""
            };
            let checkbox = if is_selected { "[x] " } else { "[ ] " };
            let label = truncate_to_width(model_label(value), name_width.saturating_sub(1));
            let reasoning = if is_focused && !value.meta.reasoning_levels.is_empty() {
                let levels = &value.meta.reasoning_levels;
                reasoning_bar(reasoning_effort, levels, reasoning_label_width(levels))
            } else {
                String::new()
            };
            let capabilities = match (value.meta.supports_image == Some(true), value.meta.supports_audio == Some(true)) {
                (true, true) => "img  audio",
                (true, false) => "img",
                (false, true) => "audio",
                (false, false) => "",
            };
            let status = truncate_to_width(status, STATUS_WIDTH);
            Line::styled(
                format!(
                    "  {checkbox}{label:name_width$}{reasoning:reasoning_width$}{capabilities:CAPABILITY_WIDTH$}{status}"
                ),
                if value.is_disabled {
                    Style::from(theme.text_secondary)
                } else {
                    Style::from(theme.text_primary)
                },
            )
        });
        StatefulWidget::render(view.pane(" (no matches found)").scrollbar(), list_area, buf, selection);
        if let Some(error) = &self.validation_error {
            Paragraph::new(error.as_str())
                .style(theme.warning)
                .render(Rect::new(area.x, area.y + 2, area.width, 1), buf);
        }
    }

    pub(crate) fn take_changes(&mut self) -> Option<Vec<UiOutput>> {
        let invalid = self.reasoning_effort == Some(ReasoningEffort::Disabled)
            && self.values().any(|value| {
                self.selected_models.contains(&value.value)
                    && !value.meta.reasoning_levels.contains(&ReasoningEffort::Disabled)
            });
        if invalid {
            self.validation_error = Some("Cannot disable reasoning; choose Default or a supported level".to_string());
            return None;
        }
        Some(self.pending_changes().into_iter().map(UiOutput::ConfigChange).collect())
    }

    pub(crate) fn footer(&self) -> Vec<KeyHint> {
        vec![
            ("Enter", "toggle".into()),
            ("Tab", format!("effort: {}", ReasoningEffort::config_str(self.reasoning_effort)).into()),
            ("Esc", "done".into()),
        ]
    }
}

/// `values` grouped by provider, each provider placed where its first model was.
fn by_provider(values: &[LocalConfigValue]) -> Vec<Model> {
    let mut providers: Vec<(String, Vec<Model>)> = Vec::new();
    for value in values.iter().cloned() {
        let (key, label) = provider(&value);
        if let Some((_, models)) = providers.iter_mut().find(|(existing, _)| *existing == key) {
            let heading = models[0].heading.clone();
            models.push(Model { value, heading });
        } else {
            providers.push((key, vec![Model { value, heading: format!(" {label}") }]));
        }
    }
    providers.into_iter().flat_map(|(_, models)| models).collect()
}

/// Fully-unavailable providers arrive from the agent collapsed into one row
/// per provider, whose value carries this prefix.
const UNAVAILABLE_VALUE_PREFIX: &str = "__unavailable:";

fn provider(value: &LocalConfigValue) -> (String, String) {
    if let Some(group) = &value.group {
        return (group.to_lowercase(), group.clone());
    }
    if value.value.starts_with(UNAVAILABLE_VALUE_PREFIX) {
        return ("unavailable".to_string(), "Unavailable".to_string());
    }
    if let Some((label, _)) = name_parts(&value.name) {
        return (label.to_lowercase(), label.to_string());
    }

    let key = value.value.split_once(':').map_or("Other", |(provider, _)| provider);
    let mut chars = key.chars();
    let first = chars.next().map(char::to_uppercase).into_iter().flatten().collect::<String>();
    let label = format!("{first}{}", chars.as_str().to_lowercase());
    (key.to_lowercase(), label)
}

fn model_label(value: &LocalConfigValue) -> &str {
    name_parts(&value.name).map_or(value.name.as_str(), |(_, model)| model)
}

/// The provider and model halves of an agent-provided display name, whether it
/// is written "Anthropic / Opus" or `DeepSeek: DeepSeek-V3`.
fn name_parts(name: &str) -> Option<(&str, &str)> {
    name.split_once(" / ").or_else(|| name.split_once(": "))
}

fn labeled(label: &str, value: &str, theme: &Theme) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!(" {label}: "), theme.text_secondary),
        Span::styled(value.to_string(), theme.text_primary),
    ])
}
