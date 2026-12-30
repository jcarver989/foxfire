mod artifact_review;
pub mod backend;
mod chat;
pub mod conversation;
pub mod driver;
mod elicitation;
mod files;
pub mod platform;
pub mod relay;
pub mod thread;
pub mod ui;
pub mod workspace;

pub use artifact_review::ArtifactReview;
pub use chat::{Composer, SessionOptions, StatusLine, Transcript, reconnect_banner};
pub use elicitation::ElicitationCard;
pub use files::Files;

/// What a thread without a title is called.
pub const UNTITLED: &str = "New thread";
