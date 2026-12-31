mod activity;
mod items;
mod tool_calls;
mod turn;

pub use activity::Activity;
pub use items::{
    ConversationContent, ConversationId, ConversationItem, ConversationItemId, ItemState, Notice, NoticeLevel,
    Revision, encoded_len,
};
pub use tool_calls::{SubAgent, ToolCall, ToolStatus, diff_change_label};
pub use turn::TurnFinished;

use crate::artifact::comment::CommentThread;
use crate::artifact::{Artifact, ArtifactSet, ArtifactSlot};
use crate::client::AcpEvent;
use agent_client_protocol::{schema::MaybeUndefined, v2::schema as acp};
use items::MessageRole;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::ops::Bound::{Excluded, Unbounded};
use thiserror::Error;
use turn::WorkState;

/// One session's conversation items and state of the current turn.
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(try_from = "ConversationPatch", into = "ConversationPatch")]
pub struct Conversation {
    session_id: acp::SessionId,
    id: ConversationId,
    revision: Revision,
    items: Vec<ConversationItem>,
    revisions: BTreeSet<(Revision, ConversationItemId)>,
    tool_index: HashMap<String, usize>,
    message_index: HashMap<acp::MessageId, usize>,
    work: WorkState,
    activity: Activity,
    compactions: HashMap<acp::CompactionId, acp::CompactionStatus>,
    context_usage: Option<acp::UsageUpdate>,
    plan: Option<acp::PlanItems>,
    unclaimed: Vec<SubAgent>,
    last_append: Option<(Revision, usize)>,
}

impl PartialEq for Conversation {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.revision == other.revision
            && self.session_id == other.session_id
            && self.items == other.items
            && self.work == other.work
            && self.activity == other.activity
            && self.compactions == other.compactions
            && self.context_usage == other.context_usage
            && self.plan == other.plan
            && self.unclaimed == other.unclaimed
    }
}

/// Snapshot or incremental edits of one conversation generation.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, JsonSchema)]
pub struct ConversationPatch {
    session_id: acp::SessionId,
    id: ConversationId,
    revision: Revision,
    /// Required base revision for an incremental patch. Snapshots have no base.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<Revision>,
    /// Complete items, in conversation order.
    pub items: Vec<ConversationItem>,
    /// A single streamed text suffix instead of retransmitting the accumulated item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub append: Option<acp::ContentChunk>,
    next_item_id: u64,
    work: WorkState,
    activity: Activity,
    compactions: Vec<(acp::CompactionId, acp::CompactionStatus)>,
    context_usage: Option<acp::UsageUpdate>,
    plan: Option<acp::PlanItems>,
}

impl ConversationPatch {
    pub fn id(&self) -> ConversationId {
        self.id
    }

    pub fn revision(&self) -> Revision {
        self.revision
    }

    /// Exclude host-only tool data and embedded files from a shared view, including child sessions.
    pub fn for_sharing(mut self) -> Self {
        for item in &mut self.items {
            item.redact();
        }
        if let Some(plan) = &mut self.plan {
            plan.meta = None;
            for entry in &mut plan.entries {
                entry.meta = None;
            }
        }
        if let Some(usage) = &mut self.context_usage {
            usage.meta = MaybeUndefined::Undefined;
            if let MaybeUndefined::Value(cost) = &mut usage.cost {
                cost.meta = None;
            }
        }
        self
    }

    /// Signal a gap without sending the state that exceeded the frame budget.
    pub fn into_resync(mut self) -> Self {
        self.from = Some(self.revision);
        self.session_id = "".into();
        self.items.clear();
        self.append = None;
        self.compactions.clear();
        self.plan = None;
        self.context_usage = None;
        self
    }

    /// Shorten display content only. Callers must still check the encoded envelope:
    /// protocol identities and indivisible fields can exceed the requested limits.
    pub fn shorten(mut self, message_limit: usize, tool_limit: usize) -> Self {
        for item in &mut self.items {
            let is_tool = matches!(item.content, ConversationContent::Tool(_));
            item.shorten(if is_tool { tool_limit } else { message_limit });
        }
        self
    }
}

