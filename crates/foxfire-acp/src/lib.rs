#![doc = include_str!("../README.md")]

#[cfg(feature = "protocol")]
pub mod aether;
#[cfg(feature = "protocol")]
pub mod artifact;
pub mod artifact_review;
#[cfg(feature = "protocol")]
pub mod config;
pub mod config_option_id;
#[cfg(feature = "protocol")]
pub mod content;
#[cfg(feature = "protocol")]
pub mod conversation;
pub mod display_meta;
pub mod elicitation;
#[cfg(feature = "protocol")]
pub mod enqueue_prompt;
#[cfg(feature = "protocol")]
pub mod mcp_status;
mod meta;
#[cfg(all(feature = "client", not(target_arch = "wasm32")))]
pub mod process;
pub mod reasoning;
mod status;
pub use status::{Activity, ToolStatus};

#[cfg(feature = "websocket")]
pub mod websocket;

#[cfg(feature = "protocol")]
pub mod client;

#[cfg(feature = "client")]
pub mod v1_adapter;

#[cfg(feature = "testing")]
pub mod testing;

pub use reasoning::ReasoningEffort;
