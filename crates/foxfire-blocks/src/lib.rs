#![doc = include_str!("../README.md")]

pub mod agent;
pub mod artifact;
pub mod diff;
pub mod file_tree;
pub mod files;
pub mod review;
#[cfg(feature = "session")]
pub mod session;
pub mod workspace;

#[cfg(feature = "client")]
mod code_review;
#[cfg(feature = "client")]
pub use code_review::*;

/// Generated typed client methods for the built-in workspace contracts.
#[cfg(feature = "client")]
pub mod prelude {
    pub use crate::{
        agent::AgentExt, artifact::ArtifactExt, diff::DiffExt, file_tree::FileTreeExt, review::ReviewExt,
        workspace::WorkspaceExt,
    };
}
