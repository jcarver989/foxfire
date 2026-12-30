use foxfire_acp::artifact_review::{ArtifactReviewElicitationMeta, ArtifactReviewSubmission};
use serde_json::{Error, Map, Value, json};

#[test]
fn submission_fields_match_the_serialized_contract() -> Result<(), Error> {
    for submission in [
        ArtifactReviewSubmission::Approved,
        ArtifactReviewSubmission::Feedback { feedback: "line one\nline two\n".into() },
    ] {
        let fields: Map<_, _> = submission.fields().map(|(name, value)| (name.to_owned(), value.into())).collect();
        let wire = Value::Object(fields);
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
