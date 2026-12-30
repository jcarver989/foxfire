use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Human-readable display metadata for a tool operation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, JsonSchema)]
pub struct ToolDisplayMeta {
    pub title: String,
    pub value: String,
}

impl ToolDisplayMeta {
    pub fn new(title: impl Into<String>, value: impl Into<String>) -> Self {
        Self { title: title.into(), value: value.into() }
    }
}

/// Full file contents for a diff
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, JsonSchema)]
pub struct FileDiff {
    pub path: String,
    /// Original file content (`None` for new files).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_text: Option<String>,
}

impl FileDiff {
    pub fn first_change(&self) -> ToolLocation {
        let old = self.old_text.as_deref().unwrap_or_default();
        let new = self.new_text.as_deref().unwrap_or_default();
        let unchanged = old.lines().zip(new.lines()).take_while(|(old, new)| old == new).count();
        let line = (unchanged + 1).min(new.lines().count().max(1));
        ToolLocation::new(self.path.clone(), Some(u32::try_from(line).unwrap_or(u32::MAX)))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct ToolLocation {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
}

impl ToolLocation {
    pub fn new(path: impl Into<String>, line: Option<u32>) -> Self {
        Self { path: path.into(), line }
    }
}

/// A snapshot of the agent's current task plan.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, JsonSchema)]
pub struct PlanMeta {
    pub entries: Vec<PlanMetaEntry>,
}

/// A single entry in a plan.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, JsonSchema)]
pub struct PlanMetaEntry {
    pub content: String,
    pub status: PlanMetaStatus,
}

/// Execution status of a plan entry.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlanMetaStatus {
    Pending,
    InProgress,
    Completed,
    Cancelled,
}

/// Typed wrapper for the MCP `_meta` field on tool results.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, JsonSchema)]
pub struct ToolResultMeta {
    pub display: ToolDisplayMeta,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_diff: Option<FileDiff>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<PlanMeta>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locations: Vec<ToolLocation>,
}

impl From<ToolDisplayMeta> for ToolResultMeta {
    fn from(display: ToolDisplayMeta) -> Self {
        Self::new(display)
    }
}

impl ToolResultMeta {
    pub fn new(display: ToolDisplayMeta) -> Self {
        Self { display, file_diff: None, plan: None, locations: Vec::new() }
    }

    pub fn with_plan(display: ToolDisplayMeta, plan: PlanMeta) -> Self {
        Self { plan: Some(plan), ..Self::new(display) }
    }

    pub fn with_file_diff(display: ToolDisplayMeta, file_diff: FileDiff) -> Self {
        let locations = vec![file_diff.first_change()];
        Self { file_diff: Some(file_diff), locations, ..Self::new(display) }
    }

    #[must_use]
    pub fn located(mut self, location: ToolLocation) -> Self {
        self.locations.push(location);
        self
    }
}

pub fn truncate(s: &str, max_length: usize) -> String {
    if s.chars().count() <= max_length {
        s.to_string()
    } else {
        let mut truncated = s.chars().take(max_length.saturating_sub(3)).collect::<String>();
        truncated.push_str("...");
        truncated
    }
}

pub fn basename(path: &str) -> String {
    let platform_basename = Path::new(path).file_name().and_then(|name| name.to_str()).unwrap_or(path);

    if platform_basename.contains('\\') {
        path.rsplit(['/', '\\']).next().unwrap_or(path).to_string()
    } else {
        platform_basename.to_string()
    }
}
