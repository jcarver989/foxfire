//! Retained review handoff. Only the consuming client needs an agent connection.
use crate::diff::DiffTarget;
use foxfire_runtime::{BlockEvent, BlockId, block};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;
use thiserror::Error;

#[cfg(feature = "client")]
mod client;
#[cfg(feature = "client")]
pub(crate) use client::forward;
#[cfg(feature = "client")]
pub use client::{DeliveryError, deliver};
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
mod native;
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
pub use native::{ReviewActor, definition};

/// A single-slot outbox. Watch state before claiming a particular submission.
#[block(name = "foxfire.review", version = 1, config = ReviewConfig, state = ReviewState, events(ReviewSubmitted))]
pub trait Review {
    /// Replace the draft comments. An empty list clears the draft.
    fn edit(comments: Vec<Comment>) -> Result<(), ReviewError>;
    /// Submit the current draft, or explicitly approve it if empty.
    fn submit() -> Result<u64, ReviewError>;
    /// Reserve this submission and return a private receipt.
    fn claim(id: u64) -> Result<String, ReviewError>;
    /// Clear the submission after successful delivery.
    fn ack(receipt: String) -> Result<(), ReviewError>;
    /// Allow another attempt after a definite rejection.
    fn release(receipt: String) -> Result<(), ReviewError>;
}

/// Pin a review to a resource version or a question from one block instance.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ReviewConfig {
    Resource { name: String, revision: String },
    Request { source: BlockId, request_id: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Comment {
    pub anchor: Anchor,
    pub text: String,
}

/// Lines are one-based. Region corners use normalized coordinates from 0 to 65535.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Anchor {
    Document,
    Lines { first: NonZeroU32, last: NonZeroU32 },
    Diff(DiffTarget),
    Selector(String),
    Region { left: u16, top: u16, right: u16, bottom: u16 },
}

/// Immutable until acknowledged. IDs increase within one review instance.
#[derive(BlockEvent, Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[event(name = "foxfire.review.review_submitted")]
pub struct ReviewSubmitted {
    pub id: u64,
    pub target: ReviewConfig,
    pub comments: Vec<Comment>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ReviewState {
    pub target: ReviewConfig,
    pub draft: Vec<Comment>,
    pub pending: Option<ReviewSubmitted>,
    pub claimed: bool,
}

#[derive(Debug, Error, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReviewError {
    #[error("another review is pending or claimed")]
    Busy,
    #[error("submission or claim is no longer current")]
    Stale,
    #[error("invalid comment or anchor")]
    InvalidComment,
}
