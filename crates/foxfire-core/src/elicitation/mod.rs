mod form;

pub use form::{
    FieldError, FieldInput, FormError, FormField, FormFieldKind, SelectOption, accept_content, form_fields,
};

use agent_client_protocol::RawJsonRpcId;
use agent_client_protocol::schema::IndexMap;
use agent_client_protocol::v2::schema::{
    CancelledPermissionOutcome, ElicitationAcceptAction, ElicitationAction, ElicitationContentValue,
    RequestPermissionOutcome, SelectedPermissionOutcome,
};
pub use foxfire_acp::artifact_review::{ArtifactReviewElicitationMeta, ArtifactReviewSubmission};
use futures::future::AbortHandle;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};

pub use foxfire_acp::elicitation::{Elicitation, PermissionChoice, PermissionKind};

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ElicitationId(pub u64);

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum ElicitationAnswer {
    Accept(Option<IndexMap<String, ElicitationContentValue>>),
    /// Picks one of a [`Elicitation::Permission`]'s choices by its id.
    Choose(String),
    Decline,
    Cancel,
}

impl ElicitationId {
    pub fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

impl ElicitationAnswer {
    /// Answers an [`Elicitation::ArtifactReview`] with the reviewer's verdict.
    pub fn review(submission: &ArtifactReviewSubmission) -> Self {
        Self::accept_strings(submission.fields())
    }

    pub fn accept_strings<'a, 'b>(content: impl IntoIterator<Item = (&'a str, &'b str)>) -> Self {
        Self::Accept(Some(
            content
                .into_iter()
                .map(|(name, value)| (name.to_string(), ElicitationContentValue::String(value.to_string())))
                .collect(),
        ))
    }

    pub(crate) fn into_action(self) -> ElicitationAction {
        match self {
            Self::Accept(content) => ElicitationAction::Accept(ElicitationAcceptAction::new().content(content)),
            Self::Choose(_) | Self::Decline => ElicitationAction::Decline,
            Self::Cancel => ElicitationAction::Cancel,
        }
    }

    pub(crate) fn into_outcome(self) -> RequestPermissionOutcome {
        match self {
            Self::Choose(option) => RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(option)),
            Self::Accept(_) | Self::Decline | Self::Cancel => {
                RequestPermissionOutcome::Cancelled(CancelledPermissionOutcome::new())
            }
        }
    }
}

/// An unanswered question. Dropping it delivers cancellation to its origin.
pub struct PendingElicitation {
    pub(crate) id: ElicitationId,
    pub(crate) elicitation: Elicitation,
    pub request_id: RawJsonRpcId,
    pub(crate) session: Option<String>,
    pub(crate) withdrawal: Option<AbortHandle>,
    reply: Option<Box<dyn FnOnce(ElicitationAnswer) + Send>>,
}

impl PendingElicitation {
    pub fn new(
        request_id: RawJsonRpcId,
        elicitation: Elicitation,
        reply: impl FnOnce(ElicitationAnswer) + Send + 'static,
    ) -> Self {
        Self {
            session: None,
            withdrawal: None,
            id: ElicitationId::next(),
            elicitation,
            request_id,
            reply: Some(Box::new(reply)),
        }
    }

    pub fn answer(mut self, answer: ElicitationAnswer) {
        if let Some(reply) = self.reply.take() {
            reply(answer);
        }
    }
}

impl Drop for PendingElicitation {
    fn drop(&mut self) {
        if let Some(watch) = self.withdrawal.take() {
            watch.abort();
        }
        if let Some(reply) = self.reply.take() {
            reply(ElicitationAnswer::Cancel);
        }
    }
}
