use agent_client_protocol::v2::schema::ElicitationContentValue;
use crossterm::event::{KeyCode, KeyEvent};
use foxfire_core::elicitation::{
    ElicitationAnswer, FieldError, FieldInput, FormError, FormField, SelectOption, accept_content,
};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use crate::theme::Theme;
use crate::view::edit_buffer::is_composed_char;
use crate::view::edit_buffer::{EditBuffer, apply_edit_key};
use crate::view::selection::{Direction, scroll_into_view, step_clamped};
use crate::view::widgets::{KeyHint, render_rows, render_vertical_scrollbar, rows_and_track, visible_window};
use crate::view::wrap::{as_u16, fit_line, wrap_line};

/// One question per page, with a tab strip tracking progress and a review
/// page at the end. Forms of a single field skip the chrome: the question and
/// its control stand alone and `Enter` submits.
pub(super) struct FormModal {
    server_name: String,
    message: String,
    fields: Vec<Question>,
    /// The question on screen; [`Self::review`] is the summary page.
    page: usize,
    confirming_cancel: bool,
    validation_error: Option<FieldError>,
    body: BodyView,
}

/// The scrolling middle of the modal, where the page is drawn.
///
/// A frame records what it laid out here, so a click lands on the control the
/// user actually pointed at and the next frame scrolls against rows that
/// really exist — neither has to recompute how tall a row was drawn.
#[derive(Default)]
struct BodyView {
    /// First body row on screen.
    scroll: usize,
    /// Where the rows were drawn, for hit-testing a click.
    area: Rect,
    /// What each rendered row is: only option and review rows answer a click,
    /// everything else is padding, headings, descriptions, the tab strip, and
    /// input borders.
    rows: Vec<RowSite>,
    /// Where each tab cell was drawn and the page it picks, so a click can
    /// jump between questions.
    strip: Vec<(Rect, usize)>,
}

#[derive(Clone, Copy)]
enum RowSite {
    Inert,
    Option { option: usize },
    Review { field: usize },
}

struct Question {
    field: FormField,
    input: FieldInput,
    /// Where a text answer is edited; `input` mirrors its text.
    editor: EditBuffer,
    /// The focused row of a multi-select, which roams without answering.
    multi_cursor: usize,
    /// Whether the user answered, so tab state, the progress counter, and the
    /// discard guard can tell an answer from an untouched default.
    touched: bool,
}

/// The rows of one page, with everything a click or the terminal cursor needs
/// to know about where they landed.
#[derive(Default)]
struct PageRows {
    lines: Vec<Line<'static>>,
    sites: Vec<RowSite>,
    /// Row index of the tab strip, with each cell's column and page.
    strip: Option<(usize, Vec<TabCell>)>,
    /// Row index of the input's text row, with the cursor column inside it.
    input: Option<(usize, usize)>,
    /// The row to keep in view while scrolling.
    focus: Option<usize>,
}

#[derive(Clone, Copy)]
struct TabCell {
    page: usize,
    column: u16,
    width: u16,
}

impl PageRows {
    fn row(&mut self, line: Line<'static>) {
        self.site(line, RowSite::Inert);
    }

    fn site(&mut self, line: Line<'static>, site: RowSite) {
        self.lines.push(line);
        self.sites.push(site);
    }

