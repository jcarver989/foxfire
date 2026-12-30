mod form;

pub use form::{
    FieldError, FieldInput, FormError, FormField, FormFieldKind, SelectOption, accept_content, form_content,
    form_fields,
};

use agent_client_protocol::RawJsonRpcId;
use agent_client_protocol::v2::schema::{
    CancelledPermissionOutcome, ElicitationAcceptAction, ElicitationAction, ElicitationContentValue,
    RequestPermissionOutcome, SelectedPermissionOutcome,
};
pub use foxfire_acp::artifact_review::{ArtifactReviewElicitationMeta, ArtifactReviewSubmission};
use futures::future::AbortHandle;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};

pub use foxfire_acp::elicitation::{Answer as ElicitationAnswer, Elicitation, PermissionChoice, PermissionKind};

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ElicitationId(pub u64);

impl ElicitationId {
    pub fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

fn into_action(answer: ElicitationAnswer, question: &Elicitation) -> ElicitationAction {
    use ElicitationAnswer as Answer;
    let content = match (question, answer) {
        (Elicitation::Url { .. }, Answer::Accept) => None,
        (Elicitation::Form { fields, .. }, Answer::Form(inputs)) => {
            let Some(content) = form_content(fields, &inputs) else {
                return ElicitationAction::Decline;
            };
            Some(content)
        }
        (Elicitation::ArtifactReview(_), Answer::Review(review)) => Some(
            review
                .fields()
                .map(|(name, value)| (name.to_owned(), ElicitationContentValue::String(value.to_owned())))
                .collect(),
        ),
        (_, Answer::Cancel) => return ElicitationAction::Cancel,
        _ => return ElicitationAction::Decline,
    };
    ElicitationAction::Accept(ElicitationAcceptAction::new().content(content))
}

pub(crate) fn into_outcome(answer: ElicitationAnswer) -> RequestPermissionOutcome {
    match answer {
        ElicitationAnswer::Choose(option) => RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(option)),
        _ => RequestPermissionOutcome::Cancelled(CancelledPermissionOutcome::new()),
    }
}

type Reply = Box<dyn FnOnce(&Elicitation, ElicitationAnswer) + Send>;

/// An unanswered question. Dropping it delivers cancellation to its origin.
pub struct PendingElicitation {
    pub(crate) id: ElicitationId,
    pub(crate) elicitation: Elicitation,
    pub request_id: RawJsonRpcId,
    pub(crate) session: Option<String>,
    pub(crate) withdrawal: Option<AbortHandle>,
    reply: Option<Reply>,
}

impl PendingElicitation {
    pub fn new(
        request_id: RawJsonRpcId,
        elicitation: Elicitation,
        reply: impl FnOnce(ElicitationAnswer) + Send + 'static,
    ) -> Self {
        Self::with_question(request_id, elicitation, Box::new(move |_, answer| reply(answer)))
    }

    pub(crate) fn for_acp(
        request_id: RawJsonRpcId,
        elicitation: Elicitation,
        reply: impl FnOnce(ElicitationAction) + Send + 'static,
    ) -> Self {
        Self::with_question(
            request_id,
            elicitation,
            Box::new(move |question, answer| reply(into_action(answer, question))),
        )
    }

    fn with_question(request_id: RawJsonRpcId, elicitation: Elicitation, reply: Reply) -> Self {
        Self { session: None, withdrawal: None, id: ElicitationId::next(), elicitation, request_id, reply: Some(reply) }
    }

    /// A remote question whose responder and RPC identity never leave the host.
    pub fn projected(id: ElicitationId, session: Option<String>, elicitation: Elicitation) -> Self {
        Self {
            id,
            session,
            elicitation,
            request_id: RawJsonRpcId::Str(id.0.to_string()),
            withdrawal: None,
            reply: None,
        }
    }

    pub(crate) fn for_view(&self) -> Self {
        Self {
            id: self.id,
            elicitation: self.elicitation.clone(),
            request_id: self.request_id.clone(),
            session: self.session.clone(),
            withdrawal: None,
            reply: None,
        }
    }

    pub fn answer(mut self, answer: ElicitationAnswer) {
        if let Some(reply) = self.reply.take() {
            reply(&self.elicitation, answer);
        }
    }
}

impl Drop for PendingElicitation {
    fn drop(&mut self) {
        if let Some(watch) = self.withdrawal.take() {
            watch.abort();
        }
        if let Some(reply) = self.reply.take() {
            reply(&self.elicitation, ElicitationAnswer::Cancel);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_fields_are_only_emitted_for_review_questions() {
        let question = Elicitation::ArtifactReview(ArtifactReviewElicitationMeta::new(None, "Plan", "Draft"));
        let submission = ArtifactReviewSubmission::Feedback { feedback: "one\ntwo\n".into() };
        let answer = ElicitationAnswer::Review(submission);
        let ElicitationAction::Accept(action) = into_action(answer, &question) else {
            panic!("expected review acceptance");
        };
        let content = action.content.expect("review fields");
        assert_eq!(content["decision"], "feedback".into());
        assert_eq!(content["feedback"], "one\ntwo\n".into());
        let form = ElicitationAnswer::Form(Vec::new());
        assert!(matches!(into_action(form, &question), ElicitationAction::Decline));
    }
}
