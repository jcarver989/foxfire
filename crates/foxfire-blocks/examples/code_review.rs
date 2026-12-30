use std::env;
use std::io;
use std::path::PathBuf;

use foxfire_blocks::diff::DiffError;
use foxfire_blocks::file_tree::TreeError;
use foxfire_blocks::prelude::*;
use foxfire_blocks::workspace;
use foxfire_blocks::{CodeReview, wait_for_document};
use foxfire_runtime::{CallError, Client, RuntimeError};
use thiserror::Error;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), ReviewError> {
    let root = env::args_os().nth(1).map_or_else(|| PathBuf::from("."), PathBuf::from);
    let host = workspace::builder(&root).await?.build()?;
    let result = review(&host.client()).await;
    host.shutdown().await?;
    result
}

async fn review(client: &Client) -> Result<(), ReviewError> {
    let status = workspace::ensure(client).await?.state().await?.state;
    println!("{} ({})", status.display_dir, status.git_ref.as_deref().unwrap_or("no Git ref"));
    if !status.review_available {
        println!("Git review unavailable; file browsing is still available.");
        return Ok(());
    }
    let review = CodeReview::create(client).await?;
    let Some(path) = review.diff.changed_files(0, 1).await?.paths.into_iter().next() else {
        println!("Working tree clean.");
        return Ok(());
    };
    let mut watch = review.diff.watch().await?;
    review.tree.select(path.clone()).await?;
    let revision = wait_for_document(&mut watch, &path).await?;
    let mut offset = 0;
    loop {
        let page = review.diff.document(revision, offset, 65536).await?;
        print!("{}", page.text);
        let Some(next) = page.next else { break };
        offset = next;
    }
    review.close().await?;
    Ok(())
}

#[derive(Debug, Error)]
enum ReviewError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    #[error(transparent)]
    Tree(#[from] CallError<TreeError>),
    #[error(transparent)]
    Diff(#[from] CallError<DiffError>),
}