    fn blank(&mut self) {
        self.row(Line::raw(""));
    }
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
            body: BodyView::default(),
        }
    }

    pub(super) fn server_name(&self) -> &str {
        &self.server_name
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

    fn last_page(&self) -> usize {
        if self.wizard() { self.review() } else { 0 }
    }

    fn choice_page(&self) -> bool {
        self.fields.get(self.page).is_some_and(|question| !matches!(question.input, FieldInput::Text(_)))
    }

    fn multi_page(&self) -> bool {
        self.fields.get(self.page).is_some_and(|question| matches!(question.input, FieldInput::Multi(_)))
    }

    fn focused(&mut self) -> Option<&mut Question> {
        self.fields.get_mut(self.page)
    }

    /// Marks the focused field answered and retires any stale complaint
    /// about it.
    fn touch(&mut self) {
        if let Some(field) = self.fields.get_mut(self.page) {
            field.touched = true;
        }
        self.validation_error = None;
    }

    fn touched_count(&self) -> usize {
        self.fields.iter().filter(|field| field.touched).count()
    }

    pub(super) fn permission_choice(&self, inputs: &[FieldInput]) -> Option<String> {
        let [FieldInput::Single(index)] = inputs else { return None };
        Some(self.fields.first()?.field.kind.options().get(*index)?.value.clone())
    }

    fn answer(&mut self, edit: impl FnOnce(&mut Question) -> bool) -> Option<ElicitationAnswer> {
        if self.focused().is_some_and(edit) {
            self.touch();
        }
        None
    }

    pub(super) fn on_key(&mut self, key: KeyEvent) -> Option<ElicitationAnswer> {
        // The guard swallows whatever answers it: `y`/`Esc` discard, anything
        // else goes back to the form without side effects.
        if self.confirming_cancel {
            self.confirming_cancel = false;
            return match key.code {
                KeyCode::Esc | KeyCode::Char('y' | 'Y') => Some(ElicitationAnswer::Cancel),
                _ => None,
            };
        }
        match key.code {
            KeyCode::Esc => self.escape(),
            KeyCode::Enter => self.advance(),
            KeyCode::Tab => {
                self.move_page(Direction::Forward);
                None
            }
            KeyCode::BackTab => {
                self.move_page(Direction::Backward);
                None
            }
            KeyCode::Up | KeyCode::Left => self.vertical(Direction::Backward),
            KeyCode::Down | KeyCode::Right => self.vertical(Direction::Forward),
            KeyCode::Char(' ') if !is_composed_char(key) => self.answer(Question::toggle_at_cursor),
            KeyCode::Char('a' | 'A') if !is_composed_char(key) && self.multi_page() => {
                self.answer(Question::select_all)
            }
            KeyCode::Char(digit @ '1'..='9') if !is_composed_char(key) && self.choice_page() => self.pick_digit(digit),
            _ => self.type_key(key),
        }
    }

    fn escape(&mut self) -> Option<ElicitationAnswer> {
        // Losing several answered questions to a stray Escape deserves one
        // confirmation; a form barely started goes immediately.
        if self.touched_count() > 1 {
            self.confirming_cancel = true;
            None
        } else {
            Some(ElicitationAnswer::Cancel)
        }
    }

    fn advance(&mut self) -> Option<ElicitationAnswer> {
        if self.wizard() && self.page < self.review() {
            self.move_page(Direction::Forward);
            return None;
        }
        self.submit()
    }

    fn move_page(&mut self, direction: Direction) {
        self.goto_page(step_clamped(self.page, direction, 1, self.last_page()));
    }

    fn goto_page(&mut self, page: usize) {
        self.page = page;
        self.validation_error = None;
        self.body.scroll = 0;
    }

    /// Vertical motion — an arrow key or a mouse wheel — belongs to the
    /// control in focus: it answers on a choice page and walks questions
    /// everywhere else.
    pub(super) fn vertical(&mut self, direction: Direction) -> Option<ElicitationAnswer> {
        if self.choice_page() {
            return self.answer(|question| question.step(direction));
        }
        self.move_page(direction);
        None
    }

    fn pick_digit(&mut self, digit: char) -> Option<ElicitationAnswer> {
        let index = (digit.to_digit(10).unwrap_or(1) - 1) as usize;
        self.answer(|question| question.pick(index))
    }

    fn type_key(&mut self, key: KeyEvent) -> Option<ElicitationAnswer> {
        self.answer(|question| {
            question.edit(|buffer| {
                apply_edit_key(buffer, key);
            })
        })
    }

    pub(super) fn paste(&mut self, text: &str) {
        self.answer(|question| question.edit(|buffer| buffer.insert_paste(text)));
    }

    /// Focuses whatever the pointer lands on: a tab cell picks its page, an
    /// option row answers, a review row reopens its question.
    pub(super) fn click(&mut self, column: u16, row: u16) {
        if let Some(page) =
            self.body.strip.iter().find_map(|(cell, page)| cell.contains(Position::new(column, row)).then_some(*page))
        {
            self.goto_page(page);
            return;
        }
        let Some(site) = self.site_at(row) else { return };
        match site {
            RowSite::Option { option } => {
                self.answer(|question| question.pick(option));
            }
            RowSite::Review { field } => self.goto_page(field),
            RowSite::Inert => {}
        }
    }

    fn site_at(&self, row: u16) -> Option<RowSite> {
        let area = self.body.area;
        if row < area.y || row >= area.bottom() {
            return None;
        }
        self.body.rows.get(self.body.scroll + usize::from(row - area.y)).copied()
    }

    fn submit(&mut self) -> Option<ElicitationAnswer> {
        match accept_content(self.fields.iter().map(|question| (&question.field, question.input.clone()))) {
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
        let enter = if self.on_review() || !self.wizard() {
            "submit"
        } else if self.page + 1 == self.review() {
            "review"
        } else {
            "next"
        };
        let mut hints = Vec::new();
        if self.choice_page() {
            hints.push(("↑↓", if self.multi_page() { "move" } else { "choose" }.into()));
            if self.multi_page() {
                hints.push(("Space", "toggle".into()));
            } else if self.wizard() {
                hints.push(("1-9", "pick".into()));
            }
        }
        if self.wizard() && !self.on_review() {
            hints.push(("Tab", "next".into()));
        }
        hints.push(("Enter", enter.into()));
        hints.push(("Esc", "cancel".into()));
        hints
    }

    /// The rows the current page wants at `width`, for drawing and for
    /// measuring the modal around them.
    fn page_rows(&self, theme: &Theme, width: u16) -> PageRows {
        let mut rows = PageRows::default();

        if !self.message.is_empty() {
            let headline = Line::styled(self.message.clone(), (theme.heading, Modifier::BOLD));
            for line in wrap_line(headline, width) {
                rows.row(line);
            }
        }

        if self.wizard() {
            rows.blank();
            let strip = self.strip_line(theme, width);
            rows.row(strip.line);
            rows.strip = Some((rows.lines.len() - 1, strip.cells));
            rows.blank();
        }

        if self.on_review() {
            self.review_rows(theme, width, &mut rows);
        } else if let Some(field) = self.fields.get(self.page) {
            question_rows(field, theme, width, &mut rows);
        }

        if let Some(error) = &self.validation_error {
            rows.blank();
            for line in wrap_line(Line::styled(error.to_string(), theme.error), width) {
                rows.row(line);
            }
        }

        if self.confirming_cancel {
            rows.blank();
            let question = Span::styled(format!("Discard {} answers?", self.touched_count()), theme.warning);
            let how = Span::styled("  y discard · any other key keep", theme.muted);
            for line in wrap_line(Line::from(vec![question, how]), width) {
                rows.row(line);
            }
        }

        rows.blank();
        rows
    }

    fn review_rows(&self, theme: &Theme, width: u16, rows: &mut PageRows) {
        rows.blank();
        let headline = Line::styled("Review your answers", (theme.text_primary, Modifier::BOLD));
        for line in wrap_line(headline, width) {
            rows.row(line);
        }
        rows.blank();

        let label_width = self
            .fields
            .iter()
            .map(|question| question.field.label.width())
            .max()
            .unwrap_or(0)
            .min(usize::from(width) * 2 / 5);
        for (index, question) in self.fields.iter().enumerate() {
            let value = question.display_value();
            let value = if value.is_empty() { "—".to_string() } else { value };
            let style =
                if question.value().is_err() { Style::from(theme.error) } else { Style::from(theme.text_primary) };
            let prefix = vec![Span::styled(format!("{:<label_width$}  ", question.field.label), theme.text_secondary)];
            for line in wrapped_row(&prefix, &value, style, width) {
                rows.site(line, RowSite::Review { field: index });
            }
        }
    }

    /// The tab strip: every page a same-width cell on one grid, the current
    /// page filled with the accent, answered pages brighter than untouched
    /// ones, and the progress counter right-aligned in whatever is left.
    fn strip_line(&self, theme: &Theme, width: u16) -> Strip {
        const TITLED_CELL_LIMIT: usize = 6;
        let pages = self.fields.len();
        let titled = pages <= TITLED_CELL_LIMIT;
        let counter = format!("{} / {}", self.touched_count(), pages);
        let counter_width = counter.width();

        let attempt = |numbered: bool| {
            (0..=pages)
                .map(|page| {
                    if page == pages {
                        "✓".to_string()
                    } else if numbered {
                        (page + 1).to_string()
                    } else {
                        self.fields[page].field.label.clone()
                    }
                })
                .collect::<Vec<_>>()
        };

        let available = usize::from(width);
        let show_counter = counter_width + 1 < available;
        let budget = if show_counter { available - counter_width - 1 } else { available };

        let mut chosen = attempt(!titled);
        if strip_width(&chosen) > budget {
            chosen = attempt(true);
        }

        let cell = cell_width(&chosen);
        let full_width = strip_width(&chosen);
        let shown = if full_width <= budget {
            0..pages + 1
        } else {
            // Keep the current page in view with a neighbour either side when
            // the budget allows, marking both cut ends with an ellipsis.
            let ellipses = 4;
            let capacity = (budget.saturating_sub(ellipses) + 1) / (cell + 1);
            let capacity = capacity.clamp(1, pages + 1);
            let start = self.page.saturating_sub(capacity / 2).min(pages + 1 - capacity);
            start..start + capacity
        };

        let mut spans = Vec::new();
        let mut cells = Vec::new();
        let mut column: usize = 0;
        let dots = Style::from(theme.muted);

        let left_cut = shown.start > 0;
        if left_cut {
            spans.push(Span::styled("…", dots));
            spans.push(Span::raw(" "));
            column += 2;
        }
        for page in shown.clone() {
            if page != shown.start {
                spans.push(Span::raw(" "));
                column += 1;
            }
            let style = if page == self.page {
                Style::from((theme.background, theme.accent, Modifier::BOLD))
            } else if page < pages && self.fields[page].value().is_err() {
                Style::from(theme.error)
            } else if page < pages && self.fields[page].touched {
                Style::from(theme.text_secondary)
            } else {
                Style::from(theme.muted)
            };
            let label_width = cell - 2;
            spans.push(Span::styled(format!(" {:^label_width$} ", chosen[page]), style));
            cells.push(TabCell { page, column: as_u16(column), width: as_u16(cell) });
            column += cell;
        }
        let right_cut = shown.end <= pages;
        if right_cut {
            spans.push(Span::raw(" "));
            spans.push(Span::styled("…", dots));
            column += 2;
        }
        if show_counter {
            let pad = available.saturating_sub(column + counter_width + 1);
            spans.push(Span::raw(" ".repeat(pad)));
            spans.push(Span::raw(" "));
            spans.push(Span::styled(counter, theme.muted));
        }

        Strip { line: Line::from(spans), cells }
    }

    /// The rows the current page wants, so the modal can be sized to its
    /// content before anything is drawn.
    pub(super) fn content_height(&self, theme: &Theme, width: u16) -> usize {
        self.page_rows(theme, width).lines.len()
    }

    pub(super) fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme) -> Option<Position> {
        let (rows_area, track_area) = rows_and_track(area, true);
        let rows_area =
            Rect { x: rows_area.x.saturating_add(1), width: rows_area.width.saturating_sub(1), ..rows_area };

        let page = self.page_rows(theme, rows_area.width);
        let height = usize::from(rows_area.height);
        let scroll = page
            .focus
            .map_or(self.body.scroll, |focus| scroll_into_view(self.body.scroll, focus, height))
            .min(page.lines.len().saturating_sub(height));

        self.body.area = rows_area;
        self.body.rows = page.sites;
        self.body.scroll = scroll;
        self.body.strip = Vec::new();
        if let Some((row, cells)) = page.strip
            && let Some(y) = row.checked_sub(scroll).filter(|y| *y < height)
        {
            self.body.strip = cells
                .into_iter()
                .map(|cell| {
                    let area =
                        Rect::new(rows_area.x.saturating_add(cell.column), rows_area.y + as_u16(y), cell.width, 1);
                    (area, cell.page)
                })
                .collect();
        }

        render_rows(page.lines.iter().skip(scroll), rows_area, buf);
        if page.lines.len() > height {
            render_vertical_scrollbar(track_area, buf, page.lines.len(), scroll);
        }

        let (row, column) = page.input?;
        let y = row.checked_sub(scroll).filter(|y| *y < height)?;
        Some(Position::new(rows_area.x.saturating_add(as_u16(column)), rows_area.y + as_u16(y)))
    }
}

