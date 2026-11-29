use super::error::ArtifactError;
use super::file::Snapshot;
use super::mcp::{Reply, Submitted};
use super::session::SessionArtifacts;
use crate::store::ArtifactStore;
use agent_client_protocol::v2::ConnectionTo;
use agent_client_protocol::v2::schema::{ContentBlock, SessionId};
use agent_client_protocol::{Client, Conductor, Error};
use foxfire_acp::artifact::{ArtifactContent, ArtifactId, ArtifactPayload};
use std::collections::HashMap;
use tokio::sync::{mpsc, oneshot};

pub(crate) struct Artifacts<T> {
    sessions: HashMap<SessionId, SessionArtifacts>,
    store: T,
    clients: ConnectionTo<Conductor>,
}

#[derive(Clone)]
pub(crate) struct ArtifactsHandle(mpsc::UnboundedSender<Operation>);

pub(crate) struct ArtifactsInbox(mpsc::UnboundedReceiver<Operation>);

enum Operation {
    Submit(SessionId, Vec<Snapshot>, Vec<Reply>, oneshot::Sender<Result<Submitted, Error>>),
    Fetch(SessionId, ArtifactId, oneshot::Sender<Result<ArtifactContent, Error>>),
    Replay(SessionId),
    Comment(SessionId, Vec<ContentBlock>, oneshot::Sender<Result<Vec<ContentBlock>, Error>>),
    Resolve(SessionId, u32, bool, oneshot::Sender<Result<(), Error>>),
}

impl<T: ArtifactStore> Artifacts<T> {
    pub(crate) fn new(cx: ConnectionTo<Conductor>, store: T) -> Self {
        Self { sessions: HashMap::new(), store, clients: cx }
    }

    pub(crate) async fn run(mut self, ArtifactsInbox(mut inbox): ArtifactsInbox) -> Result<(), Error> {
        while let Some(op) = inbox.recv().await {
            match op {
                Operation::Submit(session, snapshots, replies, reply) => {
                    let _ = reply.send(self.submit(&session, snapshots, replies).await);
                }
                Operation::Fetch(session, id, reply) => {
                    let _ = reply.send(self.fetch(&session, &id).await.map_err(Error::from));
                }
                Operation::Replay(session) => self.replay(&session)?,
                Operation::Comment(session, comments, reply) => {
                    let _ = reply.send(self.comment(&session, comments));
                }
                Operation::Resolve(session, number, resolved, reply) => {
                    let _ = reply.send(self.resolve(&session, number, resolved));
                }
            }
        }
        Ok(())
    }

    async fn submit(
        &mut self,
        session: &SessionId,
        snapshots: Vec<Snapshot>,
        replies: Vec<Reply>,
    ) -> Result<Submitted, Error> {
        let (destination, unknown, unanswered) = {
            let shown = self.sessions.entry(session.clone()).or_default();
            let unknown = shown.threads.unknown(replies.iter().map(|r| r.comment));
            (shown.destination(&snapshots)?, unknown, shown.threads.unanswered())
        };
        if !unknown.is_empty() {
            return Err(ArtifactError::UnknownComments { unknown, unanswered }.into());
        }
        let staged = self.stage(snapshots).await?;
        let (versions, sets, unanswered) =
            self.sessions.entry(session.clone()).or_default().apply(destination, staged, replies);
        self.announce(session, sets)?;
        Ok(Submitted { versions, unanswered })
    }

    async fn stage(&mut self, snapshots: Vec<Snapshot>) -> Result<Vec<Snapshot<ArtifactId>>, ArtifactError> {
        let (mut staged, mut added) = (Vec::with_capacity(snapshots.len()), Vec::new());
        for Snapshot { file, title, content } in snapshots {
            match self.store.put(content).await {
                Ok(id) => {
                    if !self.sessions.values().any(|s| s.shows(&id)) && !added.contains(&id) {
                        added.push(id);
                    }
                    staged.push(Snapshot { file, title, content: id });
                }
                Err(error) => {
                    for id in added {
                        self.store.remove(&id).await?;
                    }
                    return Err(error.into());
                }
            }
        }
        Ok(staged)
    }

    async fn fetch(&self, session: &SessionId, id: &ArtifactId) -> Result<ArtifactContent, ArtifactError> {
        if !self.sessions.get(session).is_some_and(|shown| shown.shows(id)) {
            return Err(ArtifactError::NotShown);
        }
        Ok(self.store.get(id).await?)
    }

    fn replay(&self, session: &SessionId) -> Result<(), Error> {
        let sets = self.sessions.get(session).map_or(0, |shown| shown.sets.len());
        self.announce(session, 0..sets)
    }

    fn comment(&mut self, session: &SessionId, mut prompt: Vec<ContentBlock>) -> Result<Vec<ContentBlock>, Error> {
        let sets = self.sessions.entry(session.clone()).or_default().record_comments(&mut prompt);
        self.announce(session, sets)?;
        Ok(prompt)
    }

    fn resolve(&mut self, session: &SessionId, number: u32, resolved: bool) -> Result<(), Error> {
        let shown = self.sessions.get_mut(session).ok_or(ArtifactError::NoComment(number))?;
        let slot = shown.threads.resolve(number, resolved).ok_or(ArtifactError::NoComment(number))?;
        let sets = shown.holding(&[slot]);
        self.announce(session, sets)
    }

    fn announce(&self, session: &SessionId, sets: impl IntoIterator<Item = usize>) -> Result<(), Error> {
        let Some(shown) = self.sessions.get(session) else { return Ok(()) };
        for index in sets {
            let payload = ArtifactPayload { session_id: session.clone(), set: shown.announced(index) };
            self.clients.send_notification_to(Client, payload)?;
        }
        Ok(())
    }
}

impl ArtifactsHandle {
    pub(crate) fn new() -> (Self, ArtifactsInbox) {
        let (ops, inbox) = mpsc::unbounded_channel();
        (Self(ops), ArtifactsInbox(inbox))
    }

    pub(crate) async fn submit(
        &self,
        session: SessionId,
        snapshots: Vec<Snapshot>,
        replies: Vec<Reply>,
    ) -> Result<Submitted, Error> {
        self.call(|tx| Operation::Submit(session, snapshots, replies, tx)).await
    }

    pub(crate) async fn fetch(&self, session: SessionId, id: ArtifactId) -> Result<ArtifactContent, Error> {
        self.call(|tx| Operation::Fetch(session, id, tx)).await
    }

    pub(crate) fn replay(&self, session: SessionId) -> Result<(), Error> {
        self.0.send(Operation::Replay(session)).map_err(Error::into_internal_error)
    }

    /// Returns the prompt as numbered by the session.
    pub(crate) async fn comment(
        &self,
        session: SessionId,
        comments: Vec<ContentBlock>,
    ) -> Result<Vec<ContentBlock>, Error> {
        self.call(|tx| Operation::Comment(session, comments, tx)).await
    }

    pub(crate) async fn resolve(&self, session: SessionId, number: u32, resolved: bool) -> Result<(), Error> {
        self.call(|tx| Operation::Resolve(session, number, resolved, tx)).await
    }

    async fn call<T>(&self, op: impl FnOnce(oneshot::Sender<Result<T, Error>>) -> Operation) -> Result<T, Error> {
        let (tx, rx) = oneshot::channel();
        self.0.send(op(tx)).map_err(Error::into_internal_error)?;
        rx.await.map_err(Error::into_internal_error)?
    }
}
