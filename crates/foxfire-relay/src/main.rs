use clap::Parser;
use foxfire_relay::{BlocksError, BlocksRelay, Cli, Command, EventOutput, Options, validate};
use std::env::current_dir;
use std::io::stderr;
use std::io::stdout;
use std::path::absolute;
use std::process::ExitCode;
use std::time::Duration;
use tokio::runtime::Runtime;
use tracing_subscriber::EnvFilter;

fn main() -> ExitCode {
    if let Some(code) = clankerdiff_lspd::run_if_requested() {
        return code;
    }
    let cli = Cli::parse();
    // WebSocket debug and trace logs can include complete frames and resume credentials.
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info"))
        .add_directive("tungstenite=off".parse().expect("static filter"));
    tracing_subscriber::fmt().with_env_filter(filter).with_writer(stderr).init();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(%error, "relay stopped");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<(), BlocksError> {
    let runtime = Runtime::new()?;
    let (options, agent) = match cli.command {
        Some(Command::Stdio { cwd }) => {
            let root = cwd.map_or_else(current_dir, absolute)?;
            return runtime.block_on(BlocksRelay::stdio(&root));
        }
        Some(Command::Validate { url, require_agent, timeout }) => {
            return runtime.block_on(validate(&url, require_agent, Duration::from_secs(timeout)));
        }
        Some(Command::Serve { options, agent, events, events_message_meta, transcripts }) => {
            (options, Some((agent, events, events_message_meta, transcripts)))
        }
        None => (cli.options, None),
    };
    let Options { listen, cwd, allow_origin } = options;
    let root = cwd.map_or_else(current_dir, absolute)?;
    let mut relay = BlocksRelay::new(allow_origin);
    if let Some((command, events, keys, transcripts)) = agent {
        relay = relay.with_agent(command).transcripts(transcripts.into());
        if let Some(EventOutput::Stdout) = events {
            relay = relay.events(stdout()).events_message_meta(keys);
        }
    }
    runtime.block_on(relay.run(listen, &root))
}
