use crate::BlocksError;
use foxfire_blocks::{agent::Agent, workspace::Workspace};
use foxfire_runtime::{Block, BlockInfo, BlockKey, Client, Lifetime, Remote, RuntimeError, connect_websocket};
use std::time::Duration;
use tokio::time::{sleep, timeout};

/// Check existing runtime-owned instances through a non-resumable connection.
pub async fn validate(url: &str, require_agent: bool, deadline: Duration) -> Result<(), BlocksError> {
    timeout(deadline, async {
        let transport = loop {
            if let Ok(transport) = connect_websocket(url).await {
                break transport;
            }
            sleep(Duration::from_millis(200)).await;
        };
        let client = Remote::connect_once(transport)
            .await
            .map_err(|error| match error.runtime() {
                error @ RuntimeError::UnsupportedVersion { .. } => BlocksError::Runtime(error),
                _ => BlocksError::Handshake,
            })?
            .client();
        let blocks = client.list().await?;
        check::<Workspace>(&client, &blocks, "workspace").await?;
        if require_agent {
            check::<Agent>(&client, &blocks, "agent/default").await?;
        }
        Ok(())
    })
    .await
    .map_err(|_| BlocksError::Timeout)?
}

async fn check<T: Block>(client: &Client, blocks: &[BlockInfo], key: &'static str) -> Result<(), BlocksError> {
    let info = blocks
        .iter()
        .find(|info| info.lifetime == Lifetime::Runtime && info.key.as_ref().map(BlockKey::as_str) == Some(key))
        .ok_or(BlocksError::Missing(key))?;
    client.attach::<T>(info.id).await?.state().await?;
    Ok(())
}
