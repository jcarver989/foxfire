pub mod app;
pub mod cli;
pub mod command;
pub mod conversation;
pub mod error;
pub mod platform;
pub mod renderer;
pub mod runtime;
pub mod screens;
pub mod settings;
pub mod surfaces;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod theme;
pub mod view;

use agent_client_protocol::v2::schema::{AuthMethod, AuthMethodId, Implementation};
use agent_client_protocol::{AcpAgent, Client, ConnectTo};
use foxfire_artifacts::ArtifactHost;
use foxfire_artifacts::store::TmpDir;
use foxfire_blocks::session::BlockSession;
use foxfire_core::connection::{Connection, ConnectionError, Session, agent_sign_in_methods};
use foxfire_core::runtime::SessionDriver;
use foxfire_core::session_core::SessionCoreConfig;

use app::{App, AppConfig};
use error::AppError;
use renderer::Renderer;
use settings::UiSettings;
use std::env::current_dir;
use std::fs::create_dir_all;
use std::io::{BufRead, Write, stderr, stdin};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::EnvFilter;

pub const DEFAULT_LOG_DIR: &str = "/tmp/foxfire-logs";
const MAX_LOG_FILES: usize = 7;

/// Launch the Foxfire TUI with the given agent subprocess command.
pub async fn run_tui(agent_command: &str, settings: UiSettings, log_dir: Option<&str>) -> Result<(), AppError> {
    setup_logging(log_dir.map(Path::new));
    let agent = AcpAgent::from_str(agent_command).map_err(AppError::InvalidAgentCommand)?;
    let working_dir = current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let (app, runtime) = open_local_session(|| AcpAgent::new(agent.config().clone()), working_dir, settings).await?;
    Box::pin(runtime::run(app, Renderer::new(), runtime)).await
}

async fn open_local_session<T: ConnectTo<Client> + 'static>(
    start: impl Fn() -> T,
    working_dir: PathBuf,
    settings: UiSettings,
) -> Result<(App, BlockSession), AppError> {
    let session =
        open_with_launcher(|| Ok(ArtifactHost::new(start(), TmpDir::new()?)), working_dir, stdin().lock(), stderr())
            .await?;
    let (session, mut runtime) = BlockSession::embed(session).await?;
    Ok((attached_app(session, &mut runtime, settings), runtime))
}

fn attached_app(session: SessionCoreConfig, runtime: &mut impl SessionDriver, settings: UiSettings) -> App {
    let mut app = App::new(AppConfig { session, settings });
    while let Some(input) = runtime.try_next() {
        app.update_core(|core| core.on_input(input));
    }
    app
}

/// Opens a new session on an agent that `start` launches. When the agent needs its user to sign in first, asks on
/// `output` which of its methods to sign in with, then launches it again to sign in and open the session.
pub async fn open_session<T: ConnectTo<Client> + 'static>(
    start: impl Fn() -> T,
    working_dir: PathBuf,
    input: impl BufRead,
    output: impl Write,
) -> Result<Session, AppError> {
    open_with_launcher(|| Ok(start()), working_dir, input, output).await
}

async fn open_with_launcher<T: ConnectTo<Client> + 'static>(
    start: impl Fn() -> Result<T, AppError>,
    working_dir: PathBuf,
    input: impl BufRead,
    output: impl Write,
) -> Result<Session, AppError> {
    let refused = match Connection::connect_to(client_info(), start()?).await?.open(None, working_dir.clone()).await {
        Err(ConnectionError::SignInRequired(methods)) => methods,
        opened => return Ok(opened?),
    };
    let Some(method) = choose_sign_in(&refused, input, output)? else {
        return Err(ConnectionError::SignInRequired(refused).into());
    };
    let connection = Connection::connect_to(client_info(), start()?).await?.sign_in(method).await?;
    Ok(connection.open(None, working_dir).await?)
}

/// Run the TUI with a session already attached by the remote runtime client.
pub async fn run_remote_tui(
    session: SessionCoreConfig,
    mut runtime: BlockSession,
    settings: UiSettings,
    log_dir: Option<&Path>,
) -> Result<(), AppError> {
    setup_logging(log_dir);
    let app = attached_app(session, &mut runtime, settings);
    Box::pin(runtime::run(app, Renderer::new(), runtime)).await
}

pub fn client_info() -> Implementation {
    Implementation::new("foxfire", env!("CARGO_PKG_VERSION"))
}

/// Logs to `dir/<file_name>.<date>`, rotating daily and keeping the most recent week of files.
pub fn init_file_logging(dir: &Path, file_name: &str, default_filter: &str) {
    create_dir_all(dir).ok();
    let Ok(appender) = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix(file_name)
        .max_log_files(MAX_LOG_FILES)
        .build(dir)
    else {
        return;
    };
    let _ = tracing_subscriber::fmt()
        .with_writer(appender)
        .with_ansi(false)
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_filter)))
        .try_init();
}

fn setup_logging(log_dir: Option<&Path>) {
    init_file_logging(log_dir.unwrap_or(Path::new(DEFAULT_LOG_DIR)), "foxfire.log", "info");
}

/// Only methods the agent carries out itself are offered, since the others need a terminal of their own.
fn choose_sign_in(
    methods: &[AuthMethod],
    mut input: impl BufRead,
    mut output: impl Write,
) -> Result<Option<AuthMethodId>, std::io::Error> {
    let offered: Vec<_> = agent_sign_in_methods(methods).collect();
    if offered.is_empty() {
        return Ok(None);
    }
    writeln!(output, "The agent needs you to sign in before it starts a session.")?;
    for (number, method) in offered.iter().enumerate() {
        writeln!(output, "  {}. {}", number + 1, method.name)?;
    }
    write!(output, "Sign in with [1-{}], or press Enter to quit: ", offered.len())?;
    output.flush()?;
    let mut answer = String::new();
    input.read_line(&mut answer)?;
    let chosen = answer.trim().parse::<usize>().ok().and_then(|number| offered.get(number.checked_sub(1)?));
    Ok(chosen.map(|method| method.method_id.clone()))
}
