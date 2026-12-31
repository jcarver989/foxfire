use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Composer state shared by all views of an agent.
#[derive(Default, Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
pub struct ComposerControls {
    pub commands: Vec<CommandEntry>,
    pub suggestions: Vec<SuggestedPrompt>,
    /// Prompts the agent has not taken yet, oldest first.
    pub queued: Vec<QueuedPromptPreview>,
}

/// A queued prompt without its attachments or full draft.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct QueuedPromptPreview {
    pub idempotency_key: String,
    pub preview: String,
    /// Absent when the host redacts transcripts.
    pub meta: Option<Map<String, Value>>,
}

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
