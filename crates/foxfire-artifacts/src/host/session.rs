use super::error::ArtifactError;
use super::file::{ArtifactFile, Snapshot};
use super::mcp::Reply;
use agent_client_protocol::v2::schema::ContentBlock;
use foxfire_acp::artifact::comment::Threads;
use foxfire_acp::artifact::{Artifact, ArtifactId, ArtifactSet, ArtifactSlot};
use uuid::Uuid;

#[derive(Default)]
pub(crate) struct SessionArtifacts {
    pub(crate) sets: Vec<Set>,
    pub(crate) threads: Threads,
}

#[derive(Default)]
pub(crate) struct Set(Vec<Shown>);

pub(crate) struct Shown {
    file: ArtifactFile,
    slot: ArtifactSlot,
    title: String,
    versions: Vec<ArtifactId>,
}

impl Set {
    fn snapshot(&self) -> ArtifactSet {
        ArtifactSet { first: self.0[0].artifact(), related: self.0[1..].iter().map(Shown::artifact).collect() }
    }

    fn record(&mut self, Snapshot { file, title, content }: Snapshot<ArtifactId>) -> (u32, bool) {
        let Some(shown) = self.0.iter_mut().find(|shown| shown.file == file) else {
            let slot = ArtifactSlot::new(Uuid::new_v4().to_string());
            let title = title.unwrap_or_else(|| file.name());
            self.0.push(Shown { file, slot, title, versions: vec![content] });
            return (1, true);
        };
        let renamed = title.is_some_and(|t| {
            t != shown.title && {
                shown.title = t;
                true
            }
        });
        if shown.content() == content {
            return (shown.version(), renamed);
        }
        shown.versions.push(content);
        (shown.version(), true)
    }
}

impl SessionArtifacts {
    pub(crate) fn destination(&self, snapshots: &[Snapshot]) -> Result<usize, ArtifactError> {
        if snapshots.is_empty() {
            return Err(ArtifactError::Empty);
        }
        let mut destination = None;
        for (i, snapshot) in snapshots.iter().enumerate() {
            if snapshots[..i].iter().any(|other| other.file == snapshot.file) {
                return Err(ArtifactError::Duplicate(snapshot.file.name()));
            }
            if let Some(index) = self.sets.iter().position(|set| set.0.iter().any(|s| s.file == snapshot.file))
                && destination.replace(index).is_some_and(|previous| previous != index)
            {
                return Err(ArtifactError::DifferentSets);
            }
        }
        Ok(destination.unwrap_or(self.sets.len()))
    }

    pub(crate) fn apply(
        &mut self,
        destination: usize,
        staged: Vec<Snapshot<ArtifactId>>,
        replies: Vec<Reply>,
    ) -> (Vec<u32>, Vec<usize>, Vec<u32>) {
        if destination == self.sets.len() {
            self.sets.push(Set::default());
        }
        let (mut versions, mut changed) = (Vec::with_capacity(staged.len()), false);
        for snapshot in staged {
            let (version, updated) = self.sets[destination].record(snapshot);
            changed |= updated;
            versions.push(version);
        }
        let Self { sets, threads } = self;
        let replies = replies.into_iter().map(|r| (r.comment, r.status.into(), r.note.unwrap_or_default()));
        let touched = threads
            .answer(replies, |slot| sets.iter().flat_map(|s| &s.0).find(|s| s.slot == *slot).map_or(0, Shown::version));
        let mut announce = self.holding(&touched);
        if changed && !announce.contains(&destination) {
            announce.insert(0, destination);
        }
        (versions, announce, self.threads.unanswered())
    }

    /// Whether any version of any of the session's artifacts has this content.
    pub(crate) fn shows(&self, content: &ArtifactId) -> bool {
        self.sets.iter().flat_map(|s| &s.0).any(|shown| shown.versions.contains(content))
    }

    pub(crate) fn record_comments(&mut self, prompt: &mut [ContentBlock]) -> Vec<usize> {
        let Self { sets, threads } = self;
        let touched = threads.record(prompt, |slot| sets.iter().flat_map(|s| &s.0).any(|s| s.slot == *slot));
        self.holding(&touched)
    }

    /// The sets holding any of these slots, in order.
    pub(crate) fn holding(&self, slots: &[ArtifactSlot]) -> Vec<usize> {
        (0..self.sets.len()).filter(|&i| self.sets[i].0.iter().any(|s| slots.contains(&s.slot))).collect()
    }

    /// What clients are told of a set: its artifacts, with their threads.
    pub(crate) fn announced(&self, index: usize) -> ArtifactSet {
        let mut set = self.sets[index].snapshot();
        self.threads.attach(&mut set);
        set
    }
}

impl Shown {
    fn version(&self) -> u32 {
        u32::try_from(self.versions.len()).unwrap_or(u32::MAX)
    }

    fn content(&self) -> ArtifactId {
        self.versions[self.versions.len() - 1]
    }

    fn artifact(&self) -> Artifact {
        Artifact {
            slot: self.slot.clone(),
            version: self.version(),
            title: self.title.clone(),
            name: self.file.name(),
            kind: self.file.kind(),
            id: self.content(),
            versions: self.versions.clone(),
            comments: Vec::new(),
        }
    }
}
