use crate::command::{HostCommand, HostCommandResult};
use crate::platform::{open_url, ring_bell, write_clipboard};
use crate::settings::{UiSettings, list_theme_files, save_settings};
use crate::theme::{Theme, ThemeApplicationError};
use std::convert::identity;
use std::future::pending;
use tokio::task::{AbortHandle, JoinSet, spawn_blocking};
use tracing::error;

pub trait Host {
    fn execute(&mut self, command: HostCommand);
}

/// Runs host work off the UI thread. A newer theme listing supersedes the one in
/// flight, so a slow read never overwrites a fresher result.
#[derive(Default)]
pub struct TuiHost {
    tasks: JoinSet<HostCommandResult>,
    listing_themes: Option<AbortHandle>,
}

impl Host for TuiHost {
    fn execute(&mut self, command: HostCommand) {
        match command {
            HostCommand::ListThemes => {
                let listing = self.tasks.spawn_blocking(|| HostCommandResult::ThemesListed(list_theme_files()));
                if let Some(superseded) = self.listing_themes.replace(listing) {
                    superseded.abort();
                }
            }
            HostCommand::ApplyTheme { settings } => {
                self.tasks.spawn(apply_theme(settings));
            }
            // Rung inline: a write from another task could land inside a frame
            // the renderer is still writing.
            HostCommand::RingBell => {
                if let Err(error) = ring_bell() {
                    self.tasks.spawn(async move { HostCommandResult::BellFailed(error) });
                }
            }
            HostCommand::OpenUrl { elicitation, url } => {
                self.tasks.spawn_blocking(move || HostCommandResult::UrlOpened { elicitation, result: open_url(&url) });
            }
            HostCommand::CopyUrl { elicitation, url } => {
                self.tasks.spawn_blocking(move || HostCommandResult::UrlCopied {
                    elicitation,
                    result: write_clipboard(&url),
                });
            }
        }
    }
}

impl TuiHost {
    pub async fn next(&mut self) -> HostCommandResult {
        loop {
            match self.tasks.join_next_with_id().await {
                Some(Ok((id, HostCommandResult::ThemesListed(files)))) => {
                    if self.listing_themes.take_if(|listing| listing.id() == id).is_some() {
                        return HostCommandResult::ThemesListed(files);
                    }
                }
                Some(Ok((_, result))) => return result,
                Some(Err(error)) if error.is_cancelled() => {}
                Some(Err(error)) => return HostCommandResult::TaskFailed(error),
                None => return pending().await,
            }
        }
    }

    pub async fn shutdown(&mut self) {
        if let Some(listing) = self.listing_themes.take() {
            listing.abort();
        }
        while let Some(result) = self.tasks.join_next().await {
            if let Err(error) = result
                && !error.is_cancelled()
            {
                error!(%error, "background task failed during shutdown");
            }
        }
    }
}

async fn apply_theme(settings: Box<UiSettings>) -> HostCommandResult {
    HostCommandResult::ThemeApplied(
        spawn_blocking(move || {
            let theme = Theme::load_selection(&settings.theme)?;
            save_settings(&settings).map_err(ThemeApplicationError::Save)?;
            Ok((settings, theme))
        })
        .await
        .map_err(ThemeApplicationError::Task)
        .and_then(identity),
    )
}