struct Strip {
    line: Line<'static>,
    cells: Vec<TabCell>,
}

/// Total width of every cell plus the gutters between them.
fn strip_width(labels: &[String]) -> usize {
    labels.len().saturating_sub(1) + labels.len() * cell_width(labels)
}

/// Every cell is as wide as the widest label, padded one column either side.
fn cell_width(labels: &[String]) -> usize {
    labels.iter().map(|label| label.width()).max().unwrap_or(0) + 2
}

/// The question on screen: its label (marked when required), its description,
/// and the control that answers it.
fn question_rows(question: &Question, theme: &Theme, width: u16, rows: &mut PageRows) {
    let field = &question.field;
    rows.blank();
    let mut headline = Line::styled(field.label.clone(), (theme.text_primary, Modifier::BOLD));
    if field.required {
        headline.spans.push(Span::styled(" *", theme.error));
    }
    for line in wrap_line(headline, width) {
        rows.row(line);
    }
    if let Some(description) = &field.description {
        for line in wrap_line(Line::styled(description.clone(), theme.muted), width) {
            rows.row(line);
        }
    }

    match &question.input {
        FieldInput::Text(_) => input_rows(&question.editor, theme, width, rows),
        FieldInput::Boolean(_) => option_rows(&boolean_options(), question, theme, width, rows),
        FieldInput::Single(_) | FieldInput::Multi(_) => option_rows(field.kind.options(), question, theme, width, rows),
    }
}

