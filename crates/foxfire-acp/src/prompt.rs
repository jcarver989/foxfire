use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A slash command the agent offers.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CommandEntry {
    pub name: String,
    pub description: String,
    pub has_input: bool,
    pub hint: Option<String>,
    pub skill: bool,
}

/// A prompt the agent predicts the user will send next.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SuggestedPrompt {
    /// Never reused, so an outdated choice cannot send another suggestion.
    pub id: u64,
    pub label: String,
}
