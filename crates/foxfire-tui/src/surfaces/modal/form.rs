use agent_client_protocol::v2::schema::ElicitationContentValue;
use crossterm::event::{KeyCode, KeyEvent};
use foxfire_core::elicitation::{
    ElicitationAnswer, FieldError, FieldInput, FormError, FormField, FormFieldKind, accept_content,
};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use std::ops::Range;
use unicode_width::UnicodeWidthStr;

use crate::theme::Theme;
use crate::view::edit_buffer::{EditBuffer, apply_edit_key, is_composed_char};
use crate::view::selection::{Direction, scroll_into_view, step_clamped};
use crate::view::widgets::{
    KeyHint, SCROLLBAR_WIDTH, render_rows, render_vertical_scrollbar, rows_and_track, visible_window,
};
use crate::view::wrap::{as_u16, wrap_line};

/// One question per page, with a tab strip tracking progress and a review
/// page at the end. Forms of a single field skip the chrome: the question and
/// its control stand alone and `Enter` submits.
pub(super) struct FormModal {
    pub(super) server_name: String,
    message: String,
    fields: Vec<Question>,
    /// The question on screen; [`Self::review`] is the summary page.
    page: usize,
    confirming_cancel: bool,
    validation_error: Option<FieldError>,
    /// First row of the page on screen.
    scroll: usize,
    /// Where the last frame drew which rows, so a click lands on the control
    /// the user actually pointed at.
    drawn: (Rect, Vec<Row>),
}

struct Question {
    field: FormField,
    control: Control,
    /// Whether the user answered, so tab state, the progress counter, and the
    /// discard guard can tell an answer from an untouched default.
    touched: bool,
}

/// What answers a question.
enum Control {
    Text(EditBuffer),
    /// The option at `cursor`, or with `checked` every option it flags, over
    /// which the cursor roams without answering. A boolean offers Yes and No.
    Choice {
        options: Vec<String>,
        cursor: usize,
        checked: Option<Vec<bool>>,
    },
}

/// The rows of one page, laid out once per frame to size the modal and to draw it.
#[derive(Default)]
pub(super) struct Page {
    pub(super) rows: Vec<Row>,
    width: u16,
    /// The row to keep in view while scrolling.
    focus: Option<usize>,
    /// Where the terminal cursor sits in the focused row.
    cursor_column: Option<usize>,
}

pub(super) struct Row {
    pub(super) line: Line<'static>,
    target: Target,
}

/// What clicking a row does.
enum Target {
    Nothing,
    Option(usize),
    Page(usize),
    /// The columns of each tab and the page it picks.
    Tabs(Vec<(Range<usize>, usize)>),
}

impl FormModal {
    pub(super) fn new(server_name: String, message: String, fields: Vec<FormField>) -> Self {
        Self {
            server_name,
            message,
            fields: fields.into_iter().map(Question::new).collect(),
            page: 0,
            confirming_cancel: false,
            validation_error: None,
            scroll: 0,
            drawn: (Rect::ZERO, Vec::new()),
        }
    }

    /// The summary page, which only a multi-question form has.
    fn review(&self) -> usize {
        self.fields.len()
    }

    fn wizard(&self) -> bool {
        self.fields.len() > 1
    }

    fn on_review(&self) -> bool {
        self.wizard() && self.page == self.review()
    }

    fn touched_count(&self) -> usize {
        self.fields.iter().filter(|field| field.touched).count()
    }

    pub(super) fn permission_choice(&self, inputs: &[FieldInput]) -> Option<String> {
        let [FieldInput::Single(index)] = inputs else { return None };
        Some(self.fields.first()?.field.kind.options().get(*index)?.value.clone())
    }

    /// Runs `edit` on the question on screen, which reports whether it answered,
    /// and retires any stale complaint about it if so.
    fn answer(&mut self, edit: impl FnOnce(&mut Question) -> bool) {
        if let Some(question) = self.fields.get_mut(self.page)
            && edit(question)
        {
            question.touched = true;
            self.validation_error = None;
        }
    }

