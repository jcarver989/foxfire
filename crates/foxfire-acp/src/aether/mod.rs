//! Aether's ACP extensions: the `_aether/*` requests and notifications, and the `_meta` Aether reads and writes
//! under [`AETHER_META_NAMESPACE`]. Clients use them only once the agent advertises them in [`AetherCapabilities`].
mod config_meta;

pub use config_meta::*;

use std::path::PathBuf;

pub use crate::display_meta::{ToolDisplayMeta, ToolResultMeta};
pub use crate::mcp_status::{McpServerAuthCapability, McpServerStatus, McpServerStatusEntry};
use agent_client_protocol::v2::schema::{self as acp, Meta, SessionId};
use agent_client_protocol::{JsonRpcNotification, JsonRpcRequest, JsonRpcResponse};
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::meta::{from_meta, to_meta};

pub const AETHER_META_NAMESPACE: &str = "contextbridge/aether";

/// The MCP server an elicitation the agent relayed came from, if any.
pub fn source_mcp_server_name(meta: Option<&Meta>) -> Option<&str> {
    meta.and_then(|meta| meta.get(AETHER_META_NAMESPACE))
        .and_then(Value::as_object)
        .and_then(|source| source.get("mcpServer"))
        .and_then(Value::as_str)
}

pub trait AetherMeta: Serialize + DeserializeOwned + Default {
    #[must_use]
    fn to_meta(&self) -> Meta {
        to_meta(self, Some(AETHER_META_NAMESPACE)).unwrap_or_default()
    }

    #[must_use]
    fn from_meta(meta: Option<&Meta>) -> Self {
        from_meta(meta, Some(AETHER_META_NAMESPACE))
    }
}

/// Parameters for `_aether/context_cleared` notifications.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema, JsonRpcNotification)]
#[notification(method = "_aether/context_cleared")]
#[serde(rename_all = "camelCase")]
pub struct ContextClearedParams {
    pub session_id: SessionId,
}

/// Parameters for the `_aether/prompt_search` request.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonRpcRequest)]
#[request(method = "_aether/prompt_search", response = PromptSearchResponse)]
#[serde(rename_all = "camelCase")]
pub struct PromptSearchParams {
    pub query: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// Response for the `_aether/prompt_search` request.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonRpcResponse)]
#[serde(rename_all = "camelCase")]
pub struct PromptSearchResponse {
    pub query: String,
    pub results: Vec<PromptSearchResult>,
    pub truncated: bool,
}

/// A single prompt-history search hit.
///
/// `match_start` and `match_end` are UTF-8 byte offsets into `prompt` and are
/// guaranteed to fall on char boundaries.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PromptSearchResult {
    pub session_id: String,
    pub cwd: PathBuf,
    pub session_created_at: String,
    pub prompt: String,
    pub match_start: usize,
    pub match_end: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonRpcRequest)]
#[request(method = "_aether/session_preview", response = SessionPreviewResponse)]
#[serde(rename_all = "camelCase")]
pub struct SessionPreviewParams {
    pub session_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonRpcResponse)]
#[serde(rename_all = "camelCase")]
pub struct SessionPreviewResponse {
    pub session_id: String,
    pub cwd: PathBuf,
    pub created_at: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_mode: Option<String>,
    pub transcript: Vec<SessionPreviewTurn>,
    pub tool_call_count: usize,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionPreviewTurn {
    pub role: SessionPreviewRole,
    pub text: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SessionPreviewRole {
    User,
    Assistant,
}

/// Parameters for the `_aether/workspace_list` request.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonRpcRequest)]
#[request(method = "_aether/workspace_list", response = WorkspaceListResponse)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceListParams {
    pub session_id: String,
}

/// Response for the `_aether/workspace_list` request: every managed workspace
/// originating from the same git repository as the session's working directory.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonRpcResponse)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceListResponse {
    pub workspaces: Vec<WorkspaceEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceEntry {
    pub path: PathBuf,
    pub is_current: bool,
}

/// Parameters for the `_aether/workspace_move` request.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonRpcRequest)]
#[request(method = "_aether/workspace_move", response = WorkspaceMoveResponse)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceMoveParams {
    pub session_id: String,
    pub target: WorkspaceMoveTarget,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum WorkspaceMoveTarget {
    Existing { path: PathBuf },
    New { name: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonRpcResponse)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceMoveResponse {
    pub new_cwd: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct SessionDisplayMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_mode: Option<String>,
}

impl SessionDisplayMeta {
    #[must_use]
    pub fn new(model: impl Into<String>, selected_mode: Option<String>) -> Self {
        Self { model: Some(model.into()), selected_mode }
    }
}

impl AetherMeta for SessionDisplayMeta {}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct AetherCapabilities {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub prompt_search: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub session_preview: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub workspace_move: bool,
}

impl AetherMeta for AetherCapabilities {}

impl AetherCapabilities {
    pub fn of(capabilities: &acp::AgentCapabilities) -> Self {
        Self::from_meta(capabilities.session.as_ref().and_then(|session| session.meta.as_ref()))
    }
}

/// Server→client MCP extension notifications (relay → foxfire).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema, JsonRpcNotification)]
#[notification(method = "_aether/mcp_event")]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum McpNotification {
    ServerStatus { servers: Vec<McpServerStatusEntry> },
}

/// Client→server MCP extension requests (foxfire → relay).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonRpcNotification)]
#[notification(method = "_aether/mcp_request")]
#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum McpRequest {
    Authenticate { session_id: String, server_name: String },
}
