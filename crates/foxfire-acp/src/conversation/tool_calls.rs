use super::{Conversation, ConversationContent, ConversationItem, WorkState};
use crate::client::AcpEvent;
use crate::content::first_line;
use agent_client_protocol::{schema::MaybeUndefined, v2::schema as acp};
use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::de::Error;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::borrow::Cow;
use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
pub struct SubAgent {
    announcement: acp::SubagentUpdate,
    conversation: Conversation,
}

/// A tool call as the merge of every update the agent sent for it.
#[derive(Deserialize, Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ToolCall {
    pub status: ToolStatus,
    pub sub_agents: Vec<SubAgent>,
    #[serde(rename = "toolCall")]
    protocol: Box<acp::ToolCallUpdate>,
}

pub use crate::ToolStatus;

impl ToolCall {
    pub(super) fn redact(&mut self) {
        let mut visible = acp::ToolCallUpdate::new(self.protocol.tool_call_id.clone());
        visible.title = self.protocol.title.clone();
        visible.kind = self.protocol.kind.clone();
        visible.status = self.protocol.status.clone();
        *self.protocol = visible;
        for child in &mut self.sub_agents {
            let mut announcement = acp::SubagentUpdate::new(child.session_id().clone());
            announcement.title = child.announcement.title.clone();
            child.announcement = announcement;
            child.conversation.unclaimed.clear();
            child.conversation.plan = None;
            child.conversation.context_usage = None;
            for item in &mut child.conversation.items {
                item.redact();
            }
        }
    }

    pub fn id(&self) -> &str {
        &self.protocol.tool_call_id.0
    }

    pub fn title(&self) -> &str {
        self.protocol.title.value().map_or("", String::as_str)
    }

    /// The category the agent gave the tool.
    pub fn kind(&self) -> &acp::ToolKind {
        self.protocol.kind.value().unwrap_or(&acp::ToolKind::Other)
    }

    pub fn raw_input(&self) -> String {
        self.protocol.raw_input.value().map_or_else(String::new, raw_input_text)
    }

    pub fn raw_output(&self) -> Option<&serde_json::Value> {
        self.protocol.raw_output.value()
    }

    pub fn display_value(&self) -> Option<&str> {
        self.meta_str("display_value")
    }

    pub fn content(&self) -> &[acp::ToolCallContent] {
        self.protocol.content.value().map_or(&[], Vec::as_slice)
    }

    pub fn diffs(&self) -> impl Iterator<Item = &acp::Diff> {
        self.content().iter().filter_map(|content| match content {
            acp::ToolCallContent::Diff(diff) => Some(&**diff),
            _ => None,
        })
    }

    pub fn locations(&self) -> &[acp::ToolCallLocation] {
        self.protocol.locations.value().map_or(&[], Vec::as_slice)
    }

    pub fn headline(&self) -> Option<&str> {
        first_line(self.title())
    }

