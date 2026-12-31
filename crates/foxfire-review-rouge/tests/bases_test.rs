mod common;

use clankerdiff_core::{BaseSelection, DiffReviewEvent, testing::DocumentBuilder};
use common::ReviewHarness;
use foxfire_review_rouge::ReviewOutput;
use rouge_core::testing::TestError;

#[test]
fn choosing_a_base_shows_progress_without_moving_anything() -> Result<(), TestError> {
    let mut review = ReviewHarness::new(DocumentBuilder::stale_review().build());
    let layout = |review: &mut ReviewHarness| -> Result<_, TestError> {
        Ok((review.ui.rect_of("diff-toolbar")?, review.ui.rect_of("commit-stepper")?))
    };
    let before = layout(&mut review)?;
    review.click("choose-base")?;
    review.ui.type_text("v1.2");
    review.ui.advance(0.0);
    review.press("enter");
    let typed = DiffReviewEvent::SetBase(BaseSelection::Ref("v1.2".into()));
    assert!(review.outputs().contains(&ReviewOutput::Event(typed)));
    review.ui.advance(0.0);
    review.assert_visible("repository-pending");
    assert_eq!(layout(&mut review)?, before);
    review.handle.command_finished(Ok(()));
    review.ui.advance(0.0);
    review.assert_hidden("repository-pending");
    assert_eq!(layout(&mut review)?, before);
    Ok(())
}

#[test]
fn a_new_stack_closes_the_picker_and_escape_dismisses_it() -> Result<(), TestError> {
    let mut review = ReviewHarness::new(DocumentBuilder::stale_review().build());
    review.press("shift-B");
    review.assert_visible("base-picker");
    review.press("escape");
    review.assert_hidden("base-picker");

    review.click("choose-base")?;
    review.handle.set_document(DocumentBuilder::stale_review().pinned_to("origin/main").build());
    review.assert_hidden("base-picker");
    review.assert_hidden("base-flag");
    assert!(review.outputs().is_empty());
    Ok(())
}
