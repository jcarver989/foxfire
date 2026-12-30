use crate::platform::PlatformError;
use crate::settings::{ThemeFile, UiSettings};
use crate::theme::{Theme, ThemeApplicationError};
use foxfire_core::elicitation::ElicitationId;
use foxfire_core::session_core::Intent;
use std::io;
use tokio::task::JoinError;

#[derive(Debug, Clone)]
pub enum Command {
    Session(Intent),
    Host(HostCommand),
}

#[derive(Debug, Clone)]
pub enum HostCommand {
    ListThemes,
    ApplyTheme {
        settings: Box<UiSettings>,
    },
    RingBell,
    /// Opens a URL request's link in the browser; the result goes back to the
    /// request that asked.
    OpenUrl {
        elicitation: ElicitationId,
        url: String,
    },
    CopyUrl {
        elicitation: ElicitationId,
        url: String,
    },
}

#[derive(Debug)]
pub enum HostCommandResult {
    ThemesListed(Vec<ThemeFile>),
    ThemeApplied(Result<(Box<UiSettings>, Theme), ThemeApplicationError>),
    BellFailed(io::Error),
    UrlOpened { elicitation: ElicitationId, result: Result<(), PlatformError> },
    UrlCopied { elicitation: ElicitationId, result: Result<(), PlatformError> },
    TaskFailed(JoinError),
}

impl From<Intent> for Command {
    fn from(intent: Intent) -> Self {
        Self::Session(intent)
    }
}

impl From<HostCommand> for Command {
    fn from(command: HostCommand) -> Self {
        Self::Host(command)
    }
}

impl From<JoinError> for HostCommandResult {
    fn from(error: JoinError) -> Self {
        Self::TaskFailed(error)
    }
}