    pub fn changed_paths(&self) -> Vec<&Path> {
        let mut paths: Vec<&Path> = Vec::new();
        for path in self.diffs().flat_map(|diff| &diff.changes).filter_map(change_path) {
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
        paths
    }

    pub fn bash_command(&self) -> Option<&str> {
        if self.known() != Some(KnownTool::Bash) {
            return None;
        }
        self.protocol.raw_input.value()?.get("command")?.as_str()
    }

    pub(super) fn from_update(update: &acp::ToolCallUpdate) -> Self {
        let mut tool = Self { status: ToolStatus::Running, sub_agents: Vec::new(), protocol: Box::new(update.clone()) };
        tool.refresh_status();
        tool
    }

    pub(super) fn apply_update(&mut self, update: &acp::ToolCallUpdate) -> bool {
        let (protocol, status) = (self.protocol.clone(), self.status);
        self.protocol.apply_update(update.clone());
        self.refresh_status();
        self.protocol != protocol || self.status != status
    }

    pub(super) fn append_content(&mut self, content: acp::ToolCallContent) {
        match &mut self.protocol.content {
            MaybeUndefined::Value(items) => items.push(content),
            value => *value = MaybeUndefined::Value(vec![content]),
        }
    }

    pub(super) fn announce_sub_agent(&mut self, update: &acp::SubagentUpdate) -> bool {
        SubAgent::announce_among(&mut self.sub_agents, update)
    }

    pub(super) fn refers_to(&self, session_id: &acp::SessionId) -> bool {
        self.content().iter().any(
            |content| matches!(content, acp::ToolCallContent::Session(reference) if reference.session_id == *session_id),
        )
    }

    pub(super) fn routes(&self, session_id: &acp::SessionId) -> bool {
        self.sub_agents.iter().any(|agent| agent.routes(session_id))
    }

    pub(super) fn apply_sub_agent_event(&mut self, session_id: &acp::SessionId, event: &AcpEvent) -> bool {
        self.sub_agents.iter_mut().find(|agent| agent.routes(session_id)).is_some_and(|agent| agent.apply_event(event))
    }

    pub(super) fn unconfirm_sub_agents(&mut self) -> bool {
        let mut changed = false;
        for agent in &mut self.sub_agents {
            changed |= agent.unconfirm();
        }
        changed
    }

    pub(super) fn finalize(&mut self, status: ToolStatus) {
        if self.status == ToolStatus::Running {
            self.status = status;
        }
        for agent in &mut self.sub_agents {
            agent.finalize(status);
        }
    }

    pub fn is_running(&self) -> bool {
        self.status == ToolStatus::Running || self.sub_agents.iter().any(SubAgent::is_running)
    }

    pub(super) fn is_settled(&self) -> bool {
        self.status != ToolStatus::Running && self.sub_agents.iter().all(SubAgent::is_settled)
    }

    pub(super) fn runs_in_background(&self) -> bool {
        self.status != ToolStatus::Running && !self.is_settled()
    }

    pub(super) fn rendering_final(&self) -> bool {
        self.is_settled() && (self.known() != Some(KnownTool::SpawnSubagent) || !self.sub_agents.is_empty())
    }

    fn known(&self) -> Option<KnownTool> {
        known_tool(self.protocol.name.value().map_or_else(|| self.title(), String::as_str))
    }

    fn refresh_status(&mut self) {
        self.status = match self.protocol.status.value() {
            Some(acp::ToolCallStatus::Completed) => ToolStatus::Success,
            Some(acp::ToolCallStatus::Failed) => ToolStatus::Failed,
            Some(acp::ToolCallStatus::Cancelled) => ToolStatus::Cancelled,
            _ => ToolStatus::Running,
        };
    }

    fn meta_str(&self, key: &str) -> Option<&str> {
        self.protocol.meta.value().and_then(|meta| meta.get(key)).and_then(serde_json::Value::as_str)
    }
}

pub fn diff_change_label(change: &acp::DiffChange) -> String {
    match &change.operation {
        acp::DiffChangeOperation::Add(change) => format!("A {}", change.path.0.display()),
        acp::DiffChangeOperation::Delete(change) => format!("D {}", change.path.0.display()),
        acp::DiffChangeOperation::Modify(change) => format!("M {}", change.path.0.display()),
        acp::DiffChangeOperation::Move(change) => {
            format!("R {} → {}", change.old_path.0.display(), change.path.0.display())
        }
        acp::DiffChangeOperation::Copy(change) => {
            format!("C {} → {}", change.old_path.0.display(), change.path.0.display())
        }
        _ => "Unknown file change".into(),
    }
}

impl SubAgent {
    fn from_snapshot(
        announcement: acp::SubagentUpdate,
        mut conversation: Conversation,
        status: Option<ToolStatus>,
    ) -> Self {
        conversation.work = match status {
            None => WorkState::Unconfirmed,
            Some(ToolStatus::Running) => WorkState::Running,
            Some(status) => WorkState::Idle(status),
        };
        Self { announcement, conversation }
    }

    pub fn session_id(&self) -> &acp::SessionId {
        &self.announcement.session_id
    }

    pub fn title(&self) -> Option<&str> {
        self.announcement.title.value().map(String::as_str)
    }

    pub fn status(&self) -> Option<ToolStatus> {
        self.conversation.work.status()
    }

    pub fn items(&self) -> &[ConversationItem] {
        self.conversation.items()
    }

    pub fn tool_calls(&self) -> impl Iterator<Item = &ToolCall> {
        self.items().iter().filter_map(|item| match item.content() {
            ConversationContent::Tool(tool_call) => Some(tool_call),
            _ => None,
        })
    }

    pub(super) fn announce_among(agents: &mut Vec<Self>, update: &acp::SubagentUpdate) -> bool {
        if let Some(agent) = agents.iter_mut().find(|agent| *agent.session_id() == update.session_id) {
            return agent.announce(update);
        }
        let mut agent = Self {
            announcement: acp::SubagentUpdate::new(update.session_id.clone()),
            conversation: Conversation::new(update.session_id.clone()),
        };
        agent.announce(update);
        agents.push(agent);
        true
    }

