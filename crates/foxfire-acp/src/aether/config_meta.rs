use crate::ReasoningEffort;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::meta::{from_meta, to_meta};

type Meta = serde_json::Map<String, serde_json::Value>;

/// Meta for a top-level `SessionConfigOption` (e.g. the "model" config).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigOptionMeta {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub multi_select: bool,
}

/// Meta for an individual `SessionConfigSelectOption` (e.g. one model choice).
///
/// Media support is `None` when the agent did not say, which is not the same as `Some(false)`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SelectOptionMeta {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasoning_levels: Vec<ReasoningEffort>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_image: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_audio: Option<bool>,
}

impl ConfigOptionMeta {
    pub fn into_meta(self) -> Option<Meta> {
        to_meta(&self, None)
    }

    pub fn from_meta(meta: Option<&Meta>) -> Self {
        from_meta(meta, None)
    }
}

impl SelectOptionMeta {
    pub fn into_meta(self) -> Option<Meta> {
        to_meta(&self, None)
    }

    pub fn from_meta(meta: Option<&Meta>) -> Self {
        from_meta(meta, None)
    }
}
