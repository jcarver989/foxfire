#![doc = include_str!("../README.md")]

mod contract;
pub use contract::*;

#[cfg(feature = "client")]
mod client;
#[cfg(feature = "client")]
pub use client::*;

#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
mod host;
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
pub use host::*;

/// Common imports for block authors and consumers.
pub mod prelude {
    pub use crate::*;
    #[cfg(feature = "client")]
    pub use futures::future::BoxFuture;
}

#[cfg(feature = "authoring")]
pub use foxfire_runtime_macros::{BlockEvent, block, block_impl};

#[cfg(feature = "authoring")]
#[doc(hidden)]
pub mod __private {
    pub use {schemars, serde};

    // Event names can come from other crates, so compare them after name resolution.
    pub const fn check_names(mut names: &[&str]) {
        while let [name, rest @ ..] = names {
            let mut others = rest;
            while let [other, tail @ ..] = others {
                assert!(!same_name(name, other), "duplicate wire name");
                others = tail;
            }
            names = rest;
        }
    }

    const fn same_name(left: &str, right: &str) -> bool {
        if left.len() != right.len() {
            return false;
        }
        let mut i = 0;
        while i < left.len() && left.as_bytes()[i] == right.as_bytes()[i] {
            i += 1;
        }
        i == left.len()
    }
}

#[cfg(feature = "client")]
mod rpc;
#[cfg(feature = "client")]
pub use rpc::*;

/// In-process and loopback transports for integration tests.
#[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
pub mod testing;
