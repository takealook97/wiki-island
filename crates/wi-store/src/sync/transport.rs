//! Sync configuration files. The git transport is in `remote.rs`.

use std::path::PathBuf;

use serde::Serialize;
use wi_history::{PublisherLock, durable};

use crate::error::{Result, StoreError};
use crate::vault::Vault;

use super::*;

impl Vault {
    pub(super) fn sync_file(&self, name: &str) -> PathBuf {
        self.history.wi_dir().join(name)
    }

    pub(super) fn load_sync<T: serde::de::DeserializeOwned>(
        &self,
        name: &str,
    ) -> Result<Option<T>> {
        let path = self.sync_file(name);
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|_| invalid("The saved sync state cannot be read; your notes are safe.")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(StoreError::io(path, e)),
        }
    }
    pub(super) fn save_sync(&self, name: &str, value: &impl Serialize) -> Result<()> {
        let path = self.sync_file(name);
        let bytes =
            serde_json::to_vec(value).map_err(|_| invalid("The sync state could not be saved."))?;
        durable::write_atomic(&path, &bytes, self.history.durability())?;
        Ok(())
    }

    /// Configure an existing remote. This does not contact it.
    pub fn sync_setup(&self, url: &str) -> Result<SyncStatus> {
        self.refuse_local_only()?;
        if self.storage_mode() != wi_history::StorageMode::Git {
            return Err(invalid(
                "This folder already uses file sync; git remote sync needs git mode.",
            ));
        }
        if url.is_empty()
            || url.starts_with('-')
            || url.chars().any(char::is_control)
            || url.starts_with("ext:")
            || url.contains("::")
            || (url.contains("://")
                && !["https://", "ssh://", "file://"]
                    .iter()
                    .any(|scheme| url.starts_with(scheme)))
        {
            return Err(invalid("Use an HTTPS, SSH or local git remote address."));
        }
        let branch = "main".to_owned();
        let _guard = PublisherLock::acquire(&self.history)?;
        // The switch may have turned on while this waited for the lock;
        // `set_local_only` writes under the same lock.
        self.refuse_local_only()?;
        self.save_sync(
            CONFIG,
            &Config {
                url: url.into(),
                branch,
            },
        )?;
        self.save_sync(STATE, &SyncStatus::default())?;
        self.sync_status()
    }

    pub fn sync_status(&self) -> Result<SyncStatus> {
        let mut status = self.load_sync::<SyncStatus>(STATE)?.unwrap_or_default();
        status.configured = self.load_sync::<Config>(CONFIG)?.is_some();
        Ok(status)
    }
}
