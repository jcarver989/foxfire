#![cfg(all(feature = "host", not(target_arch = "wasm32")))]

#[path = "blocks/suite.rs"]
mod suite;

use foxfire_blocks::session::BlockSession;
use foxfire_blocks::workspace;
use foxfire_core::command::{GitReviewCommand, ReviewSource};
use foxfire_core::session_core::Intent;
use foxfire_core::testing::TestWorkspace;
use foxfire_runtime::testing::link;
use foxfire_runtime::{Block, Catalog, Client, Lifetime, Remote, RpcServer, Runtime};
use serde_json::json;
use std::time::Duration;
use suite::{TestError, TestResult};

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

#[tokio::test]
async fn reconnect_rebinds_private_review_across_distinct_transports() -> TestResult {
    let repo = TestWorkspace::new().git_init().file("file", "original\n");
    repo.commit("initial");
    // Exercise multi-page renderer reads on both initial attach and resume.
    repo.write("file", "changed 🦊\n".repeat(7000));
    let host = workspace::builder(repo.root()).await?.build()?;
    let server = RpcServer::new(&host, Duration::from_secs(60));
    let mut token = None;
    let mut lease = None;
    let mut original = Vec::new();
    for reconnect in [false, true] {
        let (client, task, _policy) = link(&server, "workspace-test");
        let remote = Remote::connect(client, token.take()).await?;
        token = Some(remote.info().resume_token.clone().ok_or(TestError::Ended)?);
        let (_, mut session) = BlockSession::open(remote.client(), lease.take()).await?;
        if !reconnect {
            session.dispatch(Intent::GitReview(GitReviewCommand::Open(ReviewSource::Unavailable("remote".into()))));
        }
        suite::wait_for_review(&mut session).await;
        let ids: Vec<_> = remote
            .client()
            .list()
            .await?
            .into_iter()
            .filter(|b| b.lifetime == Lifetime::Session)
            .map(|b| b.id)
            .collect();
        assert_eq!(ids.len(), 1);
        if reconnect {
            assert!(ids.iter().all(|id| original.contains(id)));
            session.shutdown().await;
        } else {
            original = ids;
            lease = Some(session.detach());
        }
        drop(remote);
        task.await.map_err(|_| TestError::Ended)?;
    }
    Ok(host.shutdown().await?)
}

async fn client(host: &Runtime) -> TestResult<Client> {
    Ok(remote(host).await?.client())
}

async fn remote(host: &Runtime) -> TestResult<Remote> {
    let (client, ..) = link(&RpcServer::new(host, Duration::ZERO), "workspace-test");
    Ok(Remote::connect_once(client).await?)
}
