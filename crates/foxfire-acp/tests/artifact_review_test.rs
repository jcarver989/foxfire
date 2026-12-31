use foxfire_acp::artifact_review::{ArtifactReviewElicitationMeta, ArtifactReviewSubmission};
use serde_json::{Error, Value, json};

#[test]
fn a_submission_round_trips_through_its_form_fields() -> Result<(), Error> {
    let feedback = "line one\nline two\n";
    for (submission, wire) in [
        (ArtifactReviewSubmission::Approved, json!({ "decision": "approved" })),
        (
            ArtifactReviewSubmission::Feedback { feedback: feedback.into() },
            json!({ "decision": "feedback", "feedback": feedback }),
        ),
    ] {
        assert_eq!(serde_json::to_value(&submission)?, wire);
        assert_eq!(serde_json::from_value::<ArtifactReviewSubmission>(wire)?, submission);
    }
    Ok(())
}

#[test]
fn metadata_round_trips() {
    let review = ArtifactReviewElicitationMeta::new(Some("docs/question.md".into()), "Review", "# Question");
    let meta = review.to_meta();
    let wire =
        json!({ "ui": "artifactReview", "path": "docs/question.md", "title": "Review", "markdown": "# Question" });
    assert_eq!(Value::Object(meta.clone()), wire);
    assert_eq!(ArtifactReviewElicitationMeta::from_meta(Some(&meta)), Some(review));
}
