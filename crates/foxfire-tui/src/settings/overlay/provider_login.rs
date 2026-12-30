use super::summarize;
use crate::surfaces::input::{UiOutput, one};
use crate::theme::Theme;
use crate::view::filterable_list::FilterableList;
use crate::view::selection::Nav;
use agent_client_protocol::v2::schema::{AuthMethod, AuthState, AuthStatusResponse};
use clankerdiff_ui_core::PickerOption;
use crossterm::event::Event;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::Line;
use ratatui::widgets::StatefulWidget;

/// Provider authentication status, with a login action per provider.
pub(super) struct ProviderLoginPane {
    entries: FilterableList<ProviderLoginEntry>,
}

#[derive(Clone)]
pub(crate) struct ProviderLoginEntry {
    pub(crate) method_id: String,
    name: String,
    pub(crate) status: ProviderLoginStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProviderLoginStatus {
    Available,
    Authenticating,
    LoggedIn,
    Failed,
}

impl ProviderLoginPane {
    pub(super) fn new(entries: Vec<ProviderLoginEntry>) -> Self {
        Self { entries: FilterableList::new(entries, |entry| PickerOption::new(&entry.name)) }
    }

    pub(crate) fn on_ui_event(&mut self, event: &Event) -> Vec<UiOutput> {
        let (Nav::Activate | Nav::Clicked) = self.entries.on_nav_event(event) else {
            return Vec::new();
        };
        let entry = self.entries.selected_entry().filter(|entry| entry.status != ProviderLoginStatus::Authenticating);
        one(entry.map(|entry| UiOutput::AuthenticateProvider(entry.method_id.clone())))
    }

    pub(super) fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        let (view, selection) = self.entries.view(theme, |entry| {
            let (indicator, detail, style) = match entry.status {
                ProviderLoginStatus::Available => ("→", "log in", theme.text_primary),
                ProviderLoginStatus::Authenticating => ("⏳", "authenticating...", theme.warning),
                ProviderLoginStatus::LoggedIn => ("✓", "logged in", theme.success),
                ProviderLoginStatus::Failed => ("✗", "login failed", theme.error),
            };
            Line::styled(format!(" {}  {indicator} {detail}", entry.name), style)
        });
        let view = view.pane(" (no login methods)").highlight_style((theme.background, theme.warning));
        StatefulWidget::render(view, area, buf, selection);
    }

    pub(crate) fn refresh(&mut self, providers: &[ProviderLoginEntry]) {
        self.entries.replace_entries(providers.to_vec(), |entry| entry.method_id.clone());
    }
}

pub(crate) fn build_provider_login_entries(methods: &[AuthMethod]) -> Vec<ProviderLoginEntry> {
    methods
        .iter()
        .map(|method| ProviderLoginEntry {
            method_id: method.method_id().0.to_string(),
            name: method.name().to_string(),
            status: ProviderLoginStatus::Available,
        })
        .collect()
}

pub(super) fn summary(status: Option<&AuthStatusResponse>, entries: &[ProviderLoginEntry]) -> String {
    if entries.iter().any(|entry| entry.status == ProviderLoginStatus::Authenticating) {
        return "authenticating".to_string();
    }
    match status {
        Some(status) if !status.accounts.is_empty() => {
            let labels: Vec<&str> = status.accounts.iter().map(|account| account.label.as_str()).collect();
            format!("signed in: {}", labels.join(", "))
        }
        Some(status) => state_label(&status.state).to_string(),
        None => {
            let count = |status: ProviderLoginStatus| entries.iter().filter(|entry| entry.status == status).count();
            summarize(
                &[(count(ProviderLoginStatus::LoggedIn), "logged in"), (count(ProviderLoginStatus::Failed), "failed")],
                "log in",
            )
        }
    }
}

fn state_label(state: &AuthState) -> &'static str {
    match state {
        AuthState::Authenticated => "signed in",
        AuthState::Unauthenticated => "not signed in",
        AuthState::NotRequired => "no login needed",
        _ => "unknown",
    }
}
