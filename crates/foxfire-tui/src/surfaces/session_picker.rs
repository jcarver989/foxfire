use crate::renderer::DrawContext;
use crate::surfaces::input::{UiOutput, one};
use crate::theme::Theme;
use crate::view::filterable_list::FilterableList;
use crate::view::selection::Nav;
use crate::view::wrap::truncate_to_width;
use agent_client_protocol::v2::schema::{self as acp, SessionId};
use clankerdiff_ui_core::PickerOption;
use crossterm::event::Event;
use foxfire_acp::client::AcpClientError;
use foxfire_core::aether::{SessionPreviewResponse, SessionPreviewRole};
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph, Widget};
use std::collections::HashMap;

/// Picker for resuming a previous session, with an optional preview pane.
pub struct SessionPicker {
    sessions: FilterableList<acp::SessionInfo>,
    preview_enabled: bool,
    previews: HashMap<String, PreviewState>,
}

/// Below this width the preview pane is dropped and the list gets the full area.
const PREVIEW_MIN_WIDTH: u16 = 96;

enum PreviewState {
    Loading,
    Loaded(SessionPreviewResponse),
    Error(AcpClientError),
}

impl SessionPicker {
    pub fn new(sessions: Vec<acp::SessionInfo>, preview_enabled: bool) -> Self {
        Self {
            sessions: FilterableList::new(sessions, |session| {
                PickerOption::new(format!("{} {}", session.title.as_deref().unwrap_or(""), session.cwd.0.display()))
            }),
            preview_enabled,
            previews: HashMap::new(),
        }
    }

    pub fn on_preview(&mut self, session_id: &SessionId, result: Result<SessionPreviewResponse, AcpClientError>) {
        let preview = result.map_or_else(PreviewState::Error, PreviewState::Loaded);
        self.previews.insert(session_id.to_string(), preview);
    }

    /// Marks the selected session's preview as in-flight and returns the session
    /// to fetch, or nothing when it is already loading or cached.
    pub fn preview_request(&mut self) -> Option<SessionId> {
        let session_id = self.sessions.selected_entry().filter(|_| self.preview_enabled)?.session_id.clone();
        if self.previews.contains_key(&*session_id.0) {
            return None;
        }
        self.previews.insert(session_id.to_string(), PreviewState::Loading);
        Some(session_id)
    }

    fn render_list(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        self.sessions.render_pane("Sessions", "  (no matching sessions)", area, buf, theme, |session| {
            let name = session
                .title
                .as_deref()
                .unwrap_or_else(|| session.cwd.0.file_name().map_or("?", |name| name.to_str().unwrap_or("?")));
            let cwd = session
                .cwd
                .0
                .file_name()
                .map_or_else(|| session.cwd.0.display().to_string(), |name| name.to_string_lossy().into_owned());
            Line::styled(format!("  {}  {cwd}", truncate_to_width(name, 48)), theme.text_secondary)
        });
    }

    fn render_preview(&self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        let block = Block::bordered().title(" Preview ").style(theme.text_primary);
        let Some(session) = self.sessions.selected_entry() else {
            block.render(area, buf);
            return;
        };
        let muted = Style::from(theme.muted);
        let mut lines = vec![
            Line::styled(format!(" Title: {}", session.title.as_deref().unwrap_or("(untitled)")), theme.text_primary),
            Line::styled(format!(" Path: {}", session.cwd.0.display()), muted),
        ];

        if let Some(timestamp) = &session.updated_at {
            lines.push(Line::styled(format!(" Updated: {timestamp}"), muted));
        }

        match self.previews.get(session.session_id.0.as_ref()) {
            None => {}
            Some(PreviewState::Loading) => lines.push(Line::styled(" Loading preview...", muted)),
            Some(PreviewState::Error(error)) => {
                lines.push(Line::styled(format!(" Error: {error}"), theme.error));
            }
            Some(PreviewState::Loaded(preview)) => {
                lines.push(Line::styled(
                    format!(
                        " Model: {}  Mode: {}",
                        preview.model,
                        preview.selected_mode.as_deref().unwrap_or("default")
                    ),
                    muted,
                ));
                if preview.tool_call_count > 0 {
                    lines.push(Line::styled(format!(" Tool calls: {}", preview.tool_call_count), muted));
                }
                lines.push(Line::raw(""));
                for turn in &preview.transcript {
                    let role = match turn.role {
                        SessionPreviewRole::User => "user",
                        SessionPreviewRole::Assistant => "assistant",
                    };
                    lines.push(Line::from(vec![
                        Span::styled(format!(" {role}: "), theme.accent),
                        Span::styled(turn.text.clone(), theme.text_secondary),
                    ]));
                }
                if preview.truncated {
                    lines.push(Line::styled(" ... preview truncated", muted));
                }
            }
        }

        Paragraph::new(lines).block(block).render(area, buf);
    }

    pub(crate) fn on_ui_event(&mut self, event: &Event) -> Vec<UiOutput> {
        match self.sessions.on_nav_event(event) {
            Nav::Close => vec![UiOutput::Close],
            Nav::Activate => self.activate(),
            Nav::Moved | Nav::Clicked => one(self.preview_request().map(UiOutput::PreviewSession)),
            Nav::Unhandled => Vec::new(),
        }
    }

    fn activate(&mut self) -> Vec<UiOutput> {
        one(self.sessions.selected_entry().map(|session| UiOutput::ResumeSession {
            session_id: SessionId::new(session.session_id.0.to_string()),
            cwd: session.cwd.0.clone(),
        }))
    }

    pub(crate) fn render(&mut self, area: Rect, buf: &mut Buffer, cx: &mut DrawContext<'_>) -> Option<Position> {
        if self.sessions.is_empty() {
            Paragraph::new("  No previous sessions found")
                .style(cx.theme.muted)
                .block(Block::bordered().title(" Sessions ").style(cx.theme.text_primary))
                .render(area, buf);
            return None;
        }
        if area.width >= PREVIEW_MIN_WIDTH {
            let [list_area, preview_area] =
                Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)]).areas(area);
            self.render_list(list_area, buf, cx.theme);
            self.render_preview(preview_area, buf, cx.theme);
        } else {
            self.render_list(area, buf, cx.theme);
        }
        None
    }
}
