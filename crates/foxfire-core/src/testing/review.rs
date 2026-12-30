use super::{FakeGit, FakeGitState};
use clankerdiff_client::protocol::client::ClientCommand;
use clankerdiff_client::protocol::server::{SentDocument, ServerEvent, ServerMessage};
use clankerdiff_client::protocol::shared::{Event, LIVE_PROTOCOL_VERSION};
use clankerdiff_client::{ClientError, ClientMessageTransport, RemoteError, RemoteErrorCode};
use clankerdiff_core::{DiffDocument, RepoPath, ReviewTarget};
use std::collections::VecDeque;
use std::future::ready;
use std::sync::Arc;
use tokio::sync::watch;

pub(super) struct ReviewTransport {
    changes: watch::Receiver<FakeGitState>,
    pending: VecDeque<ServerEvent>,
    git: FakeGit,
    session: Option<ServedSession>,
    sent: SentDocument,
}

struct ServedSession {
    target: ReviewTarget,
    published: DiffDocument,
    listed: Arc<[RepoPath]>,
    health: Option<RemoteError>,
}

impl ClientMessageTransport for ReviewTransport {
    fn send(&mut self, command: ClientCommand) -> impl Future<Output = Result<(), ClientError>> + Send {
        let events = self.on_command(command);
        self.pending.extend(events);
        ready(Ok(()))
    }

    async fn recv(&mut self) -> Result<ServerMessage, ClientError> {
        loop {
            if let Some(event) = self.pending.pop_front() {
                return Ok(self.sent.encode_event(event));
            }
            self.changes.changed().await.map_err(|_| ClientError::Disconnected)?;
            let events = self.poll();
            self.pending.extend(events);
        }
    }

    async fn close(&mut self) {}
}

impl ReviewTransport {
    pub(super) fn new(git: FakeGit) -> Self {
        Self { changes: git.subscribe(), pending: VecDeque::new(), git, session: None, sent: SentDocument::default() }
    }

    fn on_command(&mut self, command: ClientCommand) -> Vec<ServerEvent> {
        let Some(session) = self.session.as_mut() else {
            return self.initialize(command);
        };
        match command {
            ClientCommand::Initialize { .. } => {
                self.session = None;
                vec![Event::Error(protocol_error("repeated Hello"))]
            }
            ClientCommand::SetTarget(target) => match self.git.load_diff(&target) {
                Ok(document) => {
                    session.target = target;
                    session.published = document.clone();
                    session.health = None;
                    vec![Event::Document(Arc::new(document)), Event::RequestResult(Ok(()))]
                }
                Err(error) => vec![Event::RequestResult(Err(error))],
            },
            ClientCommand::SetBase(_) | ClientCommand::Refresh => {
                let result = self.git.load_diff(&session.target).map(drop);
                let mut events = self.poll();
                events.push(Event::RequestResult(result));
                events
            }
            ClientCommand::Apply(action) => match self.git.apply(action) {
                Ok(()) => {
                    let mut events = self.poll();
                    events.push(Event::RequestResult(Ok(())));
                    events
                }
                Err(error) => vec![Event::RequestResult(Err(error))],
            },
            ClientCommand::Submit(_) | ClientCommand::Cancel => vec![Event::RequestResult(Ok(()))],
            ClientCommand::Lookup { id, request } => vec![Event::Lookup { id, result: self.git.lookup(request) }],
        }
    }

    fn poll(&mut self) -> Vec<ServerEvent> {
        let Some(session) = self.session.as_mut() else {
            return Vec::new();
        };
        match self.git.load_diff(&session.target) {
            Ok(document) => {
                let mut events = Vec::new();
                if document != session.published {
                    session.published = document.clone();
                    events.push(Event::Document(Arc::new(document)));
                }
                let listed = self.git.worktree_files();
                if listed != session.listed {
                    session.listed = listed.clone();
                    events.push(Event::Files(listed));
                }
                if session.health.take().is_some() {
                    events.push(Event::Health { error: None });
                }
                events
            }
            Err(error) if session.health.as_ref() == Some(&error) => Vec::new(),
            Err(error) => {
                session.health = Some(error.clone());
                vec![Event::Health { error: Some(error) }]
            }
        }
    }

    fn initialize(&mut self, command: ClientCommand) -> Vec<ServerEvent> {
        let ClientCommand::Initialize { target, .. } = command else {
            return vec![Event::Error(protocol_error("expected Hello"))];
        };
        let initialize = Event::Initialize {
            protocol_version: LIVE_PROTOCOL_VERSION,
            repository_root: self.git.root().to_string_lossy().into_owned(),
        };
        match self.git.load_diff(&target) {
            Ok(document) => {
                let listed = self.git.worktree_files();
                self.session =
                    Some(ServedSession { target, published: document.clone(), listed: listed.clone(), health: None });
                vec![initialize, Event::Document(Arc::new(document)), Event::Files(listed)]
            }
            Err(error) => vec![initialize, Event::Error(error)],
        }
    }
}

fn protocol_error(message: &str) -> RemoteError {
    RemoteError::new(RemoteErrorCode::Protocol, message)
}
