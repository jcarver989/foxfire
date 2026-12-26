use crate::meta::{from_meta, to_meta};
use agent_client_protocol::v2::schema::{AgentCapabilities, Meta, PromptRequest};
use agent_client_protocol::{JsonRpcRequest, JsonRpcResponse};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct FoxfirePromptCapabilities {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub enqueue_prompt: bool,
}

impl FoxfirePromptCapabilities {
    pub fn of(capabilities: &AgentCapabilities) -> Self {
        let prompt = capabilities.session.as_ref().and_then(|session| session.prompt.as_ref());
        from_meta(prompt.and_then(|prompt| prompt.meta.as_ref()), Some(META_NAMESPACE))
    }

    #[must_use]
    pub fn to_meta(&self) -> Meta {
        to_meta(self, Some(META_NAMESPACE)).unwrap_or_default()
    }
}

/// Submits a prompt without waiting for the agent to insert it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonRpcRequest)]
#[request(method = "_foxfire/enqueue_prompt", response = EnqueuePromptResponse)]
#[serde(transparent)]
pub struct EnqueuePromptParams(pub PromptRequest);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonRpcResponse)]
pub struct EnqueuePromptResponse {}

const META_NAMESPACE: &str = "foxfire";
