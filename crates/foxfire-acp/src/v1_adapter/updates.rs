use agent_client_protocol::RawJsonRpcRequest;
use serde_json::{Value, json};
use similar::TextDiff;
use std::collections::VecDeque;

/// The config option that stands for a v1 agent's modes, which v2 has no other way to show.
pub(super) const MODE_OPTION: &str = "mode";

/// What the adapter keeps about one of the agent's sessions.
#[derive(Default)]
pub(super) struct Session {
    options: Vec<Value>,
    legacy_mode: Option<Value>,
    /// Whether a v1 prompt is running, which is the only time a v1 agent can be busy.
    pub(super) prompting: bool,
    /// Prompts sent while another runs, held as v2 holds them until the agent can take them.
    pub(super) held: VecDeque<RawJsonRpcRequest>,
    pub(super) messages: Messages,
    /// Whether a load stands in for a resume without replay, so its history goes unreported.
    pub(super) silent: bool,
}

impl Session {
    pub(super) fn uses_legacy_mode(&self) -> bool {
        self.legacy_mode.is_some()
            && !self.options.iter().any(|o| o["category"] == "mode" || o["configId"] == MODE_OPTION)
    }

    pub(super) fn options(&self) -> Vec<&Value> {
        self.options.iter().chain(self.legacy_mode.iter().filter(|_| self.uses_legacy_mode())).collect()
    }
}

/// Names the messages a v1 agent streams without IDs. Chunks of one kind in a row are one message.
#[derive(Default)]
pub(super) struct Messages {
    current: Option<(String, String)>,
}

#[derive(Default)]
pub(super) struct Ids {
    issued: u64,
}

impl Messages {
    pub(super) fn reset(&mut self) {
        self.current = None;
    }

    fn id_for(&mut self, kind: &str, given: Option<&str>, ids: &mut Ids) -> String {
        let id = match (given, &self.current) {
            (Some(given), _) => given.to_owned(),
            (None, Some((current_kind, id))) if current_kind == kind => id.clone(),
            (None, _) => ids.next(kind.trim_end_matches("_chunk")),
        };
        self.current = Some((kind.to_owned(), id.clone()));
        id
    }
}

impl Ids {
    pub(super) fn next(&mut self, kind: &str) -> String {
        self.issued += 1;
        format!("v1-{kind}-{}", self.issued)
    }
}

/// Tells a v1 `sessionUpdate` in v2 terms, or nothing when v2 has no counterpart or the client has it already.
pub(super) fn convert(session: &mut Session, ids: &mut Ids, mut update: Value) -> Option<Value> {
    let kind = update.get("sessionUpdate").and_then(Value::as_str)?.to_owned();
    match kind.as_str() {
        "user_message_chunk" if session.prompting => None,
        "user_message_chunk" | "agent_message_chunk" | "agent_thought_chunk" => {
            let given = update.get("messageId").and_then(Value::as_str).map(str::to_owned);
            update["messageId"] = json!(session.messages.id_for(&kind, given.as_deref(), ids));
            Some(update)
        }
        "tool_call" | "tool_call_update" => {
            session.messages.reset();
            update["sessionUpdate"] = json!("tool_call_update");
            Some(tool_call(update))
        }
        "plan" => {
            session.messages.reset();
            let mut plan = json!({ "type": "items", "planId": "plan", "entries": update["entries"].take() });
            if let Some(meta) = update.get("_meta") {
                plan["_meta"] = meta.clone();
            }
            Some(json!({ "sessionUpdate": "plan_update", "plan": plan }))
        }
        "current_mode_update" => {
            choose_mode(session, update["currentModeId"].as_str().unwrap_or_default());
            session.uses_legacy_mode().then(|| options_update(session))
        }
        "config_option_update" => {
            set_options(session, &update["configOptions"]);
            Some(options_update(session))
        }
        "available_commands_update" => {
            for command in update["availableCommands"].as_array_mut().into_iter().flatten() {
                tag(command, "command");
                if let Some(input) = command.get_mut("input").filter(|input| input.is_object()) {
                    tag(input, "text");
                }
            }
            Some(update)
        }
        _ => Some(update),
    }
}

