use clap::{Args, Subcommand};
use foxfire_runtime::{
    BlockId, BlockKey, Catalog, Lifetime, Remote, RpcError, RpcRequest, TransportError, WebSocketError,
    connect_websocket,
};
use serde_json::Value;
use std::io::{self, Write};
use thiserror::Error;
use tokio::signal::ctrl_c;

#[derive(Subcommand)]
pub(super) enum Command {
    /// Open the TUI on an existing runtime without launching a local agent.
    Attach,
    /// Discover the runtime's authorized block contracts.
    #[command(subcommand)]
    Api(Api),
    /// Manage and interact with running block instances.
    #[command(subcommand)]
    Block(Block),
}

#[derive(Subcommand)]
pub(super) enum Api {
    /// Print the complete catalog.
    List,
    /// Describe a block, fully qualified method, or event.
    Describe { name: String },
}

#[derive(Subcommand)]
pub(super) enum Block {
    /// List accessible instances, including their keys.
    List,
    /// Create a runtime-owned instance.
    Create(Creation),
    /// Get or create a runtime-owned instance by key.
    Ensure {
        key: BlockKey,
        #[command(flatten)]
        creation: Creation,
    },
    /// Call a short method name on an instance.
    Call {
        id: BlockId,
        method: String,
        /// JSON arguments, or - to read stdin.
        #[arg(value_parser = parse_json)]
        args: Value,
    },
    /// Print the current state snapshot.
    State { id: BlockId },
    /// Stream snapshots or events as JSON Lines until interrupted.
    Watch {
        id: BlockId,
        /// Fully qualified event name. Omit to watch state.
        #[arg(long)]
        event: Option<String>,
    },
    /// Close an instance.
    Close { id: BlockId },
}

#[derive(Args)]
pub(super) struct Creation {
    #[arg(value_name = "TYPE")]
    kind: String,
    /// JSON configuration, or - to read stdin.
    #[arg(value_parser = parse_json)]
    config: Value,
}

#[derive(Debug, Error)]
pub(super) enum Error {
    #[error("set --runtime URL or FOXFIRE_RUNTIME")]
    MissingRuntime,
    #[error("unknown or unauthorized API name: {0}")]
    UnknownName(String),
    #[error("request interrupted")]
    Interrupted,
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Transport(#[from] TransportError),
    #[error(transparent)]
    Connect(#[from] WebSocketError),
    #[error("{0}: {data}", data = .0.data)]
    Rpc(#[from] RpcError),
}

fn parse_json(input: &str) -> Result<Value, Error> {
    if input == "-" { Ok(serde_json::from_reader(io::stdin().lock())?) } else { Ok(serde_json::from_str(input)?) }
}

pub(super) async fn connect(url: Option<&str>) -> Result<Remote, Error> {
    let url = url.filter(|url| !url.is_empty()).ok_or(Error::MissingRuntime)?;
    let transport = connect_websocket(url).await?;
    Ok(Remote::connect_once(transport).await?)
}

impl Command {
    pub(super) async fn run(self, url: Option<&str>, compact: bool) -> Result<(), Error> {
        let remote = connect(url).await?;
        if let Self::Block(Block::Watch { id, event }) = self {
            return watch(&remote, id, event.as_deref()).await;
        }
        let result = tokio::select! {
            result = self.request(&remote) => result,
            signal = ctrl_c() => {
                signal?;
                Err(Error::Interrupted)
            }
        };
        if matches!(result, Err(Error::Interrupted)) {
            remote.flush().await?;
        }
        print_json(&result?, compact)
    }

    async fn request(self, remote: &Remote) -> Result<Value, Error> {
        let request = match self {
            Self::Attach => unreachable!("attach runs the TUI rather than a JSON command"),
            Self::Api(Api::List) => RpcRequest::Describe { kind: None },
            Self::Api(Api::Describe { name }) => {
                return catalog(remote, None).await?.lookup(&name).ok_or(Error::UnknownName(name));
            }
            Self::Block(Block::List) => RpcRequest::List {},
            Self::Block(Block::Create(creation)) => creation.request(remote, None).await?,
            Self::Block(Block::Ensure { key, creation }) => creation.request(remote, Some(key)).await?,
            Self::Block(Block::Call { id, method, args }) => RpcRequest::Call { block_id: id, method, args },
            Self::Block(Block::State { id }) => RpcRequest::State { block_id: id },
            Self::Block(Block::Close { id }) => RpcRequest::Close { block_id: id },
            Self::Block(Block::Watch { .. }) => unreachable!("watches stream rather than return a single result"),
        };
        Ok(remote.execute(request).await?)
    }
}

async fn catalog(remote: &Remote, kind: Option<String>) -> Result<Catalog, Error> {
    Ok(serde_json::from_value(remote.execute(RpcRequest::Describe { kind }).await?)?)
}

impl Creation {
    async fn request(self, remote: &Remote, key: Option<BlockKey>) -> Result<RpcRequest, Error> {
        let catalog = catalog(remote, Some(self.kind.clone())).await?;
        let Some(block) = catalog.block(&self.kind) else { return Err(Error::UnknownName(self.kind)) };
        Ok(RpcRequest::create(self.kind, block.version, self.config, key, Lifetime::Runtime))
    }
}

async fn watch(remote: &Remote, id: BlockId, event: Option<&str>) -> Result<(), Error> {
    let interrupt = ctrl_c();
    tokio::pin!(interrupt);
    let mut subscription = tokio::select! {
        result = remote.subscribe(id, event) => result?,
        signal = &mut interrupt => {
            signal?;
            remote.flush().await?;
            return Ok(());
        }
    };
    let result: Result<(), Error> = async {
        if event.is_none() {
            print_json(&subscription.initial, true)?;
        }
        loop {
            tokio::select! {
                signal = &mut interrupt => return signal.map_err(Error::from),
                item = subscription.next() => match item? {
                    Some(value) => print_json(&value, true)?,
                    None => return Ok(()),
                }
            }
        }
    }
    .await;
    let unsubscribed = subscription.unsubscribe().await;
    result?;
    Ok(unsubscribed?)
}

fn print_json(value: &Value, compact: bool) -> Result<(), Error> {
    let mut out = io::stdout().lock();
    if compact {
        serde_json::to_writer(&mut out, value)?;
    } else {
        serde_json::to_writer_pretty(&mut out, value)?;
    }
    writeln!(out)?;
    out.flush()?;
    Ok(())
}