/// The option rows of a choice page: an ordinal column, the checkbox column
/// for multi-selects, and the cursor row filled with the accent across the
/// full grid width.
fn option_rows(options: &[SelectOption], question: &Question, theme: &Theme, width: u16, rows: &mut PageRows) {
    rows.blank();
    let number_width = options.len().max(1).to_string().len();
    let cursor = question.cursor();
    for (index, option) in options.iter().enumerate() {
        let focused = index == cursor;
        if focused {
            rows.focus = rows.focus.or(Some(rows.lines.len()));
        }

        let tail = match &question.input {
            FieldInput::Multi(_) if question.input.is_selected(index) => format!("[x] {}", option.title),
            FieldInput::Multi(_) => format!("[ ] {}", option.title),
            _ => option.title.clone(),
        };

        let prefix = vec![Span::styled(format!("{:>number_width$}  ", index + 1), theme.muted)];
        for mut line in wrapped_row(&prefix, &tail, Style::from(theme.text_primary), width) {
            if focused {
                let highlight = Style::from((theme.background, theme.accent, Modifier::BOLD));
                for span in &mut line.spans {
                    span.style = highlight;
                }
                line = fit_line(line, usize::from(width), highlight);
            }
            rows.site(line, RowSite::Option { option: index });
        }
    }
}

