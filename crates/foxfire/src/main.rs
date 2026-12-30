mod commands;

use clap::Parser;
use commands::Command;
use foxfire_blocks::session::BlockSession;
use foxfire_tui::cli::Cli;
use foxfire_tui::settings::load_or_create_settings;
use foxfire_tui::{run_remote_tui, run_tui};
use std::path::Path;
use std::process::ExitCode;
use tokio::runtime::Runtime;

#[derive(Parser)]
#[command(about = "Launch the Foxfire TUI or interact with a running block runtime")]
struct App {
    #[command(flatten)]
    tui: Cli,
    #[arg(long, global = true, env = "FOXFIRE_RUNTIME", value_name = "URL")]
    runtime: Option<String>,
    /// Print compact JSON instead of indented JSON.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

async fn attach(url: Option<&str>, log_dir: Option<&str>) -> Result<(), String> {
    let remote = commands::connect(url).await.map_err(|e| e.to_string())?;
    let (session, runtime) = BlockSession::open(remote.client(), None).await.map_err(|e| e.to_string())?;
    run_remote_tui(session, runtime, load_or_create_settings(), log_dir.map(Path::new)).await.map_err(|e| e.to_string())
}

fn main() -> ExitCode {
    if let Some(code) = clankerdiff_lspd::run_if_requested() {
        return code;
    }
    let app = App::parse();
    let result = Runtime::new().map_err(|e| e.to_string()).and_then(|runtime| match app.command {
        Some(Command::Attach) => runtime.block_on(attach(app.runtime.as_deref(), app.tui.log_dir.as_deref())),
        Some(command) => runtime.block_on(command.run(app.runtime.as_deref(), app.json)).map_err(|e| e.to_string()),
        None => runtime
            .block_on(run_tui(&app.tui.agent, load_or_create_settings(), app.tui.log_dir.as_deref()))
            .map_err(|e| e.to_string()),
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Fatal error: {e}");
            ExitCode::FAILURE
        }
    }
}
