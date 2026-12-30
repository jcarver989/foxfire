use clap::{ArgGroup, Args, Parser, Subcommand, ValueEnum};
use std::net::SocketAddr;
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(
    name = "foxfire-relay",
    version,
    args_conflicts_with_subcommands = true,
    subcommand_negates_reqs = true,
    group(ArgGroup::new("mode").args(["blocks_only", "agent"]).required(true)),
    about = "Serve workspace blocks or a stdio ACP agent over WebSocket"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,

    #[command(flatten)]
    pub options: Options,

    #[arg(
        long,
        env = "FOXFIRE_RELAY_EVENTS",
        value_name = "OUTPUT",
        help = "Where to report the live session's activity as JSON Lines. `-` is standard output"
    )]
    pub events: Option<EventOutput>,

    #[arg(
        long,
        env = "FOXFIRE_RELAY_EVENTS_MESSAGE_META",
        value_name = "KEY",
        value_delimiter = ',',
        requires = "events",
        help = "A `_meta` key of a user message's content to report in its events. Repeat it, or separate keys with commas, to report several"
    )]
    pub events_message_meta: Vec<String>,

    /// Serve only workspace blocks at /blocks/v1. Restrict network access externally.
    #[arg(long, conflicts_with = "events")]
    pub blocks_only: bool,

    /// Exact browser origin allowed for blocks connections. Defaults to denying browsers.
    #[arg(long, requires = "blocks_only", conflicts_with = "agent")]
    pub allow_origin: Option<String>,
}

#[derive(Debug, Args)]
pub struct Options {
    /// The address to accept clients on.
    #[arg(long, env = "FOXFIRE_RELAY_LISTEN", default_value = "127.0.0.1:7777")]
    pub listen: SocketAddr,
    /// Workspace directory. Defaults to the current directory.
    #[arg(long, env = "FOXFIRE_RELAY_CWD")]
    pub cwd: Option<PathBuf>,
    /// The agent's command line, after `--`.
    #[arg(last = true)]
    pub agent: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum EventOutput {
    #[value(name = "-")]
    Stdout,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Serve workspace blocks and agent/default at /blocks/v1. Restrict network access externally.
    #[command(group(ArgGroup::new("mode").arg("agent").required(true)))]
    Serve {
        #[command(flatten)]
        options: Options,
        /// Exact browser origin allowed for blocks connections. Defaults to denying browsers.
        #[arg(long)]
        allow_origin: Option<String>,
    },
    /// Connect to a running relay and open a session without sending a prompt
    Validate {
        #[arg(default_value = "ws://127.0.0.1:7777/")]
        url: String,
        /// Maximum seconds to wait for the relay and the session
        #[arg(long, default_value_t = 30)]
        timeout: u64,
    },
}
