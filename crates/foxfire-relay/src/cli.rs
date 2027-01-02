use clap::{Args, Parser, builder::NonEmptyStringValueParser};
use std::net::SocketAddr;
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(
    name = "foxfire-relay",
    version,
    about = "Host a Foxfire runtime at /blocks/v1. Restrict network access externally."
)]
pub enum Cli {
    #[command(about = "Serve one workspace runtime on stdin and stdout without starting a listener or agent")]
    Stdio {
        #[arg(long, help = "Workspace directory. Defaults to the current directory")]
        cwd: Option<PathBuf>,
    },
    /// Serve workspace blocks and optionally an agent. All clients see its full transcript.
    Serve(Serve),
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

/// WebSocket workspace configuration. Only admit clients trusted with the whole session.
#[derive(Debug, Args)]
pub struct Serve {
    /// The address to accept clients on.
    #[arg(long, default_value_t = Serve::default().listen)]
    pub listen: SocketAddr,
    /// Workspace directory. Defaults to the current directory.
    #[arg(long)]
    pub cwd: Option<PathBuf>,
    /// Exact browser origin allowed for connections. Repeat to allow several. Defaults to denying browsers.
    #[arg(long, value_name = "ORIGIN")]
    pub allow_origin: Vec<String>,
    /// Report agent activity as JSON Lines on stdout. Requires an agent.
    #[arg(long, requires = "agent")]
    pub events: bool,
    /// Include this exact top-level prompt metadata key in activity events only. Repeat for multiple keys.
    #[arg(long, requires = "events", value_name = "KEY", value_parser = NonEmptyStringValueParser::new())]
    pub events_message_meta: Vec<String>,
    /// The agent's command line, after `--`.
    #[arg(last = true)]
    pub agent: Vec<String>,
}

impl Default for Serve {
    fn default() -> Self {
        Self {
            listen: ([127, 0, 0, 1], 7777).into(),
            cwd: None,
            allow_origin: Vec::new(),
            events: false,
            events_message_meta: Vec::new(),
            agent: Vec::new(),
        }
    }
}
