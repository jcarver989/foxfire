#![cfg(all(feature = "host", not(target_arch = "wasm32")))]

mod reference;
mod runtime;
