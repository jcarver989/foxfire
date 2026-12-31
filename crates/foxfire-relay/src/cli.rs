use clap::{Args, Parser, Subcommand, ValueEnum};
use foxfire_blocks::agent::TranscriptDetail;
use std::net::SocketAddr;
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(
    name = "foxfire-relay",
    version,
    args_conflicts_with_subcommands = true,
    subcommand_negates_reqs = true,
    about = "Host a Foxfire runtime at /blocks/v1. Restrict network access externally."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
    /// Serve workspace blocks without an agent.
    #[arg(long, required = true)]
    pub blocks_only: bool,
    #[command(flatten)]
    pub options: Options,
}

#[derive(Debug, Args)]
pub struct Options {
    /// The address to accept clients on.
    #[arg(long, env = "FOXFIRE_RELAY_LISTEN", default_value = "127.0.0.1:7777")]
    pub listen: SocketAddr,
    /// Workspace directory. Defaults to the current directory.
    #[arg(long, env = "FOXFIRE_RELAY_CWD")]
    pub cwd: Option<PathBuf>,
    /// Exact browser origin allowed for connections. Repeat to allow several. Defaults to denying browsers.
    #[arg(long, value_name = "ORIGIN")]
    pub allow_origin: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum EventOutput {
    #[value(name = "-")]
    Stdout,
}

/// What clients see of the conversation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum)]
pub enum Transcripts {
    /// Omit tool inputs and outputs, embedded files and private metadata.
    #[default]
    Redacted,
    /// Include everything the agent sent.
    Full,
}

impl From<Transcripts> for TranscriptDetail {
    fn from(transcripts: Transcripts) -> Self {
        match transcripts {
            Transcripts::Redacted => Self::Redacted,
            Transcripts::Full => Self::Full,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum Command {
    #[command(about = "Serve one workspace runtime on stdin and stdout without starting a listener or agent")]
    Stdio {
        #[arg(long, env = "FOXFIRE_RELAY_CWD", help = "Workspace directory. Defaults to the current directory")]
        cwd: Option<PathBuf>,
    },
    /// Serve workspace blocks and the shared agent/default.
    Serve {
        #[command(flatten)]
        options: Options,
        /// Report agent activity as JSON Lines on stdout (-).
        #[arg(long, env = "FOXFIRE_RELAY_EVENTS", value_name = "OUTPUT")]
        events: Option<EventOutput>,
        /// Include this exact top-level prompt metadata key in activity events only. Repeat for multiple keys.
        #[arg(long, requires = "events", value_name = "KEY", value_parser = clap::builder::NonEmptyStringValueParser::new())]
        events_message_meta: Vec<String>,
        /// How much of the conversation to show clients. Use `full` only if all of them may see everything.
        #[arg(long, env = "FOXFIRE_RELAY_TRANSCRIPTS", value_enum, default_value_t)]
        transcripts: Transcripts,
        /// The agent's command line, after `--`.
        #[arg(last = true, required = true)]
        agent: Vec<String>,
    },
    /// Check the runtime and read the shared workspace without creating blocks.
    Validate {
        #[arg(default_value = "ws://127.0.0.1:7777/blocks/v1")]
        url: String,
        /// Also require a live agent/default.
        #[arg(long)]
        require_agent: bool,
        /// Maximum seconds for connection and readiness checks.
        #[arg(long, default_value_t = 30)]
        timeout: u64,
    },
}
