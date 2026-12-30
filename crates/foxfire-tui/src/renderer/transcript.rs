use std::rc::Rc;

use crate::app::App;
use crate::conversation::item_view::{ContentKind, content_kind, item_lines, kind_before};
use crate::view::wrap::as_u16;
use clankerdiff_ratatui::MarkdownStreamError;
use foxfire_acp::conversation::{ConversationContent, ConversationItem};
use ratatui::text::Line;

use super::Renderer;
use super::cache::{RenderKey, RenderShape};
use super::history::{CommitPoint, streams_into_history};

impl Renderer {
    /// The rendered rows native scrollback does not hold yet, from the commit
    /// point to the end of the conversation, with a blank line between runs of
    /// different content kinds.
    pub(super) fn live_lines(&mut self, app: &App, width: u16) -> Result<Vec<Line<'static>>, MarkdownStreamError> {
        let items = app.core().conversation().items();
        let mut commit = self.native_history.commit;
        let mut previous = kind_before(items, commit.item_index);
        let mut lines = Vec::new();
        for item in items.iter().skip(commit.item_index) {
            let (item_width, padding) = commit.dimensions(width, app.content_padding());
            lines.extend(self.item_suffix(item, previous, item_width, padding, app.spinner_tick(), commit.rows)?);
            previous = content_kind(item).or(previous);
            commit = CommitPoint::default();
        }
        self.stats.max_live_rows = self.stats.max_live_rows.max(lines.len());
        Ok(lines)
    }

    pub(super) fn item_suffix(
        &mut self,
        item: &ConversationItem,
        previous: Option<ContentKind>,
        width: u16,
        padding: usize,
        spinner: usize,
        skip: usize,
    ) -> Result<Vec<Line<'static>>, MarkdownStreamError> {
        let Some(kind) = content_kind(item) else {
            return Ok(Vec::new());
        };
        let separator = usize::from(previous.is_some_and(|previous| previous != kind));
        let mut lines = Vec::new();
        if separator > skip {
            lines.push(Line::default());
        }
        let skip = skip.saturating_sub(separator);
        if streams_into_history(item) {
            lines.extend(self.streaming_item_lines(item, width, padding, skip)?);
        } else {
            lines.extend(self.cached_item_lines(item, width, padding, spinner).iter().skip(skip).cloned());
        }
        Ok(lines)
    }

    /// One item's rendered rows, served from the per-frame cache whenever its
    /// rendering is a pure function of its content. A streaming item renders
    /// incrementally instead; an open tool call re-renders when the spinner it
    /// shows moves, and is a cache hit for input that moves neither it nor the
    /// tool.
    fn cached_item_lines(
        &mut self,
        item: &ConversationItem,
        width: u16,
        padding: usize,
        spinner_tick: usize,
    ) -> Rc<[Line<'static>]> {
        let shape = RenderShape { width, padding: as_u16(padding), theme: self.generation() };
        let Self { theme, render_cache, stats, .. } = self;
        let animated = matches!(item.content(), ConversationContent::Tool(_)) && item.is_open();
        let key = RenderKey {
            item_id: item.id(),
            revision: item.revision(),
            shape,
            spinner: animated.then_some(spinner_tick),
        };
        let (lines, built) =
            render_cache.get_or_insert_with(key, || Rc::from(item_lines(item, width, padding, spinner_tick, theme)));
        if !built {
            return lines;
        }
        stats.item_rebuilds += 1;
        if let (ConversationContent::Assistant(_), Some(text)) = (item.content(), item.text()) {
            stats.markdown_bytes_parsed += text.len() as u64;
        }
        lines
    }
}
