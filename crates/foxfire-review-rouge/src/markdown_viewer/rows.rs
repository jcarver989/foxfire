use clankerdiff_markdown::{MarkdownAnchor, MarkdownAnchors, MarkdownDocument, MarkdownTargetId, outline};
use rouge_widgets::{MarkdownRow, MarkdownRows};
use std::sync::Arc;

pub(super) struct Rows {
    pub document: Arc<MarkdownDocument>,
    pub headings: usize,
    markdown: MarkdownRows,
}

impl Rows {
    pub(super) fn new(document: Arc<MarkdownDocument>) -> Self {
        Self { markdown: MarkdownRows::new(document.blocks()), headings: outline(&document).len(), document }
    }

    pub(super) fn len(&self) -> usize {
        self.markdown.len()
    }

    pub(super) fn get(&self, index: usize) -> Option<&MarkdownRow> {
        self.markdown.get(index)
    }

    pub(super) fn index(&self, id: MarkdownTargetId) -> Option<usize> {
        self.markdown.index(id)
    }

    pub(super) fn key(&self, index: usize) -> (Option<MarkdownAnchor>, usize) {
        let anchor = self.markdown.target(index).and_then(|id| self.document.anchor_for_target(id));
        let fallback = if anchor.is_some() { 0 } else { index };
        (anchor, fallback)
    }

    pub(super) fn index_of(&self, key: &(Option<MarkdownAnchor>, usize)) -> Option<usize> {
        match key {
            (Some(anchor), _) => self.index(self.document.exact_target(anchor)?),
            (None, index) => (*index < self.len()).then_some(*index),
        }
    }
}
