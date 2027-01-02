use clap::Parser;
use foxfire_relay::{BlocksError, Cli, stdio, validate};
use std::io::stderr;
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
    Runtime::new()?.block_on(async {
        match cli {
            Cli::Stdio { cwd } => stdio(cwd).await,
            Cli::Validate { url, require_agent, timeout } => {
                validate(&url, require_agent, Duration::from_secs(timeout)).await
            }
            Cli::Serve(config) => config.serve(None).await,
        }
    })
}
