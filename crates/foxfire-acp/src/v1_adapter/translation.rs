use super::To::{self, Agent, Client};
use super::updates::{self, Ids, Session};
use agent_client_protocol::{
    Error, ErrorCode, RawJsonRpcId as Id, RawJsonRpcMessage as Message, RawJsonRpcNotification,
    RawJsonRpcParams as Params, RawJsonRpcRequest as Request, RawJsonRpcResponse as Response,
};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};

type Routed = Vec<(To, Message)>;

/// The client's view of a v1 agent, kept so v1 replies can be told in v2 terms.
pub(super) struct V1Peer {
    /// The v1 methods v2 makes baseline that this agent has.
    supported: HashSet<&'static str>,
    pending: HashMap<Id, Pending>,
    sessions: HashMap<String, Session>,
    ids: Ids,
}

/// A client request sent on to the agent whose answer needs translating.
enum Pending {
    Setup { resumed: Option<String>, replayed: bool },
    Prompt { session_id: String },
    ConfigOption { session_id: String },
    Mode { session_id: String, mode_id: String },
}

impl V1Peer {
    /// Reads a v1 agent's answer to `initialize`, and gives the answer the client expects.
    pub(super) fn introduce(result: &mut Value) -> Self {
        let capabilities = &result["agentCapabilities"];
        let marked = |path: &str| capabilities.pointer(path).is_some_and(|marker| !marker.is_null());
        let markers = [
            ("session/resume", "/sessionCapabilities/resume"),
            ("session/list", "/sessionCapabilities/list"),
            ("session/close", "/sessionCapabilities/close"),
            ("logout", "/auth/logout"),
        ];
        let mut supported: HashSet<&'static str> =
            markers.into_iter().filter(|(_, path)| marked(path)).map(|(method, _)| method).collect();
        if capabilities["loadSession"] == true {
            supported.insert("session/load");
        }
        let mut prompt = Map::new();
        for kind in ["image", "audio", "embeddedContext"] {
            if capabilities.pointer(&format!("/promptCapabilities/{kind}")) == Some(&Value::Bool(true)) {
                prompt.insert(kind.to_owned(), json!({}));
            }
        }
        let mut mcp = json!({ "stdio": {} });
        if capabilities.pointer("/mcpCapabilities/http") == Some(&Value::Bool(true)) {
            mcp["http"] = json!({});
        }
        let mut session = json!({ "prompt": prompt, "mcp": mcp });
        for extra in ["additionalDirectories", "delete"] {
            if let Some(marker) =
                capabilities.pointer(&format!("/sessionCapabilities/{extra}")).filter(|m| m.is_object())
            {
                session[extra] = marker.clone();
            }
        }
        let mut introduced = json!({
            "protocolVersion": 2,
            "info": result.get("agentInfo").cloned().unwrap_or_else(|| json!({ "name": "unknown", "version": "unknown" })),
            "capabilities": { "session": session },
            "authMethods": array(&result["authMethods"]).iter().map(auth_method).collect::<Vec<_>>(),
        });
        copy_meta(capabilities, &mut introduced["capabilities"]);
        copy_meta(result, &mut introduced);
        *result = introduced;
        Self { supported, pending: HashMap::new(), sessions: HashMap::new(), ids: Ids::default() }
    }

    pub(super) fn route(&mut self, to: To, message: Message) -> Result<Routed, Error> {
        match (to, message) {
            (Agent, Message::Request(r)) => self.client_request(r),
            (Agent, Message::Notification(n)) if n.method.as_ref() == "session/cancel" => {
                let cancelled = self.drop_held(session_id(n.params.as_ref()));
                let mut out = vec![(Agent, n.into())];
                out.extend(cancelled);
                Ok(out)
            }
            (Client, Message::Request(mut r)) if r.method.as_ref() == "session/request_permission" => {
                if let Some(Params::Object(fields)) = &mut r.params {
                    permission_request(fields);
                }
                Ok(vec![(Client, r.into())])
            }
            (Client, Message::Notification(mut n)) if n.method.as_ref() == "session/update" => {
                let session = self.sessions.entry(session_id(n.params.as_ref()).to_owned()).or_default();
                if !session.silent
                    && let Some(Params::Object(fields)) = &mut n.params
                    && let Some(update) = fields.get_mut("update")
                    && let Some(converted) = updates::convert(session, &mut self.ids, update.take())
                {
                    *update = converted;
                    return Ok(vec![(Client, n.into())]);
                }
                Ok(Vec::new())
            }
            (Client, Message::Response(r)) => match self.pending.remove(r.id()) {
                Some(pending) => Ok(self.answer(pending, r)),
                None => Ok(vec![(Client, r.into())]),
            },
            (to, message) => Ok(vec![(to, message)]),
        }
    }

