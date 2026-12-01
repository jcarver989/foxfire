use crate::tasks::{blocking, spawn_in};
use clankerdiff_remote::Remotes;
use foxfire_core::fs::write_atomic;
use rouge::reactive::{Scope, Signal, Stored, signal, sleep, stored};
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use thiserror::Error;

pub use clankerdiff_remote::{
    Acp, Action, Channel, Instance, InstanceState, Inventory, Lifecycle, RemoteSpec, RemotesFile, default_file,
    short_id,
};

pub const EXPIRY_WARNING: Duration = Duration::from_mins(10);

/// What an empty or missing remotes file is edited from.
pub const STARTER: &str = "{\n  \"remotes\": []\n}\n";

/// Why the remotes file could not be read or saved.
#[derive(Debug, Error)]
pub enum RemotesFileError {
    #[error("there is no remotes file")]
    NoFile,
    #[error("could not read {}: {source}", path.display())]
    Read { path: PathBuf, source: io::Error },
    #[error(transparent)]
    Invalid(#[from] serde_json::Error),
    #[error("{} changed since it was opened", path.display())]
    Changed { path: PathBuf, current: String },
    #[error("could not write {}: {source}", path.display())]
    Write { path: PathBuf, source: io::Error },
}

/// Checks that `text` describes remotes the way the remotes file must.
pub fn parse(text: &str) -> Result<RemotesFile, RemotesFileError> {
    Ok(serde_json::from_str(text)?)
}

#[derive(Clone, Copy)]
pub struct Fleet {
    remotes: Stored<Arc<dyn Remotes>>,
    file: Stored<Option<PathBuf>>,
    state: Signal<FleetState>,
    scope: Scope,
}

struct FleetState {
    inventory: Inventory,
    file_problem: Option<String>,
}

pub fn time_left(instance: &Instance, now: SystemTime) -> Option<Duration> {
    let expires_at = instance.expires_at.filter(|_| instance.state == InstanceState::Running)?;
    Some(expires_at.duration_since(now).unwrap_or_default())
}

pub fn time_left_label(left: Duration) -> String {
    let minutes = left.as_secs() / 60;
    match (minutes / 60, minutes % 60) {
        (0, 0) => "<1m".to_owned(),
        (0, minutes) => format!("{minutes}m"),
        (hours, minutes) => format!("{hours}h {minutes:02}m"),
    }
}

impl Fleet {
    pub fn new(remotes: Arc<dyn Remotes>, file: Option<PathBuf>) -> Self {
        let fleet = Self {
            remotes: stored(remotes),
            file: stored(file),
            state: signal(FleetState { inventory: Inventory::new(Vec::new()), file_problem: None }),
            scope: Scope::new(),
        };
        spawn_in(fleet.scope, async move {
            loop {
                if !fleet.state.is_alive() {
                    return;
                }
                sleep(fleet.state.with_untracked(|state| state.inventory.poll_interval())).await;
                if !fleet.state.is_alive() {
                    return;
                }
                fleet.refresh();
            }
        });
        fleet.reload();
        fleet
    }

    pub fn file(&self) -> Option<PathBuf> {
        self.file.get()
    }

    pub fn file_problem(&self) -> Option<String> {
        self.state.with(|state| state.file_problem.clone())
    }

    pub fn with_inventory<T>(&self, read: impl FnOnce(&Inventory) -> T) -> T {
        self.state.with(|state| read(&state.inventory))
    }

    pub fn instances(&self, remote: &str) -> Vec<Instance> {
        self.with_inventory(|inventory| {
            let instances = inventory.instances(remote).iter();
            instances.filter(|instance| instance.state != InstanceState::Stopping).cloned().collect()
        })
    }

    pub fn reload(&self) {
        let read = self.file.with(|file| file.as_deref().map(RemotesFile::read).transpose());
        self.state.update(|state| match read {
            Ok(file) => {
                state.file_problem = None;
                let remotes: Vec<RemoteSpec> =
                    file.unwrap_or_default().remotes.into_iter().filter(|remote| remote.acp.is_some()).collect();
                if remotes != state.inventory.remotes() {
                    state.inventory.set_remotes(remotes);
                }
            }
            Err(error) => {
                tracing::warn!(%error, "keeping the remotes as they were");
                state.file_problem = Some(error.to_string());
            }
        });
        self.refresh();
    }

    /// The remotes file's text, or [`STARTER`] when there is no file yet.
    pub fn source(&self) -> Result<String, RemotesFileError> {
        let path = self.file().ok_or(RemotesFileError::NoFile)?;
        match fs::read_to_string(&path) {
            Ok(text) => Ok(text),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(STARTER.to_owned()),
            Err(source) => Err(RemotesFileError::Read { path, source }),
        }
    }

    /// Replaces the remotes file with `text` and reloads the remotes from it.
    ///
    /// `opened` is the text the edit started from: if the file no longer holds it, nothing is written and
    /// [`RemotesFileError::Changed`] carries what the file holds now.
    pub fn save(&self, text: &str, opened: &str) -> Result<(), RemotesFileError> {
        parse(text)?;
        let current = self.source()?;
        let path = self.file().ok_or(RemotesFileError::NoFile)?;
        if current != opened {
            return Err(RemotesFileError::Changed { path, current });
        }
        write_atomic(&path, text.as_bytes()).map_err(|source| RemotesFileError::Write { path, source })?;
        self.reload();
        Ok(())
    }

    pub fn refresh(&self) {
        let Some(listing) = self.state.try_update(|state| state.inventory.begin_listing()).flatten() else {
            return;
        };
        let (fleet, remotes) = (*self, self.remotes.get());
        spawn_in(self.scope, async move {
            let Some(listed) = blocking(move || listing.run(&*remotes)).await else {
                return;
            };
            let again = fleet.state.try_update(|state| state.inventory.finish_listing(listed));
            if again == Some(true) {
                fleet.refresh();
            }
        });
    }

    pub fn change(&self, remote: &str, id: &str, change: Lifecycle) {
        let spec =
            self.with_inventory(|inventory| inventory.remote(remote).filter(|spec| spec.can_change(change)).cloned());
        let Some(spec) = spec else { return };
        self.state.update(|state| state.inventory.begin_change(remote, id, change));
        let (fleet, remotes, id) = (*self, self.remotes.get(), id.to_owned());
        spawn_in(self.scope, async move {
            let changed = blocking(move || remotes.change(&spec, &id, change)).await;
            if let Some(Err(error)) = changed {
                tracing::warn!(%error, ?change, "could not change an instance");
            }
            if fleet.state.try_update(|state| state.inventory.finish_change()).is_some() {
                fleet.refresh();
            }
        });
    }
}