/// Tracks upstream positions separately from a view's notices and activity changes.
#[derive(Default)]
pub struct ViewCursor {
    upstream: Option<Revision>,
    notices: Vec<ConversationItemId>,
}

impl ViewCursor {
    /// Insert a notice without consuming an upstream item or revision.
    pub fn notice(&mut self, view: &mut Conversation, level: NoticeLevel, text: &str) {
        self.notices.push(view.append_notice(level, text));
    }

    /// A recovered snapshot of the same generation must not displace local notices.
    pub fn install(&mut self, view: &mut Conversation, snapshot: Conversation) -> bool {
        if let Some(upstream) = self.upstream
            && view.id == snapshot.id
        {
            return self.apply(view, snapshot.patch_since(Some((view.id, upstream))));
        }
        self.notices.clear();
        self.upstream = Some(snapshot.revision);
        *view = snapshot;
        true
    }

    /// Apply one contiguous edit, translating only the display positions it touches.
    pub fn apply(&mut self, view: &mut Conversation, mut patch: ConversationPatch) -> bool {
        let Some(base) = self.upstream else { return false };
        if patch.from != Some(base) || patch.revision < base || patch.id != view.id {
            return false;
        }
        let revision = patch.revision;
        let Some(offset) = view.revision.0.checked_sub(base.0) else { return false };
        patch.from = Some(view.revision);
        patch.revision.0 = revision.0.saturating_add(offset);
        patch.next_item_id = patch.next_item_id.saturating_add(self.notices.len() as u64);
        for item in &mut patch.items {
            if item.revision() > revision || item.id.0 >= patch.next_item_id {
                return false;
            }
            for notice in &self.notices {
                if *notice > item.id {
                    break;
                }
                item.id.0 = item.id.0.saturating_add(1);
            }
            item.touch(Revision(item.revision().0.saturating_add(offset)), false);
        }
        if !view.apply_patch(patch) {
            return false;
        }
        self.upstream = Some(revision);
        true
    }
}

impl From<Conversation> for ConversationPatch {
    fn from(conversation: Conversation) -> Self {
        conversation.patch_since(None)
    }
}

/// An incremental or incomplete patch cannot initialize a replica.
#[derive(Debug, Error)]
#[error("expected a complete conversation snapshot")]
pub struct InvalidSnapshot;

impl TryFrom<ConversationPatch> for Conversation {
    type Error = InvalidSnapshot;

    fn try_from(patch: ConversationPatch) -> Result<Self, Self::Error> {
        let mut conversation = Self::new(patch.session_id.clone());
        if patch.from.is_some() || !conversation.apply_patch(patch) {
            return Err(InvalidSnapshot);
        }
        Ok(conversation)
    }
}

pub fn is_plan_entry_finished(status: &acp::PlanEntryStatus) -> bool {
    matches!(status, acp::PlanEntryStatus::Completed | acp::PlanEntryStatus::Cancelled)
}

impl Conversation {
    pub fn new(session_id: impl Into<acp::SessionId>) -> Self {
        Self {
            session_id: session_id.into(),
            id: ConversationId::default(),
            revision: Revision::default(),
            items: Vec::new(),
            revisions: BTreeSet::new(),
            tool_index: HashMap::new(),
            message_index: HashMap::new(),
            work: WorkState::default(),
            activity: Activity::default(),
            compactions: HashMap::new(),
            context_usage: None,
            plan: None,
            unclaimed: Vec::new(),
            last_append: None,
        }
    }

    /// Positions changed since a revision of this generation, in conversation order.
    pub fn changed_indices(&self, after: Revision) -> Vec<usize> {
        let mut indices: Vec<_> = self
            .revisions
            .range((Excluded((after, ConversationItemId(u64::MAX))), Unbounded))
            .map(|(_, id)| usize::try_from(id.0).expect("indexed conversation item"))
            .collect();
        indices.sort_unstable();
        indices
    }

