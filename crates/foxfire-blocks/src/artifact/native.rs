use super::{Artifact, ArtifactConfig, ArtifactError, ArtifactPage, ArtifactState};
use crate::agent::{MessageContent, TranscriptChange, TranscriptDelta, TranscriptId};
use agent_client_protocol::v2::schema::SessionId;
use foxfire_acp::artifact::{ArtifactContent, ArtifactId};
use foxfire_acp::client::AcpClientHandle;
use foxfire_artifacts::client::fetch;
use foxfire_core::connection::Session;
use foxfire_core::session_core::SessionCore;
use foxfire_runtime::{Completion, Factory, Instance, RuntimeBuilder, RuntimeError, block_impl};
use std::collections::{HashMap, HashSet};
use tokio::sync::watch;

#[derive(Clone, Default)]
pub(crate) struct Sources(watch::Sender<HashMap<TranscriptId, Source>>);

struct Source {
    handle: AcpClientHandle,
    session: SessionId,
    ids: HashSet<ArtifactId>,
    lifetime: watch::Sender<()>,
}

impl Sources {
    pub(crate) fn register(&self, builder: RuntimeBuilder) -> RuntimeBuilder {
        let sources = self.clone();
        builder.register(Artifact::bind(Factory::new(move |config| sources.clone().open(config))))
    }

    pub(crate) fn publish(self, transcript: TranscriptId, session: &Session) -> Publication {
        Publication { sources: self, transcript, handle: session.client().handle.clone() }
    }

    async fn open(self, config: ArtifactConfig) -> Result<Resource, RuntimeError> {
        let id = ArtifactId::try_from(config.id.clone()).map_err(|_| RuntimeError::NotFound)?;
        let (handle, session, mut lifetime) = {
            let sources = self.0.borrow();
            let source =
                sources.get(&config.transcript).filter(|s| s.ids.contains(&id)).ok_or(RuntimeError::NotFound)?;
            (source.handle.clone(), source.session.clone(), source.lifetime.subscribe())
        };
        tokio::select! {
            _ = lifetime.changed() => Err(RuntimeError::NotFound),
            result = fetch(&handle, session, id) => Ok(Resource {
                version: config, content: result.map_err(|_| RuntimeError::Factory("artifact unavailable".into()))?, lifetime,
            }),
        }
    }
}

pub(crate) struct Publication {
    sources: Sources,
    transcript: TranscriptId,
    handle: AcpClientHandle,
}

impl Publication {
    pub(crate) fn update(&mut self, delta: &TranscriptDelta, core: &SessionCore) {
        if self.transcript != delta.transcript {
            self.revoke();
            self.transcript = delta.transcript.clone();
        } else if !delta.changes.iter().any(|change| {
            matches!(change, TranscriptChange::Set { message, .. } if matches!(message.content, MessageContent::Artifacts { .. }))
        }) {
            return;
        }
        let ids = core.conversation().artifacts().flat_map(|a| a.versions.iter().copied().chain([a.id])).collect();
        self.sources.0.send_modify(|sources| {
            sources
                .entry(self.transcript.clone())
                .or_insert_with(|| Source {
                    handle: self.handle.clone(),
                    session: core.session_id().clone(),
                    lifetime: watch::channel(()).0,
                    ids: HashSet::new(),
                })
                .ids = ids;
        });
    }

    fn revoke(&self) {
        self.sources.0.send_modify(|sources| {
            sources.remove(&self.transcript);
        });
    }
}

impl Drop for Publication {
    fn drop(&mut self) {
        self.revoke();
    }
}

struct Resource {
    version: ArtifactConfig,
    content: ArtifactContent,
    lifetime: watch::Receiver<()>,
}

impl Instance for Resource {
    type Contract = Artifact;
    fn initial_state(&self) -> ArtifactState {
        ArtifactState {
            version: self.version.clone(),
            media_type: self.content.kind().media_type().into(),
            length: self.content.bytes().len() as u64,
        }
    }

    async fn next_turn(&mut self) -> Option<Completion<Self>> {
        let _ = self.lifetime.changed().await;
        None
    }
}

#[block_impl(super::Artifact)]
impl Resource {
    fn read(&self, offset: u64) -> Result<ArtifactPage, ArtifactError> {
        if self.lifetime.has_changed().is_err() {
            return Err(ArtifactError::Unavailable);
        }
        let bytes = self.content.bytes();
        let start = usize::try_from(offset).map_err(|_| ArtifactError::InvalidOffset)?;
        if start > bytes.len() {
            return Err(ArtifactError::InvalidOffset);
        }
        let end = bytes.len().min(start.saturating_add(65536));
        Ok(ArtifactPage { bytes: bytes[start..end].to_vec(), next: (end < bytes.len()).then_some(end as u64) })
    }
}
