use foxfire_runtime::{BlockHandle, CallError, RuntimeError};
use thiserror::Error;

use super::{Anchor, Comment, Review, ReviewConfig, ReviewError, ReviewExt};
use crate::agent::{Agent, AgentError, AgentExt, Answer, ArtifactReviewSubmission};

#[derive(Debug, Error)]
pub enum DeliveryError {
    #[error(transparent)]
    Review(#[from] CallError<ReviewError>),
    #[error("review belongs to another agent")]
    WrongAgent,
    #[error(transparent)]
    Rejected(AgentError),
    #[error("delivery uncertain; reconcile before acknowledging or releasing: {source}")]
    Uncertain { receipt: String, source: RuntimeError },
    #[error("agent rejected the submission; retry only the release: {source}")]
    Release { receipt: String, source: CallError<ReviewError> },
    #[error("delivered; retry only the acknowledgement: {source}")]
    Acknowledge { receipt: String, source: CallError<ReviewError> },
}

/// Forward one observed submission. Never automatically replay an ambiguous write.
pub async fn deliver(review: &BlockHandle<Review>, id: u64, agent: &BlockHandle<Agent>) -> Result<(), DeliveryError> {
    forward(review, id, agent, None).await
}

pub(crate) async fn forward(
    review: &BlockHandle<Review>,
    id: u64,
    agent: &BlockHandle<Agent>,
    formatted: Option<String>,
) -> Result<(), DeliveryError> {
    let state = review.state().await.map_err(CallError::Runtime)?.state;
    let pending = state.pending.filter(|p| p.id == id).ok_or(CallError::Domain(ReviewError::Stale))?;
    if matches!(&pending.target, ReviewConfig::Request { source, .. } if source != agent.id()) {
        return Err(DeliveryError::WrongAgent);
    }
    let receipt = review.claim(id).await?;
    let feedback = pending.comments.iter().map(format_comment).collect::<Vec<_>>().join("\n\n");
    let result = match pending.target {
        ReviewConfig::Resource { name, revision } => {
            let body = if feedback.is_empty() { "Approved" } else { &feedback };
            agent.enqueue(formatted.unwrap_or_else(|| format!("Review of {name} at {revision}:\n{body}"))).await
        }
        ReviewConfig::Request { request_id, .. } => {
            let verdict = if feedback.is_empty() {
                ArtifactReviewSubmission::Approved
            } else {
                ArtifactReviewSubmission::Feedback { feedback }
            };
            agent.answer(request_id, Answer::Review(verdict)).await
        }
    };
    match result {
        Ok(()) => review.ack(receipt.clone()).await.map_err(|source| DeliveryError::Acknowledge { receipt, source }),
        Err(CallError::Domain(error)) => {
            review.release(receipt.clone()).await.map_err(|source| DeliveryError::Release { receipt, source })?;
            Err(DeliveryError::Rejected(error))
        }
        Err(CallError::Runtime(source)) => Err(DeliveryError::Uncertain { receipt, source }),
    }
}

fn format_comment(comment: &Comment) -> String {
    let anchor = match &comment.anchor {
        Anchor::Document => return comment.text.clone(),
        Anchor::Lines { first, last } => format!("Lines {first}–{last}"),
        Anchor::Diff(target) => format!("{}:{} ({:?})", target.path.as_str(), target.line, target.side),
        Anchor::Selector(selector) => selector.clone(),
        Anchor::Region { left, top, right, bottom } => format!("Region ({left},{top})–({right},{bottom})"),
    };
    format!("{anchor}: {}", comment.text)
}