    /// Return a snapshot for a new generation or edits from the supplied cursor.
    pub fn patch_since(&self, previous: Option<(ConversationId, Revision)>) -> ConversationPatch {
        let from = previous.filter(|(id, _)| *id == self.id).map(|(_, revision)| revision);
        let mut append = None;
        let items = if let Some(after) = from {
            let changed = self.changed_indices(after);
            if let [index] = changed.as_slice()
                && let Some((base, start)) = self.last_append
                && after >= base
            {
                append = self.items[*index].text_suffix(start);
            }
            if append.is_some() { Vec::new() } else { changed.into_iter().map(|i| self.items[i].clone()).collect() }
        } else {
            self.items.clone()
        };
        ConversationPatch {
            from,
            session_id: self.session_id.clone(),
            id: self.id,
            revision: self.revision,
            items,
            append,
            next_item_id: self.items.len() as u64,
            work: self.work,
            activity: self.activity,
            compactions: self.compactions.iter().map(|(id, status)| (id.clone(), status.clone())).collect(),
            context_usage: self.context_usage.clone(),
            plan: self.plan.clone(),
        }
    }

    /// Apply a complete snapshot or contiguous edits. Reject a gap or malformed append without mutation.
    pub fn apply_patch(&mut self, patch: ConversationPatch) -> bool {
        if let Some(from) = patch.from {
            if self.id != patch.id
                || self.revision != from
                || patch.revision < from
                || patch.session_id != self.session_id
            {
                return false;
            }
        } else if patch.append.is_some() {
            return false;
        }
        let mut next = if patch.from.is_some() { self.items.len() as u64 } else { 0 };
        for item in &patch.items {
            if item.id().0 > next || item.revision() > patch.revision {
                return false;
            }
            next += u64::from(item.id().0 == next);
        }
        if next != patch.next_item_id || !patch.items.windows(2).all(|pair| pair[0].id() < pair[1].id()) {
            return false;
        }
        if patch.from.is_none() {
            *self = Self { id: patch.id, ..Self::new(patch.session_id.clone()) };
        }
        if let Some(chunk) = patch.append {
            if !patch.items.is_empty() || !self.apply_append(&chunk, patch.revision) {
                return false;
            }
        } else {
            self.last_append = None;
            self.install_items(patch.items);
        }
        self.session_id = patch.session_id;
        self.revision = patch.revision;
        self.work = patch.work;
        self.activity = patch.activity;
        self.compactions = patch.compactions.into_iter().collect();
        self.context_usage = patch.context_usage;
        self.plan = patch.plan;
        true
    }

    fn apply_append(&mut self, chunk: &acp::ContentChunk, revision: Revision) -> bool {
        if revision <= self.revision || !matches!(chunk.content, acp::ContentBlock::Text(_)) {
            return false;
        }
        let Some(&index) = self.message_index.get(&chunk.message_id) else { return false };
        let item = &mut self.items[index];
        if !item.is_open() {
            return false;
        }
        let previous = item.revision();
        let (ConversationContent::Assistant(blocks) | ConversationContent::Thought(blocks)) = &mut item.content else {
            return false;
        };
        let Some(acp::ContentBlock::Text(last)) = blocks.last() else { return false };
        let start = last.text.len();
        if !items::append_block(blocks, &chunk.content) {
            return false;
        }
        self.last_append = Some((previous, start));
        self.touch_at(index, revision, false);
        true
    }

    fn install_items(&mut self, items: Vec<ConversationItem>) {
        for item in items {
            let index = usize::try_from(item.id().0).expect("validated item position");
            if let Some(previous) = self.items.get(index) {
                self.revisions.remove(&(previous.revision(), previous.id()));
                if let Some(id) = previous.message_id() {
                    self.message_index.remove(id);
                }
                if let ConversationContent::Tool(tool) = previous.content() {
                    self.tool_index.remove(tool.id());
                }
            }
            self.revisions.insert((item.revision(), item.id()));
            if let Some(message_id) = item.message_id() {
                self.message_index.insert(message_id.clone(), index);
            }
            if let ConversationContent::Tool(tool) = item.content() {
                self.tool_index.insert(tool.id().to_owned(), index);
            }
            if index == self.items.len() {
                self.items.push(item);
            } else {
                self.items[index] = item;
            }
        }
    }

