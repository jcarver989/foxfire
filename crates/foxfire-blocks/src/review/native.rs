use foxfire_runtime::{Context, Definition, Factory, Instance, block_impl};
use uuid::Uuid;

use super::{Anchor, Comment, Review, ReviewConfig, ReviewError, ReviewState, ReviewSubmitted};

/// Create independent review outboxes without Git or agent resources.
pub fn definition() -> Definition<ReviewActor> {
    Review::bind(Factory::new(|target| async move { Ok(ReviewActor { target, next: 1, receipt: None }) }))
}

/// Receipts must never appear in a shared snapshot.
pub struct ReviewActor {
    target: ReviewConfig,
    next: u64,
    receipt: Option<String>,
}

impl Instance for ReviewActor {
    type Contract = Review;
    fn initial_state(&self) -> ReviewState {
        ReviewState { target: self.target.clone(), draft: Vec::new(), pending: None, claimed: false }
    }
}

#[block_impl(super::Review)]
impl ReviewActor {
    fn edit(&mut self, comments: Vec<Comment>, cx: &mut Context<Self>) -> Result<(), ReviewError> {
        if self.receipt.is_some() || cx.state().pending.is_some() {
            return Err(ReviewError::Busy);
        }
        if comments.iter().any(|c| {
            c.text.trim().is_empty()
                || match &c.anchor {
                    Anchor::Lines { first, last } => first > last,
                    Anchor::Region { left, top, right, bottom } => left >= right || top >= bottom,
                    Anchor::Selector(selector) => selector.trim().is_empty(),
                    _ => false,
                }
        }) || comments.iter().map(|c| c.text.len()).sum::<usize>() > 65536
        {
            return Err(ReviewError::InvalidComment);
        }
        cx.state_mut().draft = comments;
        Ok(())
    }

    fn submit(&mut self, cx: &mut Context<Self>) -> Result<u64, ReviewError> {
        if cx.state().pending.is_some() {
            return Err(ReviewError::Busy);
        }
        let id = self.next;
        self.next += 1;
        let event =
            ReviewSubmitted { id, target: self.target.clone(), comments: std::mem::take(&mut cx.state_mut().draft) };
        cx.state_mut().pending = Some(event.clone());
        cx.emit(event);
        Ok(id)
    }

    fn claim(&mut self, id: u64, cx: &mut Context<Self>) -> Result<String, ReviewError> {
        if cx.state().pending.as_ref().is_none_or(|p| p.id != id) {
            return Err(ReviewError::Stale);
        }
        if self.receipt.is_some() {
            return Err(ReviewError::Busy);
        }
        let receipt = Uuid::new_v4().to_string();
        self.receipt = Some(receipt.clone());
        cx.state_mut().claimed = true;
        Ok(receipt)
    }

    fn ack(&mut self, receipt: String, cx: &mut Context<Self>) -> Result<(), ReviewError> {
        self.release(receipt, cx)?;
        cx.state_mut().pending = None;
        Ok(())
    }

    fn release(&mut self, receipt: String, cx: &mut Context<Self>) -> Result<(), ReviewError> {
        if self.receipt != Some(receipt) {
            return Err(ReviewError::Stale);
        }
        self.receipt = None;
        cx.state_mut().claimed = false;
        Ok(())
    }
}