    fn client_request(&mut self, mut r: Request) -> Result<Routed, Error> {
        let session_id = session_id(r.params.as_ref());
        match r.method.as_ref() {
            "session/new" => {
                self.pending.insert(r.id.clone(), Pending::Setup { resumed: None, replayed: false });
                session_params(&mut r.params);
            }
            "session/resume" => {
                let replayed = field(r.params.as_ref(), "replayFrom").is_some_and(|from| !from.is_null());
                let load = self.supported.contains("session/load");
                let silent = match (replayed, self.supported.contains("session/resume"), load) {
                    (true, _, true) | (false, true, _) => false,
                    (false, false, true) => true,
                    _ => {
                        return Ok(vec![failure(
                            r.id,
                            ErrorCode::METHOD_NOT_FOUND,
                            "the agent cannot replay its sessions",
                        )]);
                    }
                };
                if replayed || silent {
                    r.method = "session/load".into();
                }
                let session = self.sessions.entry(session_id.to_owned()).or_default();
                session.messages.reset();
                session.silent = silent;
                self.pending.insert(r.id.clone(), Pending::Setup { resumed: Some(session_id.to_owned()), replayed });
                session_params(&mut r.params);
            }
            "session/prompt" => {
                let session = self.sessions.entry(session_id.to_owned()).or_default();
                if !session.prompting {
                    return Ok(self.start_prompt(r));
                }
                session.held.push_back(r);
                return Ok(Vec::new());
            }
            "session/set_config_option" => {
                let session_id = session_id.to_owned();
                let legacy = self.sessions.get(&session_id).is_some_and(Session::uses_legacy_mode);
                let pending = if legacy
                    && field(r.params.as_ref(), "configId").and_then(Value::as_str) == Some(updates::MODE_OPTION)
                {
                    let mode_id =
                        field(r.params.as_ref(), "value").and_then(Value::as_str).unwrap_or_default().to_owned();
                    r.method = "session/set_mode".into();
                    r.params = Params::from_value(json!({ "sessionId": session_id, "modeId": mode_id }))?;
                    Pending::Mode { session_id, mode_id }
                } else {
                    if let Some(Params::Object(fields)) = &mut r.params
                        && fields.get("type").is_some_and(|t| t == "id")
                    {
                        fields.remove("type");
                    }
                    Pending::ConfigOption { session_id }
                };
                self.pending.insert(r.id.clone(), pending);
            }
            "session/list" if !self.supported.contains("session/list") => {
                return Ok(vec![reply(r.id, json!({"sessions": []}))]);
            }
            "session/close" if !self.supported.contains("session/close") => {
                let mut out = self.drop_held(session_id);
                out.push((Agent, Message::notification("session/cancel".into(), json!({"sessionId": session_id}))?));
                out.push(reply(r.id, json!({})));
                return Ok(out);
            }
            "auth/login" => r.method = "authenticate".into(),
            "auth/logout" if self.supported.contains("logout") => r.method = "logout".into(),
            "auth/logout" => return Ok(vec![failure(r.id, ErrorCode::METHOD_NOT_FOUND, "the agent cannot log out")]),
            _ => {}
        }
        Ok(vec![(Agent, r.into())])
    }

    fn drop_held(&mut self, session_id: &str) -> Routed {
        self.sessions
            .get_mut(session_id)
            .into_iter()
            .flat_map(|s| s.held.drain(..))
            .map(|r| failure(r.id, ErrorCode::REQUEST_CANCELLED, "the prompt was cancelled"))
            .collect()
    }

    /// v2 acknowledges insertion immediately; the eventual v1 reply ends the turn instead.
    fn start_prompt(&mut self, mut r: Request) -> Routed {
        if let Some(Params::Object(fields)) = &mut r.params {
            fields.remove("idempotencyKey");
        }
        let session_id = session_id(r.params.as_ref());
        let session = self.sessions.entry(session_id.to_owned()).or_default();
        session.prompting = true;
        session.messages.reset();
        self.pending.insert(r.id.clone(), Pending::Prompt { session_id: session_id.to_owned() });
        let message_id = self.ids.next("user");
        let inserted = update(
            session_id,
            json!({"sessionUpdate": "user_message", "messageId": message_id, "content": field(r.params.as_ref(), "prompt")}),
        );
        let running = update(session_id, json!({"sessionUpdate": "state_update", "state": "running"}));
        let accepted = reply(r.id.clone(), json!({"messageId": message_id}));
        vec![(Agent, r.into()), inserted, running, accepted]
    }