    pub fn apply_event(&mut self, event: &AcpEvent) -> Option<TurnFinished> {
        if let Some(session_id) = event.session_id()
            && *session_id != self.session_id
        {
            self.apply_sub_agent_event(session_id, event);
            return None;
        }
        match event {
            AcpEvent::SessionUpdate(notification) => return self.apply_update(&notification.update),
            AcpEvent::ContextCleared(_) => self.clear(),
            AcpEvent::ConnectionClosed => self.unconfirm(),
            AcpEvent::Artifact(payload) => self.show_artifact(&payload.set),
            AcpEvent::AuthStatusUpdated(_)
            | AcpEvent::McpNotification(_)
            | AcpEvent::ElicitationRequest { .. }
            | AcpEvent::PermissionRequest { .. } => {}
        }
        None
    }

    pub fn clear(&mut self) {
        self.reset(self.session_id.clone());
    }

    pub fn reset(&mut self, session_id: impl Into<acp::SessionId>) {
        *self = Self { revision: self.revision, ..Self::new(session_id) };
        self.advance();
    }

    pub fn unconfirm_sub_agents(&mut self) {
        for index in 0..self.items.len() {
            if self.items[index].is_open() {
                self.update_tool(index, ToolCall::unconfirm_sub_agents);
            }
        }
    }

    pub fn append_notice(&mut self, level: NoticeLevel, text: impl Into<String>) -> ConversationItemId {
        self.push(ItemState::Sealed, ConversationContent::Notice(Notice { level, text: text.into() }))
    }

    pub fn session_id(&self) -> &acp::SessionId {
        &self.session_id
    }

    pub fn id(&self) -> ConversationId {
        self.id
    }

    pub fn revision(&self) -> Revision {
        self.revision
    }

    pub fn items(&self) -> &[ConversationItem] {
        &self.items
    }

    pub fn is_running(&self) -> bool {
        self.work == WorkState::Running
    }

    pub fn activity(&self) -> Activity {
        if self.compactions.values().any(|status| *status == acp::CompactionStatus::InProgress) {
            Activity::Compacting
        } else {
            self.activity
        }
    }

    pub fn plan(&self) -> Option<&acp::PlanItems> {
        self.plan.as_ref()
    }

    /// Every thread in the session, by number.
    pub fn thread(&self, number: u32) -> Option<(&ArtifactSlot, &CommentThread)> {
        self.artifacts().find_map(|artifact| {
            artifact.comments.iter().find(|thread| thread.number == number).map(|thread| (&artifact.slot, thread))
        })
    }

    /// The number the session's next comment takes.
    pub fn next_comment(&self) -> u32 {
        let numbers = self.artifacts().flat_map(|artifact| artifact.comments.iter().map(|thread| thread.number));
        numbers.max().map_or(1, |last| last + 1)
    }

    pub fn context_usage(&self) -> Option<&acp::UsageUpdate> {
        self.context_usage.as_ref()
    }

    pub fn any_running(&self) -> bool {
        self.tool_position(ToolCall::is_running).is_some()
    }

    /// Finalize outstanding work when the upstream agent disappears.
    pub fn cancel_pending(&mut self) {
        self.seal(ToolStatus::Cancelled);
    }

    fn seal(&mut self, status: ToolStatus) {
        if !self.work.is_idle() {
            self.work = WorkState::Idle(status);
        }
        self.compactions.retain(|_, status| *status != acp::CompactionStatus::InProgress);
        self.activity = Activity::Idle;
        let revision = self.advance();
        for item in self.items.iter_mut().filter(|item| item.is_open()) {
            if let ConversationContent::Tool(tool_call) = &mut item.content {
                if status == ToolStatus::Success && tool_call.runs_in_background() {
                    continue;
                }
                tool_call.finalize(status);
            }
            item.state = ItemState::Sealed;
            self.revisions.remove(&(item.revision(), item.id()));
            item.touch(revision, false);
            self.revisions.insert((revision, item.id()));
        }
    }

