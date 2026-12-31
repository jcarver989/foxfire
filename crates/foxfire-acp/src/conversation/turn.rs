use super::ToolStatus;
use crate::TurnOutcome;
use agent_client_protocol::v2::schema as acp;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnFinished {
    pub stop_reason: Option<acp::StopReason>,
}

impl TurnFinished {
    pub fn outcome(&self) -> TurnOutcome {
        match &self.stop_reason {
            Some(acp::StopReason::Cancelled) => TurnOutcome::Cancelled,
            Some(acp::StopReason::Error(_) | acp::StopReason::Refusal) => TurnOutcome::Failed,
            _ => TurnOutcome::Completed,
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq, JsonSchema)]
pub(super) enum WorkState {
    #[default]
    Unconfirmed,
    Running,
    Idle(ToolStatus),
}

impl WorkState {
    pub(super) fn status(self) -> Option<ToolStatus> {
        match self {
            Self::Unconfirmed => None,
            Self::Running => Some(ToolStatus::Running),
            Self::Idle(status) => Some(status),
        }
    }

    pub(super) fn is_idle(self) -> bool {
        matches!(self, Self::Idle(_))
    }
}
