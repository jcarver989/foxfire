#![doc = include_str!("../README.md")]

#[cfg(feature = "protocol")]
pub mod aether;
#[cfg(feature = "protocol")]
pub mod artifact;
pub mod artifact_review;
pub mod config_option_id;
#[cfg(feature = "protocol")]
pub mod content;
#[cfg(feature = "client")]
pub mod conversation;
pub mod display_meta;
#[cfg(feature = "protocol")]
pub mod enqueue_prompt;
#[cfg(feature = "protocol")]
pub mod mcp_status;
mod meta;
pub mod reasoning;

#[cfg(feature = "websocket")]
pub mod websocket;

#[cfg(feature = "client")]
pub mod client;

#[cfg(feature = "client")]
pub mod v1_adapter;

#[cfg(feature = "testing")]
pub mod testing;

pub use reasoning::ReasoningEffort;
