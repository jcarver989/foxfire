use clap::Parser;
use foxfire_desktop::cli::Cli;
#[cfg(target_os = "macos")]
use foxfire_desktop::platform::{in_app_bundle, login_shell_environment};
#[cfg(target_os = "macos")]
use std::env;
use std::io::stderr;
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
const ADOPTED_LOGIN_ENVIRONMENT: &str = "FOXFIRE_ADOPTED_LOGIN_ENVIRONMENT";
#[cfg(target_os = "macos")]
const DEFAULT_SHELL: &str = "/bin/zsh";
#[cfg(target_os = "macos")]
const LOGIN_SHELL_PATIENCE: Duration = Duration::from_secs(5);

fn main() -> ExitCode {
    if let Some(code) = clankerdiff_lspd::run_if_requested() {
        return code;
    }
    if env::var_os(ROUGE_PROFILE).is_none() {
        tracing_subscriber::fmt()
            .with_env_filter(
                EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| DEFAULT_LOG_FILTER.into())
                    .add_directive("tungstenite=off".parse().expect("static filter")),
            )
            .with_writer(stderr)
            .init();
    }
    #[cfg(target_os = "macos")]
    adopt_login_shell_environment();
    foxfire_desktop::run(Cli::parse());
    ExitCode::SUCCESS
}

#[cfg(target_os = "macos")]
fn adopt_login_shell_environment() {
    if env::var_os(ADOPTED_LOGIN_ENVIRONMENT).is_some() {
        return;
    }
    let Ok(exe) = env::current_exe() else {
        return;
    };
    if !in_app_bundle(&exe) {
        return;
    }
    let shell = env::var_os("SHELL").map_or_else(|| PathBuf::from(DEFAULT_SHELL), PathBuf::from);
    let Some(environment) = login_shell_environment(&shell, LOGIN_SHELL_PATIENCE) else {
        tracing::warn!(shell = %shell.display(), "could not read the login shell environment");
        return;
    };
    let error = Command::new(exe)
        .args(env::args_os().skip(1))
        .envs(environment.into_iter().filter(|(name, _)| name == "PATH" || env::var_os(name).is_none()))
        .env(ADOPTED_LOGIN_ENVIRONMENT, "1")
        .exec();
    tracing::warn!(%error, "could not relaunch with the login shell environment");
}
