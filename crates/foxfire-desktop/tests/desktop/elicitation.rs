use crate::harness::DesktopHarness;
use crate::support::{asked, asking_name, name_question, texts};
use agent_client_protocol::v2::schema::{
    BooleanPropertySchema, ElicitationSchema, EnumOption, PermissionOption, PermissionOptionKind, StringPropertySchema,
};
use foxfire_acp::artifact_review::ArtifactReviewElicitationMeta;
use foxfire_acp::testing::{FakeAgent, Question};
use foxfire_desktop::threads::{Thread, ThreadStatus};
use rouge::core::testing::TestError;
use std::path::PathBuf;

#[test]
fn a_typed_answer_reaches_the_agent_once_every_required_field_is_filled() -> Result<(), TestError> {
    let (mut harness, thread) = asked(asking_name());
    assert!(harness.bounds("elicitation").is_some(), "the question shows as a card");

    harness.click("elicitation-submit")?;
    assert!(harness.bounds("elicitation-name-note").is_some(), "an empty required field is flagged");
    assert_eq!(thread.status(), ThreadStatus::NeedsInput);

    harness.click("elicitation-field-name")?;
    harness.type_text("Ada");
    harness.click("elicitation-submit")?;
    let answer = turn_end(&mut harness, thread);

    assert!(answer.contains(r#""name":"Ada""#), "{answer}");
    assert!(harness.bounds("elicitation").is_none(), "an answered question leaves");
    Ok(())
}

#[test]
fn a_question_that_replaces_another_starts_with_a_fresh_answer() -> Result<(), TestError> {
    let (mut harness, thread, turns, _) = DesktopHarness::running("go");
    let _first = turns.ask(name_question());
    harness.run_until(|_| thread.status() == ThreadStatus::NeedsInput);
    let first = thread.elicitation().map(|(id, _)| id);
    harness.click("elicitation-field-name")?;
    harness.type_text("Ada");

    let _second = turns.ask(name_question());
    harness.run_until(|_| thread.elicitation().map(|(id, _)| id) != first);
    harness.click("elicitation-submit")?;

    assert!(harness.bounds("elicitation-name-note").is_some(), "the new question's field starts empty");
    assert_eq!(thread.status(), ThreadStatus::NeedsInput);
    Ok(())
}

#[test]
fn chosen_options_reach_the_agent() -> Result<(), TestError> {
    let sizes = StringPropertySchema::new().one_of(vec![EnumOption::new("s", "Small"), EnumOption::new("l", "Large")]);
    let schema =
        ElicitationSchema::new().property("size", sizes, true).property("agree", BooleanPropertySchema::new(), true);
    let (mut harness, thread) = asked(FakeAgent::new("alpha-session").prompt_asks("Pick", Question::Form(schema)));

    harness.click("elicitation-option-size-1")?;
    harness.click("elicitation-field-agree")?;
    harness.click("elicitation-submit")?;
    let answer = turn_end(&mut harness, thread);

    assert!(answer.contains(r#""size":"l""#), "{answer}");
    assert!(answer.contains(r#""agree":true"#), "{answer}");
    Ok(())
}

#[test]
fn declining_tells_the_agent_no() -> Result<(), TestError> {
    let (mut harness, thread) =
        asked(FakeAgent::new("alpha-session").prompt_asks("Proceed?", Question::Form(ElicitationSchema::new())));

    harness.click("elicitation-decline")?;
    let answer = turn_end(&mut harness, thread);

    assert!(answer.contains("decline"), "{answer}");
    Ok(())
}

#[test]
fn a_link_question_opens_its_link_and_accepts() -> Result<(), TestError> {
    let url = Question::Url("https://example.com/login".into());
    let (mut harness, thread) = asked(FakeAgent::new("alpha-session").prompt_asks("Sign in", url));

    assert!(harness.bounds("elicitation-warning-0").is_none(), "an ordinary link raises no doubts");

    harness.click("elicitation-open-url")?;
    let answer = turn_end(&mut harness, thread);

    assert_eq!(harness.platform().opened(), ["https://example.com/login"]);
    assert!(answer.contains("accept"), "{answer}");
    Ok(())
}

#[test]
fn a_suspicious_link_says_what_is_wrong_with_it() {
    let url = Question::Url("http://user:pass@xn--e1afmkfd.xn--p1ai/".into());
    let (mut harness, _) = asked(FakeAgent::new("alpha-session").prompt_asks("Sign in", url));

    for (index, doubt) in ["embedded credentials", "punycode", "does not use HTTPS"].into_iter().enumerate() {
        let warning = harness.text(&format!("elicitation-warning-{index}"));
        assert!(warning.as_ref().is_some_and(|warning| warning.contains(doubt)), "{warning:?}");
    }
}

#[test]
fn an_artifact_review_opens_in_place_of_the_chat_and_approving_it_tells_the_agent() -> Result<(), TestError> {
    let (mut harness, thread) = asked(reviewing_plan());
    assert!(harness.bounds("elicitation").is_some(), "the review is announced as a card");
    harness.click("elicitation-open-review")?;
    assert!(harness.bounds("artifact-review").is_some(), "the artifact is shown for review");
    assert!(harness.bounds("transcript").is_none(), "the chat is hidden");

    harness.press("a");
    let answer = turn_end(&mut harness, thread);

    assert!(answer.contains(r#""decision":"approved""#), "{answer}");
    assert!(harness.bounds("transcript").is_some(), "the chat is back");
    assert!(harness.bounds("tab-review").is_none(), "an answered review leaves");
    Ok(())
}

#[test]
fn comments_on_an_artifact_reach_the_agent_as_feedback() -> Result<(), TestError> {
    let (mut harness, thread) = asked(reviewing_plan());
    harness.click("elicitation-open-review")?;

    harness.press("c");
    harness.type_text("Too vague");
    harness.press("enter");
    harness.press("r");
    let answer = turn_end(&mut harness, thread);

    assert!(answer.contains(r#""decision":"feedback""#), "{answer}");
    assert!(answer.contains("Too vague"), "{answer}");
    Ok(())
}

#[test]
fn cancelling_an_artifact_review_tells_the_agent_and_returns_to_the_chat() -> Result<(), TestError> {
    let (mut harness, thread) = asked(reviewing_plan());
    harness.click("elicitation-open-review")?;

    harness.press("escape");
    let answer = turn_end(&mut harness, thread);

    assert!(answer.contains("cancel"), "{answer}");
    assert!(harness.bounds("transcript").is_some(), "the chat is back");
    Ok(())
}

#[test]
fn a_permission_request_offers_the_agents_choices_and_sends_the_one_picked() -> Result<(), TestError> {
    let (mut harness, thread) = asked(asking_permission());
    assert!(harness.shows("elicitation-title", "Run rm -rf build?"));
    assert!(harness.shows("permission-option-0", "Allow once"));

    harness.click("permission-option-1")?;
    let answer = turn_end(&mut harness, thread);

    assert!(answer.contains(r#""optionId":"reject""#), "{answer}");
    assert!(harness.bounds("elicitation").is_none(), "an answered request leaves");
    Ok(())
}

#[test]
fn dismissing_a_permission_request_cancels_it() -> Result<(), TestError> {
    let (mut harness, thread) = asked(asking_permission());

    harness.click("elicitation-decline")?;
    let answer = turn_end(&mut harness, thread);

    assert!(answer.contains("cancelled"), "{answer}");
    Ok(())
}

fn asking_permission() -> FakeAgent {
    let options = vec![
        PermissionOption::new("allow", "Allow once", PermissionOptionKind::AllowOnce),
        PermissionOption::new("reject", "Reject", PermissionOptionKind::RejectOnce),
    ];
    FakeAgent::new("alpha-session").prompt_asks("Run rm -rf build?", Question::Permission(options))
}

fn reviewing_plan() -> FakeAgent {
    let plan = ArtifactReviewElicitationMeta::new(
        Some(PathBuf::from("/alpha/plan.md")),
        "Review plan.md",
        "# Plan\n\nShip it.\n",
    );
    FakeAgent::new("alpha-session").prompt_asks("Review plan.md", Question::ArtifactReview(plan))
}

fn turn_end(harness: &mut DesktopHarness, thread: Thread) -> String {
    harness.run_until(|_| texts(thread).len() == 2 && thread.status() == ThreadStatus::Idle);
    texts(thread).pop().unwrap_or_default()
}
