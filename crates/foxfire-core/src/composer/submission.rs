use crate::composer::attachment::PromptAttachment;
use agent_client_protocol::v2::schema as acp;
use foxfire_acp::artifact::comment::ArtifactComment;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
pub struct Submission {
    pub text: String,
    pub mentions: Vec<PromptAttachment>,
    pub media: Vec<PromptAttachment>,
    /// Comments on artifacts, each sent as a block of its own after the text.
    pub comments: Vec<ArtifactComment>,
    pub links: Vec<acp::ResourceLink>,
    /// Passed to the agent on the first block that takes metadata.
    #[serde(default)]
    pub meta: Option<acp::Meta>,
    /// Repeated by a client retrying this submission. A new key is generated without one.
    #[serde(default)]
    pub idempotency_key: Option<acp::IdempotencyKey>,
}

impl Submission {
    pub fn attachments(&self) -> Vec<PromptAttachment> {
        self.mentions.iter().chain(&self.media).cloned().collect()
    }

    /// Puts a prompt that never ran back on its own line after whatever the
    /// user typed since, so restoring it never discards the newer draft.
    pub fn restore_onto(&self, draft: &str) -> String {
        match (draft.is_empty(), self.text.is_empty()) {
            (true, _) => self.text.clone(),
            (false, true) => draft.to_owned(),
            (false, false) => format!("{draft}\n{}", self.text),
        }
    }
}

impl From<&str> for Submission {
    fn from(text: &str) -> Self {
        Self { text: text.to_owned(), ..Self::default() }
    }
}
