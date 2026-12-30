use crate::agent::Agent;
use crate::artifact::{Artifact, ArtifactConfig, ArtifactExt};
use crate::diff::{DiffTarget, Side};
use crate::files::RepoPath;
use crate::review::{self, Anchor, Comment, DeliveryError, Review, ReviewConfig, ReviewExt};
use clankerdiff_core::{DiffSide, ReviewComment, ReviewSubmission};
use foxfire_acp::artifact::{ArtifactContent, ArtifactId, ArtifactKind};
use foxfire_artifacts::client::LoadError;
use foxfire_runtime::{BlockHandle, CallError, Client, Lifetime};
use std::num::NonZeroU32;

fn anchored(comment: ReviewComment) -> Comment {
    let context = comment.context;
    let path = RepoPath::parse(context.path.as_str());
    let line = context.line_number.and_then(|n| u32::try_from(n).ok()).and_then(NonZeroU32::new);
    let anchor = if let (Ok(path), Some(line)) = (path, line) {
        let side = match context.side {
            DiffSide::Old => Side::Old,
            DiffSide::New => Side::New,
        };
        Anchor::Diff(DiffTarget { path, line, side })
    } else {
        Anchor::Document
    };
    Comment { anchor, text: comment.body }
}

pub(crate) async fn submit_review(
    client: &Client,
    agent: &BlockHandle<Agent>,
    submission: ReviewSubmission,
) -> Result<(), DeliveryError> {
    let revision =
        submission.comments.first().map_or_else(|| "workspace".to_owned(), |c| c.target.label(None).heading());
    let target = ReviewConfig::Resource { name: "Git diff".into(), revision };
    let review = client.create::<Review>(target).lifetime(Lifetime::Session).await.map_err(CallError::Runtime)?;
    let result = async {
        review.edit(submission.comments.into_iter().map(anchored).collect()).await?;
        let id = review.submit().await?;
        review::forward(&review, id, agent, Some(submission.formatted)).await
    }
    .await;
    let _ = review.close().await;
    result
}

pub(crate) async fn read(
    client: &Client,
    agent: &BlockHandle<Agent>,
    id: ArtifactId,
) -> Result<ArtifactContent, LoadError> {
    let transcript = agent.state().await.map_err(|e| LoadError::Unavailable(e.to_string()))?.state.transcript;
    let resource = client
        .create::<Artifact>(ArtifactConfig { transcript, id: id.to_string() })
        .lifetime(Lifetime::Session)
        .await
        .map_err(|e| LoadError::Unavailable(e.to_string()))?;
    let result = async {
        let state = resource.state().await.map_err(|e| LoadError::Unavailable(e.to_string()))?.state;
        let kind =
            ArtifactKind::from_media_type(&state.media_type).map_err(|e| LoadError::Unavailable(e.to_string()))?;
        let mut offset = Some(0);
        let mut bytes = Vec::new();
        while let Some(start) = offset {
            let page = resource.read(start).await.map_err(|e| LoadError::Unavailable(e.to_string()))?;
            bytes.extend(page.bytes);
            offset = page.next;
        }
        let content = ArtifactContent::decode(kind, bytes.into()).map_err(|e| LoadError::Unavailable(e.to_string()))?;
        if content.id() != id {
            return Err(LoadError::Mismatch(id));
        }
        Ok(content)
    }
    .await;
    let _ = resource.close().await;
    result
}
