pub mod terminal;

use crossterm::execute;
use crossterm::style::Print;
use std::io::{self, Write};
use std::process::{Command, ExitStatus, Stdio};
use thiserror::Error;

/// Why the operating system could not open a URL or copy text.
#[derive(Debug, Error)]
pub enum PlatformError {
    #[error("Unsupported platform for {0}")]
    Unsupported(&'static str),
    #[error("No clipboard tool found (wl-copy, xclip, or xsel)")]
    NoClipboardTool,
    #[error("Failed to run '{command}': {source}")]
    Run { command: String, source: io::Error },
    #[error("'{command}' exited with status {status}")]
    Failed { command: String, status: ExitStatus },
}

pub(crate) fn ring_bell() -> io::Result<()> {
    execute!(io::stdout(), Print("\x07"))
}

#[cfg(target_os = "macos")]
pub(crate) fn open_url(url: &str) -> Result<(), PlatformError> {
    run("open", &[url])
}

#[cfg(target_os = "linux")]
pub(crate) fn open_url(url: &str) -> Result<(), PlatformError> {
    run("xdg-open", &[url])
}

#[cfg(target_os = "windows")]
pub(crate) fn open_url(url: &str) -> Result<(), PlatformError> {
    run("cmd", &["/C", "start", "", url])
}

// Every other platform falls back to the caller's copy-URL affordance.
#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
pub(crate) fn open_url(_url: &str) -> Result<(), PlatformError> {
    Err(PlatformError::Unsupported("opening URLs"))
}

#[cfg(target_os = "macos")]
pub(crate) fn write_clipboard(text: &str) -> Result<(), PlatformError> {
    pipe_to("pbcopy", &[], text)
}

#[cfg(target_os = "linux")]
pub(crate) fn write_clipboard(text: &str) -> Result<(), PlatformError> {
    pipe_to("wl-copy", &[], text)
        .or_else(|_| pipe_to("xclip", &["-selection", "clipboard"], text))
        .or_else(|_| pipe_to("xsel", &["--clipboard", "--input"], text))
        .map_err(|_| PlatformError::NoClipboardTool)
}

#[cfg(target_os = "windows")]
pub(crate) fn write_clipboard(text: &str) -> Result<(), PlatformError> {
    pipe_to("clip", &[], text)
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
pub(crate) fn write_clipboard(_text: &str) -> Result<(), PlatformError> {
    Err(PlatformError::Unsupported("copying text"))
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
fn run(command: &str, args: &[&str]) -> Result<(), PlatformError> {
    finish(command, Command::new(command).args(args).status())
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
fn pipe_to(command: &str, args: &[&str], text: &str) -> Result<(), PlatformError> {
    let pipe = || {
        let mut child = Command::new(command).args(args).stdin(Stdio::piped()).spawn()?;
        child.stdin.as_mut().ok_or(io::ErrorKind::BrokenPipe)?.write_all(text.as_bytes())?;
        child.wait()
    };
    finish(command, pipe())
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
fn finish(command: &str, exit: io::Result<ExitStatus>) -> Result<(), PlatformError> {
    match exit {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(PlatformError::Failed { command: command.to_string(), status }),
        Err(source) => Err(PlatformError::Run { command: command.to_string(), source }),
    }
}