    fn announce(&mut self, update: &acp::SubagentUpdate) -> bool {
        let previous = self.announcement.clone();
        patch(&mut self.announcement.title, &update.title);
        patch(&mut self.announcement.description, &update.description);
        patch(&mut self.announcement.capabilities, &update.capabilities);
        acp::apply_meta_update(&mut self.announcement.meta, update.meta.clone());
        let reported = self.revises(|conversation| match &update.state {
            MaybeUndefined::Value(state) => {
                conversation.apply_update(&acp::SessionUpdate::StateUpdate(state.clone()));
            }
            MaybeUndefined::Null => conversation.forget_work(),
            MaybeUndefined::Undefined => {}
        });
        self.announcement != previous || reported
    }

    pub(super) fn routes(&self, session_id: &acp::SessionId) -> bool {
        self.conversation.routes(session_id)
    }

    pub(super) fn apply_event(&mut self, event: &AcpEvent) -> bool {
        self.revises(|conversation| {
            conversation.apply_event(event);
        })
    }

    fn unconfirm(&mut self) -> bool {
        self.revises(Conversation::unconfirm)
    }

    fn finalize(&mut self, status: ToolStatus) {
        self.conversation.seal(status);
    }

    fn is_running(&self) -> bool {
        self.status() == Some(ToolStatus::Running) || self.conversation.any_running()
    }

    fn is_settled(&self) -> bool {
        self.conversation.is_settled()
    }

    fn revises(&mut self, apply: impl FnOnce(&mut Conversation)) -> bool {
        let revision = self.conversation.revision();
        apply(&mut self.conversation);
        self.conversation.revision() != revision
    }
}

impl Serialize for SubAgent {
    fn serialize<T: Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
        SubAgentJson {
            subagent: Cow::Borrowed(&self.announcement),
            status: self.status(),
            items: Cow::Borrowed(self.items()),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for SubAgent {
    fn deserialize<T: Deserializer<'de>>(deserializer: T) -> Result<Self, T::Error> {
        let view = SubAgentJson::deserialize(deserializer)?;
        let announcement = view.subagent.into_owned();
        let mut conversation = Conversation::new(announcement.session_id.clone());
        if !view.items.iter().enumerate().all(|(index, item)| item.id().0 == index as u64) {
            return Err(T::Error::custom("invalid child conversation positions"));
        }
        conversation.revision = view.items.iter().map(ConversationItem::revision).max().unwrap_or_default();
        conversation.install_items(view.items.into_owned());
        Ok(Self::from_snapshot(announcement, conversation, view.status))
    }
}

impl JsonSchema for SubAgent {
    fn schema_name() -> Cow<'static, str> {
        "SubAgent".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        SubAgentJson::json_schema(generator)
    }
}

impl From<Option<&acp::StopReason>> for ToolStatus {
    fn from(stop_reason: Option<&acp::StopReason>) -> Self {
        match stop_reason {
            Some(acp::StopReason::Cancelled) => Self::Cancelled,
            Some(acp::StopReason::Error(_) | acp::StopReason::Refusal) => Self::Failed,
            _ => Self::Success,
        }
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct SubAgentJson<'a> {
    subagent: Cow<'a, acp::SubagentUpdate>,
    status: Option<ToolStatus>,
    items: Cow<'a, [ConversationItem]>,
}

fn patch<T: Clone>(stored: &mut MaybeUndefined<T>, update: &MaybeUndefined<T>) {
    if !update.is_undefined() {
        stored.clone_from(update);
    }
}

fn raw_input_text(raw_input: &serde_json::Value) -> String {
    raw_input.as_str().map_or_else(|| raw_input.to_string(), str::to_string)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KnownTool {
    Bash,
    SpawnSubagent,
}

fn known_tool(tool_name: &str) -> Option<KnownTool> {
    let name = tool_name.rsplit("__").next().unwrap_or(tool_name);
    if name.eq_ignore_ascii_case("bash") {
        Some(KnownTool::Bash)
    } else if name.eq_ignore_ascii_case("spawn_subagent") {
        Some(KnownTool::SpawnSubagent)
    } else {
        None
    }
}

fn change_path(change: &acp::DiffChange) -> Option<&Path> {
    match &change.operation {
        acp::DiffChangeOperation::Add(change)
        | acp::DiffChangeOperation::Delete(change)
        | acp::DiffChangeOperation::Modify(change) => Some(&change.path.0),
        acp::DiffChangeOperation::Move(change) | acp::DiffChangeOperation::Copy(change) => Some(&change.path.0),
        _ => None,
    }
}