    pub(super) fn on_key(&mut self, key: KeyEvent) -> Option<ElicitationAnswer> {
        // The guard swallows whatever answers it: `y`/`Esc` discard, anything
        // else goes back to the form without side effects.
        if self.confirming_cancel {
            self.confirming_cancel = false;
            return matches!(key.code, KeyCode::Esc | KeyCode::Char('y' | 'Y')).then_some(ElicitationAnswer::Cancel);
        }
        match key.code {
            KeyCode::Esc => return self.escape(),
            KeyCode::Enter if !self.wizard() || self.on_review() => return self.submit(),
            KeyCode::Enter | KeyCode::Tab => self.move_page(Direction::Forward),
            KeyCode::BackTab => self.move_page(Direction::Backward),
            KeyCode::Up | KeyCode::Left => self.vertical(Direction::Backward),
            KeyCode::Down | KeyCode::Right => self.vertical(Direction::Forward),
            _ => self.answer(|question| question.on_key(key)),
        }
        None
    }

    fn escape(&mut self) -> Option<ElicitationAnswer> {
        // Losing several answered questions to a stray Escape deserves one
        // confirmation; a form barely started goes immediately.
        self.confirming_cancel = self.touched_count() > 1;
        (!self.confirming_cancel).then_some(ElicitationAnswer::Cancel)
    }

    fn move_page(&mut self, direction: Direction) {
        let last = if self.wizard() { self.review() } else { 0 };
        self.goto_page(step_clamped(self.page, direction, 1, last));
    }

    fn goto_page(&mut self, page: usize) {
        self.page = page;
        self.validation_error = None;
        self.scroll = 0;
    }

    /// Vertical motion — an arrow key or a mouse wheel — belongs to the
    /// control in focus: it answers on a choice page and walks questions
    /// everywhere else.
    pub(super) fn vertical(&mut self, direction: Direction) {
        if let Some(Question { control: Control::Choice { .. }, .. }) = self.fields.get(self.page) {
            self.answer(|question| question.step(direction));
        } else {
            self.move_page(direction);
        }
    }

    pub(super) fn paste(&mut self, text: &str) {
        self.answer(|question| question.edit(|buffer| buffer.insert_paste(text)));
    }

    /// Focuses whatever the pointer lands on: a tab cell picks its page, an
    /// option row answers, a review row reopens its question.
    pub(super) fn click(&mut self, column: u16, row: u16) {
        let (area, rows) = &self.drawn;
        if row >= area.bottom() {
            return;
        }
        let Some(row) = row.checked_sub(area.y).and_then(|row| rows.get(self.scroll + usize::from(row))) else {
            return;
        };
        match &row.target {
            Target::Nothing => {}
            &Target::Option(option) => self.answer(|question| question.pick(option)),
            &Target::Page(page) => self.goto_page(page),
            Target::Tabs(tabs) => {
                let hit = column.checked_sub(area.x).map(usize::from);
                let tab = tabs.iter().find(|(columns, _)| hit.is_some_and(|column| columns.contains(&column)));
                if let Some(&(_, page)) = tab {
                    self.goto_page(page);
                }
            }
        }
    }

    fn submit(&mut self) -> Option<ElicitationAnswer> {
        match accept_content(self.fields.iter().map(|question| (&question.field, question.input()))) {
            Ok(answer) => Some(answer),
            Err(FormError { index, error }) => {
                // Send the user to the first thing standing between them and
                // submitting, with the complaint right beside it.
                self.goto_page(index);
                self.validation_error = Some(error);
                None
            }
        }
    }

    /// The keys this page answers, for whichever footer is drawing them.
    pub(super) fn hints(&self) -> Vec<KeyHint> {
        if self.confirming_cancel {
            return vec![("y", "discard".into()), ("n", "keep".into())];
        }
        let mut hints: Vec<KeyHint> = Vec::new();
        match self.fields.get(self.page).map(|question| &question.control) {
            Some(Control::Choice { checked: Some(_), .. }) => {
                hints.extend([("↑↓", "move".into()), ("Space", "toggle".into())]);
            }
            Some(Control::Choice { .. }) if self.wizard() => {
                hints.extend([("↑↓", "choose".into()), ("1-9", "pick".into())]);
            }
            Some(Control::Choice { .. }) => hints.push(("↑↓", "choose".into())),
            Some(Control::Text(_)) | None => {}
        }
        if !self.wizard() || self.on_review() {
            hints.push(("Enter", "submit".into()));
        } else {
            let enter = if self.page + 1 == self.review() { "review" } else { "next" };
            hints.extend([("Tab", "next".into()), ("Enter", enter.into())]);
        }
        hints.push(("Esc", "cancel".into()));
        hints
    }

