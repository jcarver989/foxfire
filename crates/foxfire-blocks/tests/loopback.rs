#![cfg(all(feature = "host", not(target_arch = "wasm32")))]

#[path = "blocks/suite.rs"]
mod suite;

use foxfire_blocks::workspace;
use foxfire_core::testing::TestWorkspace;
use foxfire_runtime::{Block, Catalog, Client, FrameTransport, Grants, Remote, RpcServer, Runtime};
use serde_json::json;
use std::time::Duration;
use suite::TestResult;
use tokio::sync::watch;

#[tokio::test]
async fn authorized_catalog_matches_local_catalog() -> TestResult {
    let repo = TestWorkspace::new();
    let host = workspace::builder(repo.root()).await?.build()?;
    let value = remote(&host).await?.request("runtime.describe", json!({})).await?;
    assert_eq!(serde_json::from_value::<Catalog>(value)?, host.client().describe().await?);
    Ok(host.shutdown().await?)
}

#[tokio::test]
async fn empty_object_config_ensures_the_same_workspace_as_rust() -> TestResult {
    let repo = TestWorkspace::new();
    let host = workspace::builder(repo.root()).await?.build()?;
    let params =
        json!({"key":"workspace","type":"foxfire.workspace","version":workspace::Workspace::VERSION,"config":{}});
    let info = remote(&host).await?.request("block.ensure", params).await?;
    assert_eq!(info["id"], json!(workspace::ensure(&host.client()).await?.id()));
    Ok(host.shutdown().await?)
}

async fn client(host: &Runtime) -> TestResult<Client> {
    Ok(remote(host).await?.client())
}

async fn remote(host: &Runtime) -> TestResult<Remote> {
    let server = RpcServer::new(host, Duration::ZERO);
    let (client, transport) = FrameTransport::pair();
    let (policy, grants) = watch::channel(Grants::all());
    tokio::spawn(async move {
        server.serve(transport, "workspace-test".into(), grants).await;
        drop(policy);
    });
    Ok(Remote::connect_once(client).await?)
}