/// v2 creates and patches a tool call with the same update, has no client terminals, and wants diffs as changes.
pub(super) fn tool_call(mut tool_call: Value) -> Value {
    if let Some(content) = tool_call.get_mut("content").and_then(Value::as_array_mut) {
        content.retain(|item| item["type"] != "terminal");
        for item in content.iter_mut().filter(|item| item["type"] == "diff") {
            *item = diff(item);
        }
    }
    for location in tool_call.get_mut("locations").and_then(Value::as_array_mut).into_iter().flatten() {
        if location["line"] == 0
            && let Some(fields) = location.as_object_mut()
        {
            fields.remove("line");
        }
    }
    tool_call
}

/// The v2 answer to a v1 `session/new`, `session/load` or `session/resume`, whose modes become a config option.
pub(super) fn setup_result(session: &mut Session, mut result: Value) -> Value {
    let modes = result.get_mut("modes").map(Value::take).filter(Value::is_object);
    if result.get("configOptions").is_some_and(Value::is_array) {
        set_options(session, &result["configOptions"]);
    }
    if let Some(modes) = modes {
        session.legacy_mode = Some(mode_option(&modes));
    }
    if let Some(fields) = result.as_object_mut() {
        fields.remove("modes");
        fields.remove("models");
        fields.insert("configOptions".to_owned(), json!(session.options()));
    }
    result
}

/// Takes the agent's v1 options, keeping the mode option made from its modes.
pub(super) fn set_options(session: &mut Session, options: &Value) {
    session.options = options.as_array().into_iter().flatten().map(config_option).collect();
}

pub(super) fn choose_mode(session: &mut Session, mode_id: &str) {
    if let Some(option) = &mut session.legacy_mode {
        option["currentValue"] = json!(mode_id);
    }
}

fn mode_option(modes: &Value) -> Value {
    let choices: Vec<Value> = modes["availableModes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|mode| {
            let mut choice = json!({ "value": mode["id"], "name": mode["name"] });
            if let Some(description) = mode.get("description").filter(|description| description.is_string()) {
                choice["description"] = description.clone();
            }
            choice
        })
        .collect();
    json!({
        "configId": MODE_OPTION,
        "name": "Mode",
        "category": "mode",
        "type": "select",
        "currentValue": modes["currentModeId"],
        "options": choices,
    })
}

fn options_update(session: &Session) -> Value {
    json!({ "sessionUpdate": "config_option_update", "configOptions": session.options() })
}

/// v2 names an option's ID `configId` and a group's `groupId`.
fn config_option(option: &Value) -> Value {
    let mut option = option.clone();
    rename(&mut option, "id", "configId");
    for choice in option.get_mut("options").and_then(Value::as_array_mut).into_iter().flatten() {
        rename(choice, "group", "groupId");
    }
    option
}

fn diff(item: &Value) -> Value {
    let path = item["path"].as_str().unwrap_or_default();
    let old = item["oldText"].as_str();
    let new = item["newText"].as_str().unwrap_or_default();
    let operation = if old.is_some() { "modify" } else { "add" };
    let mut diff = json!({
        "type": "diff",
        "changes": [{ "operation": operation, "path": path, "fileType": "text" }],
        "patch": { "format": "git_patch", "text": git_patch(path, old, new) },
    });
    if let Some(meta) = item.get("_meta").filter(|meta| meta.is_object()) {
        diff["_meta"] = meta.clone();
    }
    diff
}

/// Many v1 agents send only the edited snippet as `oldText`, so its line numbers count from the snippet.
fn git_patch(path: &str, old: Option<&str>, new: &str) -> String {
    let mut text = format!("diff --git {path} {path}\n");
    if old.is_none() {
        text.push_str("new file mode 100644\n");
    }
    let from = if old.is_some() { path } else { "/dev/null" };
    text.push_str(&TextDiff::from_lines(old.unwrap_or_default(), new).unified_diff().header(from, path).to_string());
    text
}

fn tag(value: &mut Value, kind: &str) {
    if let Some(fields) = value.as_object_mut() {
        fields.entry("type").or_insert_with(|| json!(kind));
    }
}

fn rename(value: &mut Value, from: &str, to: &str) {
    if let Some(fields) = value.as_object_mut()
        && let Some(found) = fields.remove(from)
    {
        fields.insert(to.to_owned(), found);
    }
}
