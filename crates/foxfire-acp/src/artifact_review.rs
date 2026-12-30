use crate::meta::{from_meta, to_meta};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::fmt;
use std::iter;
use std::path::PathBuf;

pub const ARTIFACT_REVIEW_UI_KIND: &str = "artifactReview";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ArtifactReviewDecision {
    Approved,
    Feedback,
}

impl ArtifactReviewDecision {
    pub const ALL: [Self; 2] = [Self::Approved, Self::Feedback];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Approved => "approved",
            Self::Feedback => "feedback",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(tag = "decision", rename_all = "lowercase", try_from = "ReviewForm")]
pub enum ArtifactReviewSubmission {
    Approved,
    Feedback { feedback: String },
}

impl ArtifactReviewSubmission {
    pub fn fields(&self) -> impl Iterator<Item = (&'static str, &str)> {
        let (decision, feedback) = match self {
            Self::Approved => (ArtifactReviewDecision::Approved, None),
            Self::Feedback { feedback } => (ArtifactReviewDecision::Feedback, Some(feedback.as_str())),
        };
        iter::once(("decision", decision.as_str())).chain(feedback.map(|feedback| ("feedback", feedback)))
    }
}

impl fmt::Display for ArtifactReviewDecision {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactReviewElicitationMeta {
    pub ui: String,
    pub path: Option<PathBuf>,
    pub title: String,
    pub markdown: String,
}

impl ArtifactReviewElicitationMeta {
    pub fn new(path: Option<PathBuf>, title: impl Into<String>, markdown: impl Into<String>) -> Self {
        Self { ui: ARTIFACT_REVIEW_UI_KIND.to_string(), path, title: title.into(), markdown: markdown.into() }
    }

    pub fn to_meta(&self) -> Map<String, Value> {
        to_meta(self, None).unwrap_or_default()
    }

    pub fn from_meta(meta: Option<&Map<String, Value>>) -> Option<Self> {
        from_meta::<Option<Self>>(meta, None).filter(|parsed| parsed.ui == ARTIFACT_REVIEW_UI_KIND)
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ReviewForm {
    decision: ArtifactReviewDecision,
    #[serde(default)]
    feedback: String,
}

impl TryFrom<ReviewForm> for ArtifactReviewSubmission {
    type Error = &'static str;

    fn try_from(form: ReviewForm) -> Result<Self, Self::Error> {
        match form.decision {
            ArtifactReviewDecision::Approved if form.feedback.is_empty() => Ok(Self::Approved),
            ArtifactReviewDecision::Approved => Err("approval cannot contain feedback"),
            ArtifactReviewDecision::Feedback => Ok(Self::Feedback { feedback: form.feedback }),
        }
    }
}