    fn apply_update(&mut self, update: &acp::SessionUpdate) -> Option<TurnFinished> {
        let running = self.work == WorkState::Running;
        if matches!(update, acp::SessionUpdate::StateUpdate(acp::StateUpdate::Running(_))) && !running {
            self.begin_turn();
        } else if running && let Some(activity) = Activity::after(update) {
            self.set_activity(activity);
        }
        match update {
            acp::SessionUpdate::CompactionUpdate(update) => {
                if !self.work.is_idle() {
                    self.apply_compaction(update);
                }
            }
            acp::SessionUpdate::StateUpdate(acp::StateUpdate::Idle(idle)) if running => {
                return Some(self.finish_turn(idle.stop_reason.clone()));
            }
            acp::SessionUpdate::StateUpdate(acp::StateUpdate::Idle(idle)) => {
                self.settle(ToolStatus::from(idle.stop_reason.as_ref()));
            }
            acp::SessionUpdate::StateUpdate(acp::StateUpdate::Unknown(_)) => self.forget_work(),
            acp::SessionUpdate::UserMessage(message) => {
                self.upsert_message(MessageRole::User, &message.message_id, &message.content);
            }
            acp::SessionUpdate::AgentMessage(message) => {
                self.upsert_message(MessageRole::Assistant, &message.message_id, &message.content);
            }
            acp::SessionUpdate::AgentThought(message) => {
                self.upsert_message(MessageRole::Thought, &message.message_id, &message.content);
            }
            acp::SessionUpdate::SessionMessage(message) => {
                self.upsert_message(MessageRole::User, &message.message_id, &message.content);
            }
            acp::SessionUpdate::UserMessageChunk(chunk) => {
                self.append_message_chunk(MessageRole::User, &chunk.message_id, &chunk.content);
            }
            acp::SessionUpdate::AgentMessageChunk(chunk) => {
                self.append_message_chunk(MessageRole::Assistant, &chunk.message_id, &chunk.content);
            }
            acp::SessionUpdate::AgentThoughtChunk(chunk) => {
                self.append_message_chunk(MessageRole::Thought, &chunk.message_id, &chunk.content);
            }
            acp::SessionUpdate::SessionMessageChunk(chunk) => {
                self.append_message_chunk(MessageRole::User, &chunk.message_id, &chunk.content);
            }
            acp::SessionUpdate::ToolCallUpdate(update) => {
                let index = self.tool_slot(&update.tool_call_id);
                self.update_tool(index, |tool_call| tool_call.apply_update(update));
            }
            acp::SessionUpdate::ToolCallContentChunk(chunk) => {
                let index = self.tool_slot(&chunk.tool_call_id);
                self.update_tool(index, |tool_call| {
                    tool_call.append_content(chunk.content.clone());
                    true
                });
            }
            acp::SessionUpdate::PlanUpdate(update) => {
                if let acp::PlanUpdateContent::Items(items) = &update.plan
                    && self.plan.as_ref() != Some(items)
                {
                    self.plan = Some(items.clone());
                    self.advance();
                }
            }
            acp::SessionUpdate::UsageUpdate(usage) => self.update_usage(usage.clone()),
            acp::SessionUpdate::SubagentUpdate(update) => self.announce_sub_agent(update),
            _ => {}
        }
        None
    }

    fn update_usage(&mut self, mut usage: acp::UsageUpdate) {
        if let Some(previous) = &self.context_usage {
            if usage.used.is_undefined() {
                usage.used = previous.used;
            }
            if usage.size.is_undefined() {
                usage.size = previous.size;
            }
            if usage.cost.is_undefined() {
                usage.cost = previous.cost.clone();
            }
        }
        if self.context_usage.as_ref() != Some(&usage) {
            self.context_usage = Some(usage);
            self.advance();
        }
    }

