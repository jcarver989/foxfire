use crate::hub::ClientId;
use crate::wire;
use agent_client_protocol::v2::schema::SessionId;
use agent_client_protocol::{Error, RawJsonRpcParams, RawJsonRpcRequest};
use foxfire_acp::chat::{ClientMeta, FOXFIRE_META_NAMESPACE, FoxfireMeta, Participant, PromptMeta};
use foxfire_chat::{Ask, ChatChannels, ChatError};
use serde_json::Value;
use std::path::PathBuf;

const MAX_IDENTITY_BYTES: usize = 256;

pub(crate) fn open(directory: PathBuf) -> Option<ChatChannels<ClientId>> {
    let path = directory.display().to_string();
    ChatChannels::open(directory)
        .inspect_err(|error| tracing::warn!(%error, path, "serving no chat, as its directory cannot be used"))
        .ok()
}

pub(crate) fn refusal(error: &ChatError) -> Error {
    let refused = match error {
        ChatError::NotJoined => Error::invalid_request(),
        ChatError::MissingKey | ChatError::Blank | ChatError::TooLong { .. } => Error::invalid_params(),
        ChatError::InUse | ChatError::Unreadable(_) | ChatError::Io(_) => {
            tracing::warn!(%error, "chat failed");
            Error::internal_error()
        }
    };
    refused.data(error.to_string())
}

pub(crate) fn introduced(request: &RawJsonRpcRequest) -> Option<Participant> {
    let meta = wire::field(request.params.as_ref(), "_meta").and_then(Value::as_object);
    let Participant { id, name } = ClientMeta::from_meta(meta).participant?;
    let (id, name) = (id.trim(), name.trim());
    let valid = [id, name].iter().all(|text| !text.is_empty() && text.len() <= MAX_IDENTITY_BYTES);
    valid.then(|| Participant { id: id.to_owned(), name: name.to_owned() })
}

pub(crate) fn take_ask(request: &mut RawJsonRpcRequest, session: String, author: Option<Participant>) -> Option<Ask> {
    let RawJsonRpcParams::Object(params) = request.params.as_mut()? else { return None };
    let meta = params.get_mut("_meta").and_then(Value::as_object_mut);
    let PromptMeta { sources } = PromptMeta::from_meta(meta.as_deref());
    if let Some(meta) = meta
        && meta.remove(FOXFIRE_META_NAMESPACE).is_some()
        && meta.is_empty()
    {
        params.remove("_meta");
    }
    let author = author?;
    let texts =
        params.get("prompt")?.as_array()?.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str());
    Some(Ask { session_id: SessionId::new(session), author, body: texts.collect::<Vec<_>>().join("\n"), sources })
}
