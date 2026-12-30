//! A shared conversation. The host, never a client, chooses the process and workspace.

pub use foxfire_acp::config::LocalConfigOption as Setting;
use foxfire_acp::conversation::ConversationId;
pub use foxfire_acp::{
    Activity,
    artifact_review::ArtifactReviewSubmission,
    elicitation::{Answer, Elicitation, FieldInput},
};
use foxfire_runtime::block;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use thiserror::Error;

mod attachment;
pub use attachment::Attachment;
#[cfg(all(feature = "session", not(target_arch = "wasm32")))]
pub(crate) use attachment::UploadError;
mod transcript;
pub use transcript::*;

#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
mod launch;
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
mod native;
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
pub use native::AgentHost;

/// Control a live agent. Watch state for progress and subscribe to transcript deltas for output.
#[block(name = "foxfire.agent", version = 6, config = AgentConfig, state = AgentState, events(TranscriptDelta))]
pub trait Agent {
    /// Accept a text prompt if the session is idle. Does not wait for the response.
    fn prompt(text: String) -> Result<(), AgentError>;
    /// Queue a prompt with ordered attachments. Text may be empty when attachments are present.
    ///
    /// `meta` is passed to the agent as ACP `_meta`, on the first content block that takes it.
    /// To retry a submission whose outcome is unknown, repeat its `idempotency_key` of 1 to 255
    /// characters. Only an agent that speaks ACP v2 recognizes the repeat.
    fn submit(
        text: String,
        attachments: Vec<Attachment>,
        meta: Option<Map<String, Value>>,
        idempotency_key: Option<String>,
    ) -> Result<(), AgentError>;
    /// Cancel the current turn and dismiss outstanding questions.
    fn cancel() -> Result<(), AgentError>;
    /// Answer one outstanding request by its block-local ID, exactly once.
    fn answer(request_id: u64, answer: Answer) -> Result<(), AgentError>;
    /// Mark a comment on the current conversation's artifacts resolved or reopen it.
    fn resolve_comment(session_id: String, number: u32, resolved: bool) -> Result<(), AgentError>;
    /// Change a session option by ID.
    fn configure(id: String, value: SettingValue) -> Result<(), AgentError>;
    /// Start a new conversation in this workspace.
    fn new_session() -> Result<(), AgentError>;
    /// Refresh the session list. Watch until `list_revision` reaches the returned revision.
    fn list_sessions() -> Result<u64, AgentError>;
    /// Resume a session from the workspace session list, replaying its history.
    fn resume_session(session_id: String) -> Result<(), AgentError>;
    /// Read one revision-pinned page. Omit both arguments for the first page.
    fn history(cursor: Option<PageCursor>, limit: Option<u32>) -> Result<HistoryPage, AgentError>;
}

/// Process settings are not part of the wire contract.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AgentConfig {}

/// Reattachable summary; neither transcript messages nor artifact bytes live here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentState {
    pub name: String,
    pub session_id: String,
    pub activity: Activity,
    pub queued: usize,
    /// Completed turns over the lifetime of this instance, even across coalesced state updates.
    pub completed_turns: u64,
    pub transcript: ConversationId,
    pub pending: Vec<PendingRequest>,
    pub settings: Vec<Setting>,
    pub listing_sessions: bool,
    pub list_revision: u64,
    pub sessions: Vec<SavedSession>,
}

/// A question may originate from a child session rather than the active root.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PendingRequest {
    pub id: u64,
    pub session_id: Option<String>,
    pub question: Elicitation,
}

/// A selection ID or boolean toggle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum SettingValue {
    Selection(String),
    Boolean(bool),
}

/// A resumable conversation under the host's root.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SavedSession {
    pub id: String,
    pub title: Option<String>,
}

/// Rejections do not include upstream diagnostics, credentials or host paths.
#[derive(Clone, Debug, PartialEq, Eq, Error, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AgentError {
    #[error("invalid agent input")]
    InvalidInput,
    #[error("agent busy")]
    Busy,
    #[error("request already answered or withdrawn")]
    UnknownRequest,
    #[error("history snapshot expired")]
    StaleCursor,
}
