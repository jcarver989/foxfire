#![doc = include_str!("../README.md")]

#[cfg(feature = "protocol")]
pub mod aether;
#[cfg(feature = "protocol")]
pub mod artifact;
pub mod artifact_review;
#[cfg(feature = "protocol")]
pub mod config;
#[cfg(feature = "protocol")]
pub mod content;
#[cfg(feature = "protocol")]
pub mod conversation;
pub mod display_meta;
#[cfg(feature = "protocol")]
pub mod elicitation;
#[cfg(feature = "protocol")]
pub mod mcp_status;
mod meta;
#[cfg(all(feature = "client", not(target_arch = "wasm32")))]
pub mod process;
pub mod prompt;
pub mod reasoning;
mod status;
pub use status::{Activity, ToolStatus, TurnOutcome};

#[cfg(feature = "websocket")]
pub mod websocket;

#[cfg(feature = "protocol")]
pub mod client;

#[cfg(all(feature = "client", not(target_arch = "wasm32")))]
pub mod v1_adapter;

#[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
pub mod testing;

pub use reasoning::ReasoningEffort;
