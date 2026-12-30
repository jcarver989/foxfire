use crate::platform::PlatformError;
use crate::view::selection::scroll_direction;
mod form;
pub(crate) mod frame;
mod url;

use crate::renderer::DrawContext;
use crossterm::event::{Event, KeyEvent, MouseEventKind};
use foxfire_core::elicitation::{
    ElicitationAnswer, ElicitationId, FieldInput, FormField, FormFieldKind, PermissionChoice, SelectOption,
};
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Position, Rect};
use ratatui::widgets::Widget;

use self::form::{FormModal, Page};
use self::frame::{MODAL_VERTICAL_CHROME, ModalFrame};
use self::url::UrlModal;
use crate::surfaces::input::UiOutput;
use crate::theme::Theme;
use crate::view::widgets::{KeyHint, MODAL_HORIZONTAL_PADDING, key_hints, render_rows};
use crate::view::wrap::as_u16;

pub struct ElicitationModal {
    id: ElicitationId,
    kind: ModalKind,
}

enum ModalKind {
    /// A permission request is a form too: one question whose answers are the
    /// agent's choices.
    Form {
        form: FormModal,
        permission: bool,
    },
    Url(UrlModal),
}

impl ElicitationModal {
    pub fn form(id: ElicitationId, source: String, message: String, fields: Vec<FormField>) -> Self {
        Self { id, kind: ModalKind::Form { form: FormModal::new(source, message, fields), permission: false } }
    }

    pub fn url(id: ElicitationId, source: String, message: String, url: String) -> Self {
        Self { id, kind: ModalKind::Url(UrlModal::new(source, message, url)) }
    }

    pub fn permission(
        id: ElicitationId,
        title: String,
        description: Option<String>,
        options: Vec<PermissionChoice>,
    ) -> Self {
        let choices = options.into_iter().map(|choice| SelectOption { value: choice.id, title: choice.name }).collect();
        let field = FormField {
            name: "option".to_owned(),
            label: title,
            description,
            required: true,
            kind: FormFieldKind::Single(choices),
            default_input: FieldInput::Single(0),
        };
        let form = FormModal::new("Agent".to_owned(), String::new(), vec![field]);
        Self { id, kind: ModalKind::Form { form, permission: true } }
    }

    pub fn id(&self) -> ElicitationId {
        self.id
    }

    pub fn render_inline(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme) -> Option<Position> {
        let page = self.layout(theme, area.width);
        self.draw(page, area, buf)
    }

    fn layout(&self, theme: &Theme, width: u16) -> Page {
        match &self.kind {
            ModalKind::Form { form, .. } => form.layout(theme, width),
            ModalKind::Url(url) => url.body_lines(theme, width).into(),
        }
    }

    fn draw(&mut self, page: Page, area: Rect, buf: &mut Buffer) -> Option<Position> {
        match &mut self.kind {
            ModalKind::Form { form, .. } => form.draw(page, area, buf),
            ModalKind::Url(_) => {
                render_rows(page.rows.iter().map(|row| &row.line), area, buf);
                None
            }
        }
    }

    /// The rows [`Self::render_inline`] wants at `width`. A form lays out its
    /// own pages, so it takes whatever the host can spare.
    pub fn inline_height(&self, theme: &Theme, width: u16) -> u16 {
        match &self.kind {
            ModalKind::Form { .. } => u16::MAX,
            ModalKind::Url(_) => as_u16(self.layout(theme, width).rows.len()),
        }
    }

    /// The keys this request answers, for a host that draws its own footer.
    pub fn key_hints(&self) -> Vec<KeyHint> {
        match &self.kind {
            ModalKind::Form { form, .. } => form.hints(),
            ModalKind::Url(_) => url::HINTS.to_vec(),
        }
    }

    pub(crate) fn on_ui_event(&mut self, event: &Event) -> Option<UiOutput> {
        match event {
            Event::Key(key) => self.on_key(*key),
            Event::Paste(text) => {
                if let ModalKind::Form { form, .. } = &mut self.kind {
                    form.paste(text);
                }
                None
            }
            Event::Mouse(mouse) if mouse.kind != MouseEventKind::Moved => {
                if let ModalKind::Form { form, .. } = &mut self.kind {
                    match scroll_direction(mouse.kind) {
                        Some(direction) => form.vertical(direction),
                        None => form.click(mouse.column, mouse.row),
                    }
                }
                None
            }
            _ => None,
        }
    }

    /// The host's answer to [`HostCommand::OpenUrl`](crate::command::HostCommand::OpenUrl).
    pub(crate) fn on_url_opened(&mut self, result: Result<(), PlatformError>) -> Option<ElicitationAnswer> {
        match &mut self.kind {
            ModalKind::Url(url) => url.on_opened(result),
            ModalKind::Form { .. } => None,
        }
    }

    pub(crate) fn on_url_copied(&mut self, result: Result<(), PlatformError>) {
        if let ModalKind::Url(url) = &mut self.kind {
            url.on_copied(result);
        }
    }

    pub(crate) fn needs_mouse_capture(&self) -> bool {
        matches!(self.kind, ModalKind::Form { .. })
    }

    pub(crate) fn render(&mut self, area: Rect, buf: &mut Buffer, cx: &mut DrawContext<'_>) -> Option<Position> {
        // The modal hugs its content: wide enough to read, never more than a
        // fraction of the screen, and only as tall as the page it is asking
        // about (plus a scroll bar when a long page cannot fit).
        let width = area.width.min(76).min(area.width.saturating_mul(92) / 100);
        let content_width = width.saturating_sub(MODAL_HORIZONTAL_PADDING * 2);
        let page = self.layout(cx.theme, content_width);
        let height = as_u16(page.rows.len() + usize::from(MODAL_VERTICAL_CHROME))
            .min(area.height.saturating_mul(70) / 100)
            .clamp(3.min(area.height), area.height);
        let (title, server_name) = match &self.kind {
            ModalKind::Form { form, permission: true } => ("Permission", &form.server_name),
            ModalKind::Form { form, .. } => ("Request", &form.server_name),
            ModalKind::Url(url) => ("Authorization", &url.server_name),
        };
        let footer = key_hints(&self.key_hints(), cx.theme);
        let frame =
            ModalFrame::new(title, Some(footer), Constraint::Length(width), Constraint::Length(height), cx.theme)
                .title_right(server_name);
        let inner = frame.inner(area);
        (&frame).render(area, buf);
        self.draw(page, inner, buf)
    }

    fn on_key(&mut self, key: KeyEvent) -> Option<UiOutput> {
        match &mut self.kind {
            ModalKind::Url(url) => url.on_key(self.id, key),
            ModalKind::Form { form, .. } => form.on_key(key).map(|answer| self.output(answer)),
        }
    }

    fn output(&self, answer: ElicitationAnswer) -> UiOutput {
        let answer = match (&self.kind, answer) {
            (ModalKind::Form { form, permission: true }, ElicitationAnswer::Form(inputs)) => {
                form.permission_choice(&inputs).map_or(ElicitationAnswer::Cancel, ElicitationAnswer::Choose)
            }
            (_, answer) => answer,
        };
        UiOutput::AnswerElicitation { id: self.id, answer }
    }
}
