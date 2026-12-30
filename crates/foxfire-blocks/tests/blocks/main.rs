#![cfg(all(feature = "host", not(target_arch = "wasm32")))]

mod suite;

use foxfire_runtime::{Client, Runtime};
use std::future::{Ready, ready};
use suite::TestResult;

fn client(host: &Runtime) -> Ready<TestResult<Client>> {
    ready(Ok(host.client()))
}
