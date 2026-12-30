//! A shared conversation. The host, never a client, chooses the process and workspace.

pub use foxfire_acp::config::LocalConfigOption as Setting;
use foxfire_acp::conversation::ConversationId;
pub use foxfire_acp::prompt::{CommandEntry, SuggestedPrompt};
pub use foxfire_acp::{
    Activity, TurnOutcome,
    artifact_review::ArtifactReviewSubmission,
    elicitation::{Answer, Elicitation, FieldInput},
};
use foxfire_runtime::{BlockEvent, block};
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
#[block(
    name = "foxfire.agent",
    version = 7,
    config = AgentConfig,
    state = AgentState,
    events(TranscriptDelta, PromptSettled)
)]
pub trait Agent {
    /// Accept a text prompt if the session is idle. Does not wait for the response.
    fn prompt(text: String) -> Result<(), AgentError>;
    /// Queue a prompt with ordered attachments. Text may be empty when attachments are present.
    ///
    /// `meta` of up to 64 KiB is passed to the agent as ACP `_meta`, on the first content block that
    /// takes it. To retry a submission whose outcome is unknown, repeat its `idempotency_key` of 1 to
    /// 255 characters: this instance never sends a key it remembers to the agent again. Every
    /// submission settles later with a `PromptSettled` event.
    fn submit(
        text: String,
        attachments: Vec<Attachment>,
        meta: Option<Map<String, Value>>,
        idempotency_key: Option<String>,
    ) -> Result<Delivery, AgentError>;
    /// Queue one of the state's suggestions exactly as the agent wrote it, as `submit` would.
    fn suggest(
        id: u64,
        meta: Option<Map<String, Value>>,
        idempotency_key: Option<String>,
    ) -> Result<Delivery, AgentError>;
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
    /// The session's slash commands and skills.
    pub commands: Vec<CommandEntry>,
    pub suggestions: Vec<SuggestedPrompt>,
    /// Prompts the agent has not taken yet, oldest first.
    pub queued: Vec<QueuedPrompt>,
    /// The latest prompt to reach this session. Absent until one does, whatever its history holds.
    pub prompt: Option<PromptSource>,
    /// The latest turn to end, however it ended. Excludes turns replayed from history.
    pub last_turn: Option<LastTurn>,
    /// Completed turns over the lifetime of this instance, even across coalesced state updates.
    pub completed_turns: u64,
    pub transcript: ConversationId,
    pub pending: Vec<PendingRequest>,
    pub settings: Vec<Setting>,
    pub listing_sessions: bool,
    pub list_revision: u64,
    pub sessions: Vec<SavedSession>,
}

/// A prompt waiting for the agent. Attachments and the rest of a long text stay with the host.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct QueuedPrompt {
    pub idempotency_key: String,
    pub preview: String,
    /// What the prompt was submitted with, such as its author. Absent when the host redacts transcripts.
    pub meta: Option<Map<String, Value>>,
}

/// Identifies a prompt in the transcript.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PromptSource {
    pub message_id: String,
    /// What the prompt was submitted with, such as its author. Absent when the host redacts transcripts.
    pub meta: Option<Map<String, Value>>,
}

/// How a turn ended, and the prompt it answered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LastTurn {
    /// Counts every turn to end over the lifetime of this instance, from 1.
    pub number: u64,
    pub outcome: TurnOutcome,
    pub prompt: Option<PromptSource>,
}

/// How far a submission has got.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    /// The host holds the prompt. A `PromptSettled` event will follow.
    Queued,
    /// The agent took the prompt.
    Accepted,
}

/// The agent took a queued prompt or never will. A rejected prompt needs a new key to be sent again.
#[derive(BlockEvent, Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[event(name = "foxfire.agent.prompt_settled")]
#[serde(rename_all = "camelCase")]
pub struct PromptSettled {
    pub idempotency_key: String,
    pub accepted: bool,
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
    #[error("the agent rejected this prompt")]
    Rejected,
}