    /// The current page as it is drawn in an area `width` columns wide.
    pub(super) fn layout(&self, theme: &Theme, width: u16) -> Page {
        let mut page = Page { width: width.saturating_sub(SCROLLBAR_WIDTH + INDENT), ..Page::default() };

        if !self.message.is_empty() {
            page.text(Line::styled(self.message.clone(), (theme.heading, Modifier::BOLD)));
        }
        if self.wizard() {
            page.blank();
            self.tab_strip(theme, &mut page);
            page.blank();
        }
        if self.on_review() {
            self.review_rows(theme, &mut page);
        } else if let Some(question) = self.fields.get(self.page) {
            question.rows(theme, &mut page);
        }
        if let Some(error) = &self.validation_error {
            page.blank();
            page.text(Line::styled(error.to_string(), theme.error));
        }
        if self.confirming_cancel {
            page.blank();
            page.text(Line::from(vec![
                Span::styled(format!("Discard {} answers?", self.touched_count()), theme.warning),
                Span::styled("  y discard · any other key keep", theme.muted),
            ]));
        }
        page.blank();
        page
    }

    fn review_rows(&self, theme: &Theme, page: &mut Page) {
        page.blank();
        page.text(Line::styled("Review your answers", (theme.text_primary, Modifier::BOLD)));
        page.blank();

        let label_width = self.fields.iter().map(|question| question.field.label.width()).max().unwrap_or(0);
        let label_width = label_width.min(usize::from(page.width) * 2 / 5);
        for (index, question) in self.fields.iter().enumerate() {
            let value = question.field.display_value(&question.input());
            let value = if value.is_empty() { "—".to_string() } else { value };
            let color = if question.value().is_err() { theme.error } else { theme.text_primary };
            let label = Span::styled(format!("{:<label_width$}  ", question.field.label), theme.text_secondary);
            for line in hanging_lines(label, Span::styled(value, color), page.width) {
                page.push(line, Target::Page(index));
            }
        }
    }

    /// The tab strip: every page a same-width cell on one grid, the current
    /// page filled with the accent, answered pages brighter than untouched
    /// ones, and the progress counter right-aligned in whatever is left.
    fn tab_strip(&self, theme: &Theme, page: &mut Page) {
        const TITLED_CELL_LIMIT: usize = 6;
        /// Columns a cut end's ellipsis and the space beside it take.
        const CUT: usize = 2;

        let pages = self.fields.len();
        let counter = format!("{} / {pages}", self.touched_count());
        let available = usize::from(page.width);
        let show_counter = counter.width() + 1 < available;
        let budget = if show_counter { available - counter.width() - 1 } else { available };

        let cell_width = |labels: &[String]| labels.iter().map(|label| label.width()).max().unwrap_or(0).max(1) + 2;
        let strip_width = |cell: usize| pages + (pages + 1) * cell;
        let mut labels: Vec<_> = self.fields.iter().map(|question| question.field.label.clone()).collect();
        if pages > TITLED_CELL_LIMIT || strip_width(cell_width(&labels)) > budget {
            labels = (1..=pages).map(|number| number.to_string()).collect();
        }
        let cell = cell_width(&labels);
        labels.push("✓".to_string());

        // Keep the current page in view with a neighbour either side when the
        // budget allows, marking both cut ends with an ellipsis.
        let shown = if strip_width(cell) <= budget {
            0..pages + 1
        } else {
            let capacity = ((budget.saturating_sub(2 * CUT) + 1) / (cell + 1)).clamp(1, pages + 1);
            let start = self.page.saturating_sub(capacity / 2).min(pages + 1 - capacity);
            start..start + capacity
        };

        let left = if shown.start > 0 { CUT } else { 0 };
        let cut_right = shown.end <= pages;
        let label_width = cell - 2;
        let mut spans = vec![Span::styled(if left > 0 { "… " } else { "" }, theme.muted)];
        let mut tabs = Vec::new();
        for (index, tab) in shown.enumerate() {
            let question = self.fields.get(tab);
            let style = if tab == self.page {
                Style::from((theme.background, theme.accent, Modifier::BOLD))
            } else if question.is_some_and(|question| question.value().is_err()) {
                Style::from(theme.error)
            } else if question.is_some_and(|question| question.touched) {
                Style::from(theme.text_secondary)
            } else {
                Style::from(theme.muted)
            };
            if index > 0 {
                spans.push(Span::raw(" "));
            }
            spans.push(Span::styled(format!(" {:^label_width$} ", labels[tab]), style));
            let column = left + index * (cell + 1);
            tabs.push((column..column + cell, tab));
        }
        if cut_right {
            spans.push(Span::styled(" …", theme.muted));
        }
        if show_counter {
            let used: usize = spans.iter().map(Span::width).sum();
            let rest = available.saturating_sub(used).max(counter.width() + 1);
            spans.push(Span::styled(format!("{counter:>rest$}"), theme.muted));
        }
        page.push(Line::from(spans), Target::Tabs(tabs));
    }

