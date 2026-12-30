use crate::theme::Theme;
use crate::view::edit_buffer::is_composed_char;
use crate::view::list_view::ListView;
use crate::view::selection::{Direction, Nav, SelectionState};
use clankerdiff_ui_core::{PickerOption, PickerState};
use crossterm::event::{Event, KeyCode};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::Line;
use ratatui::widgets::StatefulWidget;
use std::borrow::Borrow;

/// A list of `T` with a fuzzy-match filter, a persistent selection, and the
/// navigation policy that selection moves under.
///
/// Holding the policy here keeps filtering and selection behavior with the
/// reusable list instead of duplicating it in each picker. Entries sharing a
/// [`PickerOption::group`] are listed under it as a heading, and disabled ones
/// are stepped over.
#[derive(Clone, Debug)]
pub struct FilterableList<T> {
    picker: PickerState<Entry<T>>,
    describe: fn(&T) -> PickerOption,
    rows: Vec<Row>,
    selection: SelectionState,
    preserve_order: bool,
}

#[derive(Clone, Debug)]
struct Entry<T> {
    value: T,
    option: PickerOption,
}

/// What a visible row shows, by index into the picker's options.
#[derive(Clone, Copy, Debug)]
enum Row {
    Spacer,
    Heading(usize),
    Entry(usize),
}

impl<T> Borrow<PickerOption> for Entry<T> {
    fn borrow(&self) -> &PickerOption {
        &self.option
    }
}

impl<T> FilterableList<T> {
    /// Lists `entries`, with `describe` giving the text each is matched on.
    pub fn new(entries: Vec<T>, describe: fn(&T) -> PickerOption) -> Self {
        let mut list = Self {
            picker: PickerState::new(described(entries, describe)),
            describe,
            rows: Vec::new(),
            selection: SelectionState::default(),
            preserve_order: false,
        };
        list.rebuild_rows();
        list
    }

    /// Stops navigation at the ends instead of wrapping.
    pub fn clamped(mut self) -> Self {
        self.selection = self.selection.clamped();
        self
    }

    /// Keeps filtered entries in source order instead of ranking matches.
    pub fn preserve_order(mut self) -> Self {
        self.preserve_order = true;
        self.rebuild_rows();
        self
    }

    pub fn entries(&self) -> impl Iterator<Item = &T> {
        self.picker.options().iter().map(|entry| &entry.value)
    }

    pub fn query(&self) -> &str {
        self.picker.query()
    }

    pub fn is_empty(&self) -> bool {
        self.picker.options().is_empty()
    }

    pub fn filtered_len(&self) -> usize {
        self.picker.matches().len()
    }

    /// The first row currently scrolled into view.
    pub fn offset(&self) -> usize {
        self.selection.offset()
    }

    pub fn selected_entry(&self) -> Option<&T> {
        match self.rows.get(self.selection.selected()?)? {
            Row::Entry(index) => Some(&self.picker.options()[*index].value),
            Row::Spacer | Row::Heading(_) => None,
        }
    }

    pub fn push_query_char(&mut self, character: char) {
        self.set_query(format!("{}{character}", self.query()));
    }

    pub fn pop_query_char(&mut self) {
        let mut query = self.query().to_owned();
        query.pop();
        self.set_query(query);
    }

    pub fn set_query(&mut self, query: impl Into<String>) {
        let query = query.into();
        if self.query() != query {
            self.picker.set_query(query);
            self.rebuild_rows();
        }
    }

    /// Replaces the entries, keeping the query and the selection on the entry
    /// `key` identifies for as long as it is still listed.
    pub fn replace_entries<U: PartialEq>(&mut self, entries: Vec<T>, key: impl Fn(&T) -> U) {
        let selected = self.selected_entry().map(&key);
        self.picker.set_options(described(entries, self.describe));
        self.rebuild_rows();
        if let Some(index) = selected.and_then(|selected| self.entries().position(|entry| key(entry) == selected)) {
            self.select_index(index);
        }
    }

    /// Selects the entry drawn at terminal `row`, reporting whether one was hit.
    pub fn select_at(&mut self, row: u16) -> bool {
        let (selection, len, selectable) = self.navigation();
        selection.select_at(row, len, selectable)
    }

    /// Moves to the nearest filtered entry in `direction` that this list's
    /// policy allows the selection to rest on.
    pub fn step(&mut self, direction: Direction) {
        let (selection, len, selectable) = self.navigation();
        selection.step(len, direction, selectable);
    }

