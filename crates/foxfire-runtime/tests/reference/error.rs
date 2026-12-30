use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error, Serialize, Deserialize, JsonSchema)]
pub(crate) enum Rejection {
    #[error("assignment rejected")]
    Rejected,
    #[error("task capacity exhausted")]
    Full,
}
