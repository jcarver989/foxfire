#![doc = include_str!("../README.md")]

pub mod diff;
pub mod file_tree;
pub mod files;
pub mod workspace;

#[cfg(feature = "client")]
mod code_review;
#[cfg(feature = "client")]
pub use code_review::*;

/// Generated typed client methods for the built-in workspace contracts.
#[cfg(feature = "client")]
pub mod prelude {
    pub use crate::{diff::DiffExt, file_tree::FileTreeExt, workspace::WorkspaceExt};
}