    pub(super) fn draw(&mut self, page: Page, area: Rect, buf: &mut Buffer) -> Option<Position> {
        let (rows_area, track_area) = rows_and_track(area, true);
        let area =
            Rect { x: rows_area.x.saturating_add(INDENT), width: rows_area.width.saturating_sub(INDENT), ..rows_area };
        let height = usize::from(area.height);
        let len = page.rows.len();
        self.scroll = page
            .focus
            .map_or(self.scroll, |focus| scroll_into_view(self.scroll, focus, height))
            .min(len.saturating_sub(height));

        render_rows(page.rows.iter().skip(self.scroll).map(|row| &row.line), area, buf);
        if len > height {
            render_vertical_scrollbar(track_area, buf, len, self.scroll);
        }
        self.drawn = (area, page.rows);

        let y = page.focus?.checked_sub(self.scroll).filter(|y| *y < height)?;
        Some(Position::new(area.x.saturating_add(as_u16(page.cursor_column?)), area.y + as_u16(y)))
    }
}

/// Columns between the modal's edge and the page, level with its title.
const INDENT: u16 = 1;

impl Page {
    fn push(&mut self, line: Line<'static>, target: Target) {
        self.rows.push(Row { line, target });
    }

    fn text(&mut self, line: Line<'static>) {
        for line in wrap_line(line, self.width) {
            self.push(line, Target::Nothing);
        }
    }

    fn blank(&mut self) {
        self.push(Line::default(), Target::Nothing);
    }
}

impl From<Vec<Line<'static>>> for Page {
    fn from(lines: Vec<Line<'static>>) -> Self {
        let rows = lines.into_iter().map(|line| Row { line, target: Target::Nothing }).collect();
        Self { rows, ..Self::default() }
    }
}

impl Question {
    fn new(field: FormField) -> Self {
        let choice = |cursor, checked| {
            let options = match &field.kind {
                FormFieldKind::Boolean => vec!["Yes".to_string(), "No".to_string()],
                kind => kind.options().iter().map(|option| option.title.clone()).collect(),
            };
            Control::Choice { options, cursor, checked }
        };
        let control = match &field.default_input {
            FieldInput::Text(text) => Control::Text(EditBuffer::new(text.clone())),
            FieldInput::Boolean(yes) => choice(usize::from(!yes), None),
            FieldInput::Single(chosen) => choice(*chosen, None),
            FieldInput::Multi(checked) => choice(0, Some(checked.clone())),
        };
        Self { field, control, touched: false }
    }

    fn input(&self) -> FieldInput {
        match &self.control {
            Control::Text(buffer) => FieldInput::Text(buffer.text().to_string()),
            Control::Choice { checked: Some(checked), .. } => FieldInput::Multi(checked.clone()),
            Control::Choice { cursor, .. } if self.is_boolean() => FieldInput::Boolean(*cursor == 0),
            Control::Choice { cursor, .. } => FieldInput::Single(*cursor),
        }
    }

    fn value(&self) -> Result<Option<ElicitationContentValue>, FieldError> {
        self.field.value(&self.input())
    }

    fn is_boolean(&self) -> bool {
        self.field.kind == FormFieldKind::Boolean
    }

    fn on_key(&mut self, key: KeyEvent) -> bool {
        let (cursor, checked) = match &mut self.control {
            Control::Text(_) => {
                return self.edit(|buffer| {
                    apply_edit_key(buffer, key);
                });
            }
            Control::Choice { cursor, checked, .. } => (*cursor, checked),
        };
        match key.code {
            _ if is_composed_char(key) => false,
            KeyCode::Char(' ') if checked.is_some() => self.pick(cursor),
            KeyCode::Char('a' | 'A') if let Some(checked) = checked => {
                let all = !checked.is_empty() && checked.iter().all(|flag| *flag);
                checked.fill(!all);
                true
            }
            KeyCode::Char(digit @ '1'..='9') => self.pick(usize::from(digit as u8 - b'1')),
            _ => false,
        }
    }

    /// Edits a text answer; reports whether the text changed.
    fn edit(&mut self, edit: impl FnOnce(&mut EditBuffer)) -> bool {
        let Control::Text(buffer) = &mut self.control else { return false };
        let before = buffer.text().len();
        edit(buffer);
        buffer.text().len() != before
    }

