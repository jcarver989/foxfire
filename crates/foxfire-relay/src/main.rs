use clap::Parser;
use foxfire_relay::{BlocksRelay, Cli, Command, EventOutput, Relay, RelayError};
use std::env::current_dir;
use std::io::stdout;
use std::path::absolute;
use std::process::ExitCode;
use std::time::Duration;
use tokio::process::Command as ProcessCommand;
use tokio::runtime::Runtime;
use tracing_subscriber::EnvFilter;

fn main() -> ExitCode {
    if let Some(code) = clankerdiff_lspd::run_if_requested() {
        return code;
    }
    let cli = Cli::parse();
    let mut filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    if cli.blocks_only {
        // WebSocket debug and trace logs can include complete frames and resume credentials.
        filter = filter.add_directive("tungstenite=off".parse().expect("static filter"));
    }
    tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).init();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(%error, "relay stopped");
            ExitCode::FAILURE
        }
    }
}

fn run(
    Cli { command, listen, cwd, events, events_message_meta, blocks_only, allow_origin, agent }: Cli,
) -> Result<(), RelayError> {
    let io = |context: &str| {
        let context = context.to_owned();
        move |source| RelayError::Io { context, source }
    };
    let runtime = Runtime::new().map_err(io("start the runtime"))?;
    if let Some(Command::Validate { url, timeout }) = command {
        return runtime.block_on(Relay::validate(url, Duration::from_secs(timeout)));
    }
    let cwd = cwd.map_or_else(current_dir, absolute).map_err(io("find the workspace"))?;
    if blocks_only {
        return Ok(runtime.block_on(BlocksRelay::new(allow_origin).run(listen, &cwd))?);
    }
    let (program, args) = agent.split_first().expect("clap requires the agent's command");
    let mut command = ProcessCommand::new(program);
    command.args(args);
    let mut relay = Relay::new(cwd);
    if let Some(EventOutput::Stdout) = events {
        relay = relay.events(stdout()).events_message_meta(events_message_meta);
    }
    runtime.block_on(relay.run(listen, command))
}