/// A text or number answer: an inset one-line input with a real terminal
/// cursor, sized to the page.
fn input_rows(buffer: &EditBuffer, theme: &Theme, width: u16, rows: &mut PageRows) {
    rows.blank();
    let border = Style::from(theme.muted);
    let rule = "─".repeat(usize::from(width.saturating_sub(2)));
    rows.row(Line::from(vec![
        Span::styled("╭", border),
        Span::styled(rule.clone(), border),
        Span::styled("╮", border),
    ]));

    let content = usize::from(width.saturating_sub(4));
    let (visible, cursor_column) = visible_window(buffer, content.max(1));
    let text_style = Style::from((theme.text_primary, theme.code_bg));
    let padding = content.saturating_sub(visible.width());
    rows.row(Line::from(vec![
        Span::styled("│ ", border),
        Span::styled(visible, text_style),
        Span::styled(" ".repeat(padding), text_style),
        Span::styled(" │", border),
    ]));
    rows.input = Some((rows.lines.len() - 1, 2 + cursor_column));
    rows.focus = Some(rows.lines.len() - 1);
    rows.row(Line::from(vec![Span::styled("╰", border), Span::styled(rule, border), Span::styled("╯", border)]));
}

/// A row whose first columns are fixed (an ordinal, a checkbox, a label) and
/// whose tail wraps onto continuation rows aligned under where the tail
/// began, so every wrapped row still hits what it describes.
fn wrapped_row(prefix: &[Span<'static>], tail: &str, tail_style: Style, width: u16) -> Vec<Line<'static>> {
    let prefix_width: usize = prefix.iter().map(Span::width).sum();
    let tail_width = usize::from(width).saturating_sub(prefix_width).max(1);
    let indent = " ".repeat(prefix_width);
    wrap_line(Line::from(Span::styled(tail.to_string(), tail_style)), as_u16(tail_width))
        .into_iter()
        .enumerate()
        .map(|(index, mut tail_row)| {
            let mut spans = if index == 0 { prefix.to_vec() } else { vec![Span::raw(indent.clone())] };
            spans.append(&mut tail_row.spans);
            Line::from(spans)
        })
        .collect()
}

/// A boolean as the two options it really is.
fn boolean_options() -> Vec<SelectOption> {
    vec![
        SelectOption { value: "true".into(), title: "Yes".into() },
        SelectOption { value: "false".into(), title: "No".into() },
    ]
}

fn boolean_index(value: bool) -> usize {
    usize::from(!value)
}

impl Question {
    fn new(field: FormField) -> Self {
        let editor = match &field.default_input {
            FieldInput::Text(text) => text.clone().into(),
            _ => EditBuffer::default(),
        };
        Self { input: field.default_input.clone(), field, editor, multi_cursor: 0, touched: false }
    }

    fn value(&self) -> Result<Option<ElicitationContentValue>, FieldError> {
        self.field.value(&self.input)
    }

    fn display_value(&self) -> String {
        self.field.display_value(&self.input)
    }

    /// The option row in focus: the chosen one, except on a multi-select.
    fn cursor(&self) -> usize {
        match &self.input {
            FieldInput::Boolean(value) => boolean_index(*value),
            FieldInput::Single(selected) => *selected,
            FieldInput::Multi(_) => self.multi_cursor,
            FieldInput::Text(_) => 0,
        }
    }

    fn option_count(&self) -> usize {
        match self.input {
            FieldInput::Boolean(_) => 2,
            _ => self.field.kind.options().len(),
        }
    }

    /// Edits a text answer; reports whether the text changed.
    fn edit(&mut self, edit: impl FnOnce(&mut EditBuffer)) -> bool {
        let FieldInput::Text(text) = &mut self.input else { return false };
        edit(&mut self.editor);
        let changed = self.editor.text() != text.as_str();
        if changed {
            *text = self.editor.text().to_string();
        }
        changed
    }

    /// Steps a choice control's cursor; reports whether the answer moved with
    /// it, since a multi-select's cursor roams without answering.
    fn step(&mut self, direction: Direction) -> bool {
        let Some(last) = self.option_count().checked_sub(1) else { return false };
        match self.input {
            FieldInput::Multi(_) => {
                self.multi_cursor = step_clamped(self.multi_cursor, direction, 1, last);
                false
            }
            // Yes/No is a pair: any step flips it.
            FieldInput::Boolean(_) => {
                self.input.pick(0);
                true
            }
            FieldInput::Single(selected) => {
                self.input.pick(step_clamped(selected, direction, 1, last));
                true
            }
            FieldInput::Text(_) => false,
        }
    }

    /// Picks `index` outright: single answers jump to it, multi-selects land
    /// their cursor on it and toggle it, so a number key always does what it
    /// shows. Reports whether the answer changed.
    fn pick(&mut self, index: usize) -> bool {
        if index >= self.option_count() {
            return false;
        }
        match self.input {
            FieldInput::Multi(_) => {
                self.multi_cursor = index;
                self.input.pick(index);
                true
            }
            // `pick` flips a boolean, so only picking the other option does.
            FieldInput::Boolean(_) | FieldInput::Single(_) if self.cursor() != index => {
                self.input.pick(index);
                true
            }
            _ => false,
        }
    }

    fn toggle_at_cursor(&mut self) -> bool {
        let multi = matches!(self.input, FieldInput::Multi(_));
        if multi {
            self.input.pick(self.multi_cursor);
        }
        multi
    }

    fn select_all(&mut self) -> bool {
        let FieldInput::Multi(selected) = &mut self.input else { return false };
        let all = !selected.is_empty() && selected.iter().all(|flag| *flag);
        selected.fill(!all);
        true
    }
}