    /// Steps a choice control's cursor; reports whether the answer moved with
    /// it, since a multi-select's cursor roams without answering.
    fn step(&mut self, direction: Direction) -> bool {
        let is_boolean = self.is_boolean();
        let Control::Choice { options, cursor, checked } = &mut self.control else { return false };
        let Some(last) = options.len().checked_sub(1) else { return false };
        // Yes/No is a pair: any step flips it.
        *cursor = if is_boolean { last - *cursor } else { step_clamped(*cursor, direction, 1, last) };
        checked.is_none()
    }

    /// Picks `index` outright: single answers jump to it, multi-selects land
    /// their cursor on it and toggle it, so a number key always does what it
    /// shows. Reports whether the answer changed.
    fn pick(&mut self, index: usize) -> bool {
        let Control::Choice { options, cursor, checked } = &mut self.control else { return false };
        if index >= options.len() {
            return false;
        }
        let moved = *cursor != index;
        *cursor = index;
        let Some(checked) = checked else { return moved };
        if let Some(flag) = checked.get_mut(index) {
            flag.toggle();
        }
        true
    }

    /// The question on screen: its label (marked when required), its
    /// description, and the control that answers it.
    fn rows(&self, theme: &Theme, page: &mut Page) {
        page.blank();
        let mut headline = Line::styled(self.field.label.clone(), (theme.text_primary, Modifier::BOLD));
        if self.field.required {
            headline.spans.push(Span::styled(" *", theme.error));
        }
        page.text(headline);
        if let Some(description) = &self.field.description {
            page.text(Line::styled(description.clone(), theme.muted));
        }
        page.blank();
        match &self.control {
            Control::Text(buffer) => input_rows(buffer, theme, page),
            Control::Choice { options, cursor, checked } => {
                option_rows(options, *cursor, checked.as_deref(), theme, page);
            }
        }
    }
}

/// The option rows of a choice page: an ordinal column, the checkbox column
/// for multi-selects, and the cursor row filled with the accent across the
/// full grid width.
fn option_rows(options: &[String], cursor: usize, checked: Option<&[bool]>, theme: &Theme, page: &mut Page) {
    let highlight = Style::from((theme.background, theme.accent, Modifier::BOLD));
    let number_width = options.len().to_string().len();
    for (index, title) in options.iter().enumerate() {
        let (row_style, number_style, title_style) = if index == cursor {
            page.focus = Some(page.rows.len());
            (highlight, highlight, highlight)
        } else {
            (Style::default(), theme.muted.into(), theme.text_primary.into())
        };
        let checkbox = checked.map_or("", |checked| if checked.get(index) == Some(&true) { "[x] " } else { "[ ] " });
        let number = Span::styled(format!("{:>number_width$}  ", index + 1), number_style);
        for line in hanging_lines(number, Span::styled(format!("{checkbox}{title}"), title_style), page.width) {
            page.push(line.style(row_style), Target::Option(index));
        }
    }
}

/// A text or number answer: an inset one-line input with a real terminal
/// cursor, sized to the page.
fn input_rows(buffer: &EditBuffer, theme: &Theme, page: &mut Page) {
    let rule = "─".repeat(usize::from(page.width.saturating_sub(2)));
    let content = usize::from(page.width.saturating_sub(4));
    let (visible, cursor_column) = visible_window(buffer, content.max(1));
    let padding = " ".repeat(content.saturating_sub(visible.width()));

    page.push(Line::styled(format!("╭{rule}╮"), theme.muted), Target::Nothing);
    page.focus = Some(page.rows.len());
    page.cursor_column = Some(2 + cursor_column);
    let input = Line::from(vec![
        Span::styled("│ ", theme.muted),
        Span::styled(format!("{visible}{padding}"), (theme.text_primary, theme.code_bg)),
        Span::styled(" │", theme.muted),
    ]);
    page.push(input, Target::Nothing);
    page.push(Line::styled(format!("╰{rule}╯"), theme.muted), Target::Nothing);
}

/// `prefix` followed by `tail`, wrapped onto rows aligned under where the tail
/// began.
fn hanging_lines(prefix: Span<'static>, tail: Span<'static>, width: u16) -> Vec<Line<'static>> {
    let indent = " ".repeat(prefix.width());
    let mut lines = wrap_line(Line::from(tail), width.saturating_sub(as_u16(prefix.width())));
    for line in &mut lines[1..] {
        line.spans.insert(0, Span::raw(indent.clone()));
    }
    lines[0].spans.insert(0, prefix);
    lines
}
