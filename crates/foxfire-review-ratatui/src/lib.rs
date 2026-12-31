//! Ratatui Markdown rendering, streaming, and read-only diff previews.

mod color;
mod diff_preview;
pub mod markdown;
mod markdown_layout;
mod style;
pub mod syntax;
#[cfg(feature = "test-support")]
pub mod testing;
mod text;
pub mod theme;

pub use clankerdiff_markdown::MarkdownDocument;
pub use color::{composite_color, layered_style, page_color};
pub use diff_preview::{DiffPreviewOptions, DiffPreviewState, DiffPreviewStats, render_diff_preview};
pub use foxfire_review_ui::ReviewTheme;
pub use markdown::{
    MarkdownCommitError, MarkdownRenderStats, MarkdownRenderer, MarkdownStreamError, StreamingMarkdownPolicy,
    StreamingMarkdownState,
};
pub use markdown_layout::{
    MarkdownLayout, MarkdownLayoutOptions, MarkdownPresentation, MarkdownRow, MarkdownRowUpdate, MarkdownRows,
};
pub use style::{RatatuiTheme, RatatuiUiTheme};
pub use syntax::highlighted_line;
