//! Reusable renderer test support.

mod backend;
mod buffer;
mod markdown;

pub use backend::{BackendStats, CountingBackend};
pub use buffer::{buffer_row_text, buffer_text};
pub use markdown::MarkdownStreamFixture;