    fn announce_sub_agent(&mut self, update: &acp::SubagentUpdate) {
        let session_id = &update.session_id;
        if let Some(index) = self
            .tool_position(|tool_call| tool_call.routes(session_id))
            .or_else(|| self.tool_position(|tool_call| tool_call.refers_to(session_id)))
        {
            if self.items[index].is_open() {
                self.update_tool(index, |tool_call| tool_call.announce_sub_agent(update));
            }
            return;
        }
        SubAgent::announce_among(&mut self.unclaimed, update);
    }

    fn tool_position(&self, matches: impl Fn(&ToolCall) -> bool) -> Option<usize> {
        self.items
            .iter()
            .position(|item| matches!(item.content(), ConversationContent::Tool(tool_call) if matches(tool_call)))
    }

    fn is_settled(&self) -> bool {
        self.work.is_idle() && self.tool_position(|tool_call| !tool_call.is_settled()).is_none()
    }

    /// Artifacts referenced by this conversation, excluding other sessions.
    pub fn artifacts(&self) -> impl Iterator<Item = &Artifact> {
        self.items
            .iter()
            .filter_map(|item| match &item.content {
                ConversationContent::Artifact(set) => Some(set.members()),
                _ => None,
            })
            .flatten()
    }

    fn show_artifact(&mut self, artifact: &ArtifactSet) {
        let shown = self.items.iter().position(
            |item| matches!(&item.content, ConversationContent::Artifact(shown) if shown.first.slot == artifact.first.slot),
        );
        let Some(index) = shown else {
            self.push(ItemState::Sealed, ConversationContent::Artifact(artifact.clone()));
            return;
        };
        let content = ConversationContent::Artifact(artifact.clone());
        if self.items[index].content != content {
            self.items[index].content = content;
            self.touch(index, true);
        }
    }

    fn apply_sub_agent_event(&mut self, session_id: &acp::SessionId, event: &AcpEvent) {
        if let Some(index) = self.tool_position(|tool_call| tool_call.routes(session_id)) {
            if self.items[index].is_open() {
                self.update_tool(index, |tool_call| tool_call.apply_sub_agent_event(session_id, event));
            }
        } else if let Some(agent) = self.unclaimed.iter_mut().find(|agent| agent.routes(session_id)) {
            agent.apply_event(event);
        }
    }

    fn routes(&self, session_id: &acp::SessionId) -> bool {
        *session_id == self.session_id
            || self.tool_position(|tool_call| tool_call.routes(session_id)).is_some()
            || self.unclaimed.iter().any(|agent| agent.routes(session_id))
    }

    fn unconfirm(&mut self) {
        if self.work == WorkState::Running {
            self.forget_work();
        }
        self.unconfirm_sub_agents();
    }

    fn forget_work(&mut self) {
        if self.work != WorkState::Unconfirmed {
            self.work = WorkState::Unconfirmed;
            self.advance();
        }
        self.set_activity(Activity::Idle);
    }

    fn begin_turn(&mut self) {
        self.work = WorkState::Running;
        self.activity = Activity::Thinking;
        self.advance();
    }

    /// Update the displayed activity without changing any transcript item.
    pub fn set_activity(&mut self, activity: Activity) {
        if self.activity != activity {
            self.activity = activity;
            self.advance();
        }
    }

    fn finish_turn(&mut self, stop_reason: Option<acp::StopReason>) -> TurnFinished {
        self.seal(ToolStatus::from(stop_reason.as_ref()));
        TurnFinished { stop_reason }
    }

    fn settle(&mut self, status: ToolStatus) {
        if status == ToolStatus::Cancelled && self.any_running() {
            self.seal(status);
        }
        if self.work != WorkState::Idle(status) {
            self.work = WorkState::Idle(status);
            self.advance();
        }
    }

