#![cfg(all(feature = "host", feature = "authoring", not(target_arch = "wasm32")))]

#[path = "reference/generated_host.rs"]
mod reference;
mod runtime;
