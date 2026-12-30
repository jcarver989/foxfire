use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// What the agent is doing during the current turn.
#[derive(Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Activity {
    #[default]
    Idle,
    Thinking,
    Responding,
    RequiresAction,
    Working,
    Compacting,
    Switching,
}

/// Lifecycle of a tool call or its child session.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    Running,
    Success,
    Cancelled,
    Failed,
}

/// How a turn ended.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TurnOutcome {
    Completed,
    Cancelled,
    Failed,
}