    fn apply_compaction(&mut self, update: &acp::CompactionUpdate) {
        let status = match &update.status {
            MaybeUndefined::Value(status) => status.clone(),
            MaybeUndefined::Undefined if self.compactions.contains_key(&update.compaction_id) => return,
            MaybeUndefined::Undefined | MaybeUndefined::Null => acp::CompactionStatus::InProgress,
        };
        let before = self.activity();
        self.compactions.insert(update.compaction_id.clone(), status);
        if self.activity() != before {
            self.advance();
        }
    }

    fn upsert_message(
        &mut self,
        role: MessageRole,
        message_id: &acp::MessageId,
        content: &MaybeUndefined<Vec<acp::ContentBlock>>,
    ) {
        let blocks = match content {
            MaybeUndefined::Value(blocks) => blocks.clone(),
            MaybeUndefined::Null if self.message_index.contains_key(message_id) => Vec::new(),
            MaybeUndefined::Null | MaybeUndefined::Undefined => return,
        };
        let index = self.message_slot(role, message_id.clone());
        let item = &mut self.items[index];
        let content = role.content(blocks);
        if item.content != content {
            item.content = content;
            self.touch(index, true);
        }
    }

    fn append_message_chunk(&mut self, role: MessageRole, message_id: &acp::MessageId, content: &acp::ContentBlock) {
        let index = self.message_slot(role, message_id.clone());
        let item = &mut self.items[index];
        let rewrites = !item.is_open() || role == MessageRole::User;
        let previous = item.revision();
        let Some(blocks) = role.blocks_mut(&mut item.content) else { return };
        let start = match (blocks.last(), content) {
            (Some(acp::ContentBlock::Text(last)), acp::ContentBlock::Text(_)) if !rewrites => Some(last.text.len()),
            _ => None,
        };
        if items::append_block(blocks, content) {
            self.touch(index, rewrites);
            self.last_append = start.map(|start| (previous, start));
        }
    }

    fn message_slot(&mut self, role: MessageRole, message_id: acp::MessageId) -> usize {
        if let Some(&index) = self.message_index.get(&message_id) {
            return index;
        }
        let index = self.items.len();
        self.push(ItemState::Open, role.content(Vec::new()));
        self.items[index].message_id = Some(message_id.clone());
        self.message_index.insert(message_id, index);
        index
    }

    fn tool_slot(&mut self, id: &acp::ToolCallId) -> usize {
        if let Some(&index) = self.tool_index.get(id.0.as_ref()) {
            return index;
        }
        let index = self.items.len();
        self.push(ItemState::Open, ConversationContent::Tool(ToolCall::new(id.clone())));
        self.tool_index.insert(id.to_string(), index);
        index
    }

    fn push(&mut self, state: ItemState, content: ConversationContent) -> ConversationItemId {
        let id = ConversationItemId(self.items.len() as u64);
        let revision = self.advance();
        self.revisions.insert((revision, id));
        self.items.push(ConversationItem::new(id, revision, state, content));
        id
    }

    fn update_tool(&mut self, index: usize, apply: impl FnOnce(&mut ToolCall) -> bool) {
        let item = &mut self.items[index];
        let open = item.is_open();
        let ConversationContent::Tool(tool_call) = &mut item.content else {
            return;
        };
        let mut changed = apply(tool_call);
        if open {
            let claimed: Vec<_> =
                self.unclaimed.extract_if(.., |agent| tool_call.refers_to(agent.session_id())).collect();
            changed |= !claimed.is_empty();
            tool_call.sub_agents.extend(claimed);
        }
        if !changed {
            return;
        }
        item.state = if tool_call.rendering_final() { ItemState::Sealed } else { ItemState::Open };
        self.touch(index, !open);
    }

    fn touch(&mut self, index: usize, rewrites: bool) {
        let revision = self.advance();
        self.touch_at(index, revision, rewrites);
    }

    fn touch_at(&mut self, index: usize, revision: Revision, rewrites: bool) {
        let item = &mut self.items[index];
        self.revisions.remove(&(item.revision(), item.id()));
        item.touch(revision, rewrites);
        self.revisions.insert((revision, item.id()));
    }

    fn advance(&mut self) -> Revision {
        self.last_append = None;
        self.revision.advance()
    }
}