    fn answer(&mut self, pending: Pending, r: Response) -> Routed {
        if let Pending::Prompt { session_id } = pending {
            let mut idle = json!({"sessionUpdate": "state_update", "state": "idle"});
            match r {
                Response::Error { error, .. } => {
                    idle["stopReason"] = json!("error");
                    idle["error"] = json!(error);
                }
                Response::Result { result, .. } => {
                    if let Some(reason) = result.get("stopReason") {
                        idle["stopReason"] = reason.clone();
                    }
                }
            }
            let session = self.sessions.entry(session_id.clone()).or_default();
            session.prompting = false;
            session.messages.reset();
            let mut out = vec![update(&session_id, idle)];
            if let Some(next) = session.held.pop_front() {
                out.extend(self.start_prompt(next));
            }
            return out;
        }
        let mut out = Vec::new();
        match (pending, r) {
            (Pending::Setup { resumed, replayed }, r) => {
                if let Some(session) = resumed.as_ref().and_then(|id| self.sessions.get_mut(id)) {
                    session.silent = false;
                }
                let Response::Result { id, result } = r else {
                    return vec![(Client, r.into())];
                };
                let session_id = resumed.as_deref().unwrap_or_else(|| result["sessionId"].as_str().unwrap_or_default());
                if replayed {
                    out.push(update(session_id, json!({"sessionUpdate": "replay_complete"})));
                }
                if resumed.is_some() {
                    out.push(update(session_id, json!({"sessionUpdate": "state_update", "state": "idle"})));
                }
                let session = self.sessions.entry(session_id.to_owned()).or_default();
                out.push(reply(id, updates::setup_result(session, result)));
            }
            (Pending::ConfigOption { session_id }, Response::Result { id, result }) => {
                let session = self.sessions.entry(session_id).or_default();
                updates::set_options(session, &result["configOptions"]);
                out.push(reply(id, json!({ "configOptions": session.options() })));
            }
            (Pending::Mode { session_id, mode_id }, Response::Result { id, .. }) => {
                let session = self.sessions.entry(session_id).or_default();
                updates::choose_mode(session, &mode_id);
                out.push(reply(id, json!({ "configOptions": session.options() })));
            }
            (_, r) => out.push((Client, r.into())),
        }
        out
    }
}

fn auth_method(method: &Value) -> Value {
    let mut method = method.clone();
    let Some(fields) = method.as_object_mut() else {
        return method;
    };
    if let Some(id) = fields.remove("id") {
        fields.insert("methodId".to_owned(), id);
    }
    fields.entry("type").or_insert_with(|| json!("agent"));
    if let Some(Value::Object(env)) = fields.get("env") {
        let entries: Vec<Value> = env.iter().map(|(name, value)| json!({ "name": name, "value": value })).collect();
        fields.insert("env".to_owned(), Value::Array(entries));
    }
    method
}

/// v1 needs `mcpServers`, and stdio servers without a `type` but with `args` and `env`.
fn session_params(params: &mut Option<Params>) {
    if let Params::Object(fields) = params.get_or_insert_with(|| Params::Object(Map::new())) {
        fields.remove("replayFrom");
        let servers = fields.get("mcpServers").map_or_default(array).iter().map(mcp_server).collect();
        fields.insert("mcpServers".into(), Value::Array(servers));
    }
}

fn mcp_server(server: &Value) -> Value {
    let mut server = server.clone();
    let Some(fields) = server.as_object_mut() else {
        return server;
    };
    match fields.get("type").and_then(Value::as_str) {
        Some("stdio") | None => {
            fields.remove("type");
            fields.entry("args").or_insert_with(|| json!([]));
            fields.entry("env").or_insert_with(|| json!([]));
        }
        Some("http") => {
            fields.entry("headers").or_insert_with(|| json!([]));
        }
        Some(_) => {}
    }
    server
}

fn permission_request(fields: &mut Map<String, Value>) {
    let tool_call = fields.remove("toolCall").unwrap_or_default();
    let title = tool_call["title"].as_str().unwrap_or("Allow the agent to continue?");
    fields.insert("title".into(), json!(title));
    fields.insert("subject".into(), json!({"type": "tool_call", "toolCall": updates::tool_call(tool_call)}));
}

fn copy_meta(from: &Value, to: &mut Value) {
    if let Some(meta) = from.get("_meta").filter(|meta| meta.is_object()) {
        to["_meta"] = meta.clone();
    }
}

fn array(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn field<'a>(params: Option<&'a Params>, key: &str) -> Option<&'a Value> {
    match params {
        Some(Params::Object(fields)) => fields.get(key),
        _ => None,
    }
}

fn session_id(params: Option<&Params>) -> &str {
    field(params, "sessionId").and_then(Value::as_str).unwrap_or_default()
}

fn update(session_id: &str, update: Value) -> (To, Message) {
    let fields = [("sessionId".into(), json!(session_id)), ("update".into(), update)];
    let params = Some(Params::Object(fields.into_iter().collect()));
    (Client, RawJsonRpcNotification { method: "session/update".into(), params }.into())
}

fn reply(id: Id, result: Value) -> (To, Message) {
    (Client, Message::response(id, Ok(result)))
}

fn failure(id: Id, code: ErrorCode, reason: &str) -> (To, Message) {
    (Client, Message::response(id, Err(Error::new(code, reason))))
}
