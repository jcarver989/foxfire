use crate::temp_dir::TempDir;
use rouge::platform::open_url;
#[cfg(not(target_os = "macos"))]
use rouge::reactive::spawn_tokio;
use std::env::{self, consts::EXE_SUFFIX};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::future::Future;
#[cfg(not(all(unix, not(target_os = "macos"))))]
use std::future::ready;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};
#[cfg(all(unix, not(target_os = "macos")))]
use tokio::sync::oneshot;

pub type PlatformFuture<T> = Pin<Box<dyn Future<Output = T>>>;

pub trait Platform: 'static {
    fn notify(&self, notification: Notification) -> PlatformFuture<bool>;

    fn pick_paths(&self, prompt: PathPrompt) -> PlatformFuture<Option<Vec<PathBuf>>>;

    fn open(&self, target: &str);

    /// Where `program` would be run from, looking through `PATH`.
    fn find_program(&self, program: &str) -> Option<PathBuf>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    pub tag: String,
    pub title: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathPrompt {
    pub title: String,
    pub directories: bool,
    pub multiple: bool,
}

pub struct SystemPlatform;

impl Platform for SystemPlatform {
    fn notify(&self, notification: Notification) -> PlatformFuture<bool> {
        system_notification(&notification)
    }

    fn pick_paths(&self, prompt: PathPrompt) -> PlatformFuture<Option<Vec<PathBuf>>> {
        Box::pin(pick_paths(prompt))
    }

    fn open(&self, target: &str) {
        if let Err(error) = open_url(target) {
            tracing::warn!(%error, target, "could not open");
        }
    }

    fn find_program(&self, program: &str) -> Option<PathBuf> {
        let file = format!("{program}{EXE_SUFFIX}");
        env::split_paths(&env::var_os("PATH")?).map(|dir| dir.join(&file)).find(|path| path.is_file())
    }
}

/// Whether `exe` is the main executable of a macOS app bundle. Finder and the Dock start bundles without the
/// environment the user's shell sets up.
pub fn in_app_bundle(exe: &Path) -> bool {
    let mut dirs = exe.ancestors().skip(1);
    match (dirs.next(), dirs.next(), dirs.next()) {
        (Some(executables), Some(contents), Some(bundle)) => {
            executables.file_name() == Some(OsStr::new("MacOS"))
                && contents.file_name() == Some(OsStr::new("Contents"))
                && bundle.extension() == Some(OsStr::new("app"))
        }
        _ => false,
    }
}

/// The `PATH` that `shell` sets up for a login, or `None` if the shell fails or is still running after `patience`.
/// Prefers an interactive login, which also reads files such as `.zshrc`, and falls back to a non-interactive one
/// for setups whose interactive startup replaces the shell.
pub fn login_shell_path(shell: &Path, patience: Duration) -> Option<OsString> {
    shell_path(shell, &["-i", "-l"], patience).or_else(|| shell_path(shell, &["-l"], patience))
}

fn shell_path(shell: &Path, flags: &[&str], patience: Duration) -> Option<OsString> {
    let dir = TempDir::new();
    fs::create_dir_all(dir.path()).ok()?;
    let file = dir.path().join("path");
    // The shell writes to a file rather than a pipe: a daemon started by its rc files can hold a pipe open forever.
    let mut child = Command::new(shell)
        .args(flags)
        .args(["-c", "printenv PATH > \"$FOXFIRE_LOGIN_PATH_FILE\""])
        .env("FOXFIRE_LOGIN_PATH_FILE", &file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + patience;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => thread::sleep(LOGIN_SHELL_POLL),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let path = fs::read_to_string(file).ok()?;
    let path = path.trim_end_matches('\n');
    (!path.is_empty()).then(|| path.into())
}

const LOGIN_SHELL_POLL: Duration = Duration::from_millis(10);

#[cfg(all(unix, not(target_os = "macos")))]
fn system_notification(notification: &Notification) -> PlatformFuture<bool> {
    let (clicked, response) = oneshot::channel();
    let mut built = notify_rust::Notification::new();
    built
        .appname(crate::branding::APP_NAME)
        .summary(&notification.title)
        .body(&notification.body)
        .action(DEFAULT_ACTION, DEFAULT_ACTION);
    let spawned =
        std::thread::Builder::new().name("system-notification".to_owned()).spawn(move || match built.show() {
            Ok(handle) => handle.wait_for_action(|action| {
                let _ = clicked.send(action == DEFAULT_ACTION);
            }),
            Err(error) => tracing::warn!(%error, "could not show a system notification"),
        });
    if let Err(error) = spawned {
        tracing::warn!(%error, "could not start the system notification thread");
    }
    Box::pin(async move { response.await.unwrap_or(false) })
}

#[cfg(target_os = "macos")]
fn system_notification(notification: &Notification) -> PlatformFuture<bool> {
    let (title, body) = (notification.title.clone(), notification.body.clone());
    // Delivery spins a run loop; on the UI thread that re-enters winit's event handler, which aborts the app.
    let spawned = std::thread::Builder::new().name("system-notification".to_owned()).spawn(move || {
        // An unbundled app has no identifier, and without one mac-notification-sys asks macOS to find an
        // application named "use_default", which shows a blocking "Where is use_default?" dialog. A bundled app
        // notifies under its own identifier.
        if !env::current_exe().is_ok_and(|exe| in_app_bundle(&exe)) {
            let _ = notify_rust::set_application(NOTIFYING_APP);
        }
        if let Err(error) = notify_rust::Notification::new().summary(&title).body(&body).show() {
            tracing::warn!(%error, "could not show a system notification");
        }
    });
    if let Err(error) = spawned {
        tracing::warn!(%error, "could not start the system notification thread");
    }
    Box::pin(ready(false))
}

#[cfg(target_os = "macos")]
const NOTIFYING_APP: &str = "com.apple.Finder";

#[cfg(not(unix))]
fn system_notification(_notification: &Notification) -> PlatformFuture<bool> {
    Box::pin(ready(false))
}

#[cfg(all(unix, not(target_os = "macos")))]
const DEFAULT_ACTION: &str = "default";

#[cfg(target_os = "macos")]
async fn pick_paths(prompt: PathPrompt) -> Option<Vec<PathBuf>> {
    choose(prompt).await
}

#[cfg(not(target_os = "macos"))]
async fn pick_paths(prompt: PathPrompt) -> Option<Vec<PathBuf>> {
    spawn_tokio(choose(prompt)).await.ok().flatten()
}

async fn choose(prompt: PathPrompt) -> Option<Vec<PathBuf>> {
    let dialog = rfd::AsyncFileDialog::new().set_title(prompt.title);
    let picked = match (prompt.directories, prompt.multiple) {
        (true, true) => dialog.pick_folders().await,
        (true, false) => dialog.pick_folder().await.map(|folder| vec![folder]),
        (false, true) => dialog.pick_files().await,
        (false, false) => dialog.pick_file().await.map(|file| vec![file]),
    }?;
    Some(picked.into_iter().map(|handle| handle.path().to_path_buf()).collect())
}