    pub(crate) fn on_nav_event(&mut self, event: &Event) -> Nav {
        if let Event::Key(key) = event {
            match key.code {
                KeyCode::Backspace => {
                    self.pop_query_char();
                    return Nav::Moved;
                }
                KeyCode::Char(c) if !c.is_control() && !is_composed_char(*key) => {
                    self.push_query_char(c);
                    return Nav::Moved;
                }
                _ => {}
            }
        }
        self.navigate(event)
    }

    pub(crate) fn navigate(&mut self, event: &Event) -> Nav {
        let (selection, len, selectable) = self.navigation();
        selection.on_nav_event(event, len, selectable)
    }

    /// Selects the entry at `index`, or the first selectable one when it is
    /// disabled or filtered out.
    pub fn select_index(&mut self, index: usize) {
        self.select_where(|entry| entry == index);
    }

    /// The matching entries as a [`ListView`] and its persistent selection state.
    /// Rows run only for entries actually drawn, so filtering a list of every
    /// file in the working tree does not format one row per match.
    pub fn view<'a>(
        &'a mut self,
        theme: &'a Theme,
        mut row: impl FnMut(&T) -> Line<'static> + 'a,
    ) -> (ListView<'a>, &'a mut SelectionState) {
        let Self { picker, rows, selection, .. } = self;
        let entries = picker.options();
        let view = ListView::lazy(
            rows.len(),
            move |index| match rows[index] {
                Row::Spacer => Line::default(),
                Row::Heading(entry) => {
                    Line::styled(entries[entry].option.group.clone().unwrap_or_default(), theme.heading)
                }
                Row::Entry(entry) => row(&entries[entry].value),
            },
            theme,
        );
        (view, selection)
    }

    /// Draws the full-pane picker chrome every typeahead picker shares: a
    /// titled border showing the active query, a scrollbar, and `empty` when
    /// nothing matches.
    pub fn render_pane(
        &mut self,
        label: &str,
        empty: &'static str,
        area: Rect,
        buf: &mut Buffer,
        theme: &Theme,
        row: impl FnMut(&T) -> Line<'static>,
    ) {
        let title =
            if self.query().is_empty() { format!(" {label} ") } else { format!(" {label} '{}' ", self.query()) };
        let (view, selection) = self.view(theme, row);
        let view = view.empty_message(empty).bordered(title).scrollbar();
        StatefulWidget::render(view, area, buf, selection);
    }

    fn navigation(&mut self) -> (&mut SelectionState, usize, impl Fn(usize) -> bool + '_) {
        let Self { picker, rows, selection, .. } = self;
        (selection, rows.len(), move |row| enabled_entry(picker, rows[row]).is_some())
    }

    fn rebuild_rows(&mut self) {
        let mut matches = self.picker.matches().to_vec();
        if self.preserve_order {
            matches.sort_unstable();
        }
        self.rows.clear();
        let mut group = None;
        for index in matches {
            let entry_group = self.picker.options()[index].option.group.as_deref();
            if entry_group.is_some() && entry_group != group {
                if !self.rows.is_empty() {
                    self.rows.push(Row::Spacer);
                }
                self.rows.push(Row::Heading(index));
            }
            group = entry_group;
            self.rows.push(Row::Entry(index));
        }
        self.select_where(|_| true);
    }

    /// Selects the first enabled entry `wanted` accepts, or failing that the
    /// first enabled entry.
    fn select_where(&mut self, wanted: impl Fn(usize) -> bool) {
        let entries = || self.rows.iter().map(|&row| enabled_entry(&self.picker, row));
        let selected = entries().position(|entry| entry.is_some_and(&wanted));
        let selected = selected.or_else(|| entries().position(|entry| entry.is_some()));
        self.selection.select(selected, self.rows.len());
    }
}

fn enabled_entry<T>(picker: &PickerState<Entry<T>>, row: Row) -> Option<usize> {
    match row {
        Row::Entry(index) if !picker.options()[index].option.disabled => Some(index),
        _ => None,
    }
}

fn described<T>(entries: Vec<T>, describe: fn(&T) -> PickerOption) -> Vec<Entry<T>> {
    entries.into_iter().map(|value| Entry { option: describe(&value), value }).collect()
}
