mod commands;

use clap::Parser;
use commands::Command;
use foxfire_blocks::session::BlockSession;
use foxfire_runtime::RuntimeError;
use foxfire_tui::cli::Cli;
use foxfire_tui::error::AppError;
use foxfire_tui::settings::load_or_create_settings;
use foxfire_tui::{run_remote_tui, run_tui};
use std::io;
use std::path::Path;
use std::process::ExitCode;
use thiserror::Error;
use tokio::runtime::Runtime;

#[derive(Parser)]
#[command(about = "Launch the Foxfire TUI or interact with a running block runtime")]
struct App {
    #[command(flatten)]
    tui: Cli,
    /// WebSocket endpoint required by attach, api and block.
    #[arg(long, global = true, value_name = "URL")]
    runtime: Option<String>,
    /// Print compact JSON instead of indented JSON.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Error)]
enum Error {
    #[error(transparent)]
    Start(#[from] io::Error),
    #[error(transparent)]
    Command(#[from] commands::Error),
    #[error(transparent)]
    Session(#[from] RuntimeError),
    #[error(transparent)]
    Tui(#[from] AppError),
}

fn run(app: App) -> Result<(), Error> {
    let (url, log_dir) = (app.runtime.as_deref(), app.tui.log_dir.as_deref());
    let runtime = Runtime::new()?;
    match app.command {
        Some(Command::Attach) => runtime.block_on(attach(url, log_dir))?,
        Some(command) => runtime.block_on(command.run(url, app.json))?,
        None => runtime.block_on(run_tui(&app.tui.agent, load_or_create_settings(), log_dir))?,
    }
    Ok(())
}

async fn attach(url: Option<&str>, log_dir: Option<&str>) -> Result<(), Error> {
    let remote = commands::connect(url).await?;
    let (session, runtime) = BlockSession::open(remote.client(), None).await?;
    Ok(run_remote_tui(session, runtime, load_or_create_settings(), log_dir.map(Path::new)).await?)
}

fn main() -> ExitCode {
    if let Some(code) = clankerdiff_lspd::run_if_requested() {
        return code;
    }
    match run(App::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Fatal error: {e}");
            ExitCode::FAILURE
        }
    }
}
