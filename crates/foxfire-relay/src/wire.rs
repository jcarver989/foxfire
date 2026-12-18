use agent_client_protocol::v2::schema::{ContentBlock, Meta, PromptCapabilities, PromptRequest};
use agent_client_protocol::{
    Error, RawJsonRpcId, RawJsonRpcMessage, RawJsonRpcNotification, RawJsonRpcParams, RawJsonRpcResponse,
    TransportFrame,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

pub(crate) fn params(params: impl Serialize) -> Option<RawJsonRpcParams> {
    RawJsonRpcParams::from_value(serde_json::to_value(params).ok()?).ok().flatten()
}

pub(crate) fn notification(method: &str, params: impl Serialize) -> TransportFrame {
    let notification = RawJsonRpcNotification { method: method.into(), params: self::params(params) };
    TransportFrame::Single(RawJsonRpcMessage::Notification(notification))
}

pub(crate) fn response(id: RawJsonRpcId, result: Result<Value, Error>) -> TransportFrame {
    let response = RawJsonRpcResponse::new(id, result.map_err(|e| Box::new(e.into())));
    TransportFrame::Single(response.into())
}

pub(crate) fn result(id: RawJsonRpcId, result: impl Serialize) -> TransportFrame {
    response(id, Ok(serde_json::to_value(result).unwrap_or(Value::Null)))
}

pub(crate) fn failure(id: RawJsonRpcId, error: Error) -> TransportFrame {
    response(id, Err(error))
}

pub(crate) fn cancel(id: i64) -> TransportFrame {
    notification("$/cancel_request", serde_json::json!({ "requestId": id }))
}

pub(crate) fn readdress(response: RawJsonRpcResponse, id: RawJsonRpcId) -> RawJsonRpcResponse {
    match response {
        RawJsonRpcResponse::Result { result, .. } => RawJsonRpcResponse::Result { id, result },
        RawJsonRpcResponse::Error { error, .. } => RawJsonRpcResponse::Error { id, error },
    }
}

pub(crate) fn field<'a>(params: Option<&'a RawJsonRpcParams>, name: &str) -> Option<&'a Value> {
    match params? {
        RawJsonRpcParams::Object(object) => object.get(name),
        RawJsonRpcParams::Array(_) => None,
    }
}

pub(crate) fn session_of(params: Option<&RawJsonRpcParams>) -> Option<String> {
    field(params, "sessionId").and_then(Value::as_str).map(str::to_owned)
}

pub(crate) fn parse<T: DeserializeOwned>(params: Option<RawJsonRpcParams>) -> Result<T, Error> {
    let params = params.map_or(Value::Null, RawJsonRpcParams::into_value);
    serde_json::from_value(params).map_err(|error| Error::invalid_params().data(error.to_string()))
}

pub(crate) fn parse_prompt(
    params: Option<&RawJsonRpcParams>,
    caps: Option<&PromptCapabilities>,
) -> Result<PromptRequest, Error> {
    let request: PromptRequest = parse(params.cloned())?;
    if request.session_id.0.is_empty() || request.prompt.is_empty() {
        return Err(Error::invalid_params().data("sessionId and prompt must not be empty"));
    }
    if field(params, "_meta").is_some_and(|meta| !meta.is_object() && !meta.is_null()) {
        return Err(Error::invalid_params().data("_meta must be an object or null"));
    }
    let supported = request.prompt.iter().enumerate().all(|(index, block)| match block {
        ContentBlock::Text(_) | ContentBlock::ResourceLink(_) => true,
        ContentBlock::Image(_) => caps.is_some_and(|c| c.image.is_some()),
        ContentBlock::Audio(_) => caps.is_some_and(|c| c.audio.is_some()),
        ContentBlock::Resource(_) => caps.is_some_and(|c| c.embedded_context.is_some()),
        ContentBlock::Skill(_) => caps.and_then(|c| c.skill.as_ref()).is_some_and(|s| index == 0 || s.inline.is_some()),
        _ => false,
    });
    supported.then_some(request).ok_or_else(|| Error::invalid_params().data("unsupported prompt content"))
}

pub(crate) fn merge(meta: &mut Option<Meta>, addition: Meta) {
    for (namespace, value) in addition {
        let meta = meta.get_or_insert_default();
        match (meta.get_mut(&namespace), value) {
            (Some(Value::Object(existing)), Value::Object(added)) => existing.extend(added),
            (_, value) => {
                meta.insert(namespace, value);
            }
        }
    }
}
