use agent_client_protocol::v2::schema::ContentBlock;
use foxfire_acp::artifact::comment::{ArtifactComment, Author, CommentStatus, CommentThread, ThreadEntry};
use foxfire_acp::artifact::{ArtifactSet, ArtifactSlot};
use std::collections::{BTreeMap, BTreeSet};

/// A session's comment threads, numbered in the order they were sent.
#[derive(Default)]
pub(super) struct Threads {
    threads: BTreeMap<u32, (ArtifactSlot, CommentThread)>,
    last: u32,
}

impl Threads {
    /// Unknown thread numbers, deduplicated in numeric order.
    pub(super) fn unknown(&self, numbers: impl Iterator<Item = u32>) -> Vec<u32> {
        numbers.filter(|n| !self.threads.contains_key(n)).collect::<BTreeSet<_>>().into_iter().collect()
    }

    /// Applies agent replies in order, returning the slots whose threads changed.
    pub(super) fn answer(
        &mut self,
        replies: impl IntoIterator<Item = (u32, CommentStatus, String)>,
        version: impl Fn(&ArtifactSlot) -> u32,
    ) -> Vec<ArtifactSlot> {
        let mut touched = Vec::new();
        for (number, status, note) in replies {
            let Some((slot, thread)) = self.threads.get_mut(&number) else { continue };
            thread.status = status;
            thread.entries.push(ThreadEntry { author: Author::Agent, version: version(slot), note });
            if !touched.contains(slot) {
                touched.push(slot.clone());
            }
        }
        touched
    }

    /// Records prompt comments on known slots, renumbering blocks in place, and returns changed slots.
    pub(super) fn record(
        &mut self,
        prompt: &mut [ContentBlock],
        known: impl Fn(&ArtifactSlot) -> bool,
    ) -> Vec<ArtifactSlot> {
        let mut touched = Vec::new();
        for block in prompt {
            let Some(comment) = ArtifactComment::from_block(block).filter(|c| known(&c.slot)) else { continue };
            if !touched.contains(&comment.slot) {
                touched.push(comment.slot.clone());
            }
            let recorded = self.receive(comment.clone());
            if recorded != comment {
                *block = recorded.to_block();
            }
        }
        touched
    }

    /// Resolves or reopens the thread and returns its slot.
    pub(super) fn resolve(&mut self, number: u32, resolved: bool) -> Option<ArtifactSlot> {
        let (slot, thread) = self.threads.get_mut(&number)?;
        thread.status = if resolved { CommentStatus::Resolved } else { CommentStatus::Question };
        Some(slot.clone())
    }

    /// Thread numbers still waiting for the agent.
    pub(super) fn unanswered(&self) -> Vec<u32> {
        self.threads
            .values()
            .filter_map(|(_, thread)| (thread.status == CommentStatus::Sent).then_some(thread.number))
            .collect()
    }

    /// Gives each of the set's artifacts its threads.
    pub(super) fn attach(&self, set: &mut ArtifactSet) {
        for artifact in set.members_mut() {
            artifact.comments = self
                .threads
                .values()
                .filter(|(slot, _)| *slot == artifact.slot)
                .map(|(_, thread)| thread.clone())
                .collect();
        }
    }

    fn receive(&mut self, mut comment: ArtifactComment) -> ArtifactComment {
        let entry = ThreadEntry { author: Author::User, version: comment.version, note: comment.note.clone() };
        if comment.follow_up
            && let Some((slot, thread)) = self.threads.get_mut(&comment.number)
            && *slot == comment.slot
        {
            thread.status = CommentStatus::Sent;
            thread.entries.push(entry);
            return comment;
        }
        comment.follow_up = false;
        comment.number = comment.number.max(self.last + 1);
        self.last = comment.number;
        let thread = CommentThread {
            number: comment.number,
            version: comment.version,
            anchor: comment.anchor.clone(),
            status: CommentStatus::Sent,
            entries: vec![entry],
        };
        self.threads.insert(comment.number, (comment.slot.clone(), thread));
        comment
    }
}
