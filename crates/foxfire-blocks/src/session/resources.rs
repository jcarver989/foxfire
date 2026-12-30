use crate::artifact::{Artifact, ArtifactConfig, ArtifactExt};
use foxfire_acp::artifact::{ArtifactContent, ArtifactId, ArtifactKind};
use foxfire_acp::conversation::ConversationId;
use foxfire_artifacts::client::LoadError;
use foxfire_runtime::{Client, Lifetime};

pub(crate) async fn read(
    client: &Client,
    transcript: ConversationId,
    id: ArtifactId,
) -> Result<ArtifactContent, LoadError> {
    let resource = client
        .create::<Artifact>(ArtifactConfig { transcript, id: id.to_string() })
        .lifetime(Lifetime::Session)
        .await
        .map_err(|e| LoadError::Unavailable(e.to_string()))?;
    let result = async {
        let state = resource.state().await.map_err(|e| LoadError::Unavailable(e.to_string()))?.state;
        let kind =
            ArtifactKind::from_media_type(&state.media_type).map_err(|e| LoadError::Unavailable(e.to_string()))?;
        let mut offset = Some(0);
        let mut bytes = Vec::new();
        while let Some(start) = offset {
            let page = resource.read(start).await.map_err(|e| LoadError::Unavailable(e.to_string()))?;
            bytes.extend(page.bytes);
            offset = page.next;
        }
        let content = ArtifactContent::decode(kind, bytes.into()).map_err(|e| LoadError::Unavailable(e.to_string()))?;
        if content.id() != id {
            return Err(LoadError::Mismatch(id));
        }
        Ok(content)
    }
    .await;
    let _ = resource.close().await;
    result
}
