use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;
use thiserror::Error;

#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[error("Unknown reasoning effort: '{0}'")]
pub struct UnknownReasoningEffort(String);

#[derive(
    Default, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum ReasoningEffort {
    #[default]
    Default,
    Disabled,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl ReasoningEffort {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Disabled => "disabled",
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
            Self::Max => "max",
        }
    }

    pub fn all() -> &'static [ReasoningEffort] {
        &[Self::Default, Self::Disabled, Self::Minimal, Self::Low, Self::Medium, Self::High, Self::Xhigh, Self::Max]
    }

    pub fn selectable_levels() -> &'static [Self] {
        &[Self::Disabled, Self::Minimal, Self::Low, Self::Medium, Self::High, Self::Xhigh, Self::Max]
    }

    pub fn is_enabled(self) -> bool {
        matches!(self, Self::Minimal | Self::Low | Self::Medium | Self::High | Self::Xhigh | Self::Max)
    }

    /// Cycles through only the given `levels`, wrapping to `None` after the last.
    /// Returns `None` when `levels` is empty.
    pub fn cycle_within(current: Option<Self>, levels: &[Self]) -> Option<Self> {
        Self::step(current, levels.iter().copied())
    }

    /// Cycles backwards through only the given `levels`, wrapping to `None` after the first.
    /// Returns `None` when `levels` is empty.
    pub fn cycle_within_back(current: Option<Self>, levels: &[Self]) -> Option<Self> {
        Self::step(current, levels.iter().rev().copied())
    }

    pub fn clamp_to(self, levels: &[Self]) -> Self {
        if !self.is_enabled() {
            return self;
        }
        levels
            .iter()
            .copied()
            .filter(|level| level.is_enabled() && *level <= self)
            .max()
            .or_else(|| levels.iter().copied().filter(|level| level.is_enabled()).min())
            .unwrap_or_default()
    }

    /// Converts `Option<ReasoningEffort>` to a config string value.
    pub fn config_str(effort: Option<Self>) -> &'static str {
        effort.unwrap_or_default().as_str()
    }

    /// Parse a string into an optional effort level.
    /// Empty input clears the setting; explicit selections, including default, are retained.
    pub fn parse(s: &str) -> Result<Option<Self>, UnknownReasoningEffort> {
        match s {
            "" => Ok(None),
            other => other.parse().map(Some),
        }
    }

    fn step(current: Option<Self>, mut levels: impl Iterator<Item = Self>) -> Option<Self> {
        if let Some(effort) = current.filter(|effort| *effort != Self::Default) {
            levels.find(|level| *level == effort)?;
        }
        levels.next()
    }
}

impl fmt::Display for ReasoningEffort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ReasoningEffort {
    type Err = UnknownReasoningEffort;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::all()
            .iter()
            .copied()
            .find(|effort| effort.as_str() == s)
            .ok_or_else(|| UnknownReasoningEffort(s.to_owned()))
    }
}
