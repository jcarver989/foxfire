use clap::Parser;
use foxfire_desktop::cli::Cli;
#[cfg(target_os = "macos")]
use foxfire_desktop::platform::{in_app_bundle, login_shell_path};
#[cfg(target_os = "macos")]
use std::env;
#[cfg(target_os = "macos")]
use std::os::unix::process::CommandExt;
#[cfg(target_os = "macos")]
use std::path::PathBuf;
#[cfg(target_os = "macos")]
use std::process::Command;
use std::process::ExitCode;
#[cfg(target_os = "macos")]
use std::time::Duration;
use tracing_subscriber::EnvFilter;

const DEFAULT_LOG_FILTER: &str = "warn";
const ROUGE_PROFILE: &str = "ROUGE_PROFILE";
#[cfg(target_os = "macos")]
const ADOPTED_LOGIN_PATH: &str = "FOXFIRE_ADOPTED_LOGIN_PATH";
#[cfg(target_os = "macos")]
const DEFAULT_SHELL: &str = "/bin/zsh";
#[cfg(target_os = "macos")]
const LOGIN_SHELL_PATIENCE: Duration = Duration::from_secs(5);

fn main() -> ExitCode {
    if let Some(code) = clankerdiff_lspd::run_if_requested() {
        return code;
    }
    if std::env::var_os(ROUGE_PROFILE).is_none() {
        tracing_subscriber::fmt()
            .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| DEFAULT_LOG_FILTER.into()))
            .with_writer(std::io::stderr)
            .init();
    }
    #[cfg(target_os = "macos")]
    adopt_login_shell_path();
    foxfire_desktop::run(Cli::parse());
    ExitCode::SUCCESS
}

// Finder and the Dock start the app with launchd's minimal `PATH`, so agents, `git` and language servers installed
// by Homebrew, Cargo and the like wouldn't be found. Relaunching is how the new `PATH` reaches every child process
// without mutating the environment of a running process.
#[cfg(target_os = "macos")]
fn adopt_login_shell_path() {
    if env::var_os(ADOPTED_LOGIN_PATH).is_some() {
        return;
    }
    let Ok(exe) = env::current_exe() else {
        return;
    };
    if !in_app_bundle(&exe) {
        return;
    }
    let shell = env::var_os("SHELL").map_or_else(|| PathBuf::from(DEFAULT_SHELL), PathBuf::from);
    let Some(path) = login_shell_path(&shell, LOGIN_SHELL_PATIENCE) else {
        tracing::warn!(shell = %shell.display(), "could not read PATH from the login shell");
        return;
    };
    let error = Command::new(exe).args(env::args_os().skip(1)).env("PATH", path).env(ADOPTED_LOGIN_PATH, "1").exec();
    tracing::warn!(%error, "could not relaunch with the login shell's PATH");
}
