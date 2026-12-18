use clap::{Parser, Subcommand, ValueEnum};
use std::net::SocketAddr;
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(
    name = "foxfire-relay",
    version,
    args_conflicts_with_subcommands = true,
    subcommand_negates_reqs = true,
    about = "Serves a stdio ACP agent, and review of the workspace it works in, to Foxfire clients over WebSocket"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,

    #[arg(
        long,
        env = "FOXFIRE_RELAY_LISTEN",
        default_value = "127.0.0.1:7777",
        help = "The address to accept clients on"
    )]
    pub listen: SocketAddr,

    #[arg(
        long,
        env = "FOXFIRE_RELAY_CWD",
        help = "The workspace the agent works in. Defaults to the current directory"
    )]
    pub cwd: Option<PathBuf>,

    #[arg(
        long,
        env = "FOXFIRE_RELAY_DATA",
        help = "The directory to keep chat in, outside the workspace. Defaults to `relay` in the Foxfire home directory"
    )]
    pub data_dir: Option<PathBuf>,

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

    #[arg(required = true, last = true, help = "The agent's command line, after `--`")]
    pub agent: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum EventOutput {
    #[value(name = "-")]
    Stdout,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Connect to a running relay and open a session without sending a prompt
    Validate {
        #[arg(default_value = "ws://127.0.0.1:7777/")]
        url: String,
        /// Maximum seconds to wait for the relay and the session
        #[arg(long, default_value_t = 30)]
        timeout: u64,
    },
}
