use clap::Parser;
use foxfire_relay::{BlocksError, BlocksRelay, Cli, Command, EventOutput, Options, Transcripts, validate};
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
    let (Options { listen, cwd, allow_origin }, agent, events, transcripts) = match cli.command {
        Some(Command::Validate { url, require_agent, timeout }) => {
            return runtime.block_on(validate(&url, require_agent, Duration::from_secs(timeout)));
        }
        Some(Command::Serve { options, agent, events, transcripts }) => (options, Some(agent), events, transcripts),
        None => (cli.options, None, None, Transcripts::default()),
    };
    let root = cwd.map_or_else(current_dir, absolute)?;
    let mut relay = BlocksRelay::new(allow_origin).transcripts(transcripts.into());
    if let Some(command) = agent {
        relay = relay.with_agent(command);
    }
    if let Some(EventOutput::Stdout) = events {
        relay = relay.events(stdout());
    }
    runtime.block_on(relay.run(listen, &root))
}
