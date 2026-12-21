//! The per-device "local only" switch. While it is on, the engine makes no
//! network attempt for this notes folder on this device. The switch lives in
//! device state, outside the notes folder, so it is never synced and
//! survives uninstall.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use wi_history::durable;

use crate::error::{Result, StoreError};
use crate::vault::Vault;

/// The one sentence every refused network entry point returns.
pub const LOCAL_ONLY_REFUSAL: &str = "These notes are set to stay on this device, so nothing was sent. Run wi setup --online to allow sync and publishing again.";

/// Whether this build is the local edition: built without the `remote`
/// feature, so it contains no code that contacts a remote.
pub const LOCAL_EDITION: bool = cfg!(not(feature = "remote"));

/// The one sentence every network command of the local edition returns.
pub const LOCAL_EDITION_REFUSAL: &str = "This is the local edition of wiki-island: notes stay on this device, and it cannot sync or publish. Install the standard edition to use those.";

const FILE: &str = "network.json";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u32,
    local_only: bool,
}

impl Vault {
    fn network_file(&self) -> Result<PathBuf> {
        Ok(self.device_state_dir()?.join(FILE))
    }

    /// Whether local only is on. An absent file, or no data directory on
    /// this device, means off; a file that cannot be read or understood
    /// means on, so a damaged record never sends anything.
    /// The local edition is always local only and reads no file.
    pub fn local_only(&self) -> Result<bool> {
        if LOCAL_EDITION {
            return Ok(true);
        }
        let Ok(path) = self.network_file() else {
            return Ok(false);
        };
        match std::fs::read(&path) {
            Ok(bytes) => Ok(serde_json::from_slice::<Record>(&bytes)
                .ok()
                .filter(|record| record.version == 1)
                .is_none_or(|record| record.local_only)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(_) => Ok(true),
        }
    }

    /// Record the switch. Nothing else is changed: saved connection
    /// settings stay as they are.
    /// In the local edition, turning it on writes nothing and turning it
    /// off is refused.
    pub fn set_local_only(&self, on: bool) -> Result<()> {
        if LOCAL_EDITION {
            return if on {
                Ok(())
            } else {
                Err(StoreError::Invalid(LOCAL_EDITION_REFUSAL.into()))
            };
        }
        let path = self.network_file()?;
        let dir = path
            .parent()
            .ok_or_else(|| StoreError::Invalid("The device state folder is missing.".into()))?;
        durable::create_dir_durable(dir, self.history.durability())?;
        let bytes = serde_json::to_vec(&Record {
            version: 1,
            local_only: on,
        })
        .map_err(|_| StoreError::Invalid("The local only setting could not be saved.".into()))?;
        durable::write_atomic(&path, &bytes, self.history.durability())?;
        Ok(())
    }

    /// The first statement of every network entry point.
    pub(crate) fn refuse_local_only(&self) -> Result<()> {
        if LOCAL_EDITION {
            return Err(StoreError::Invalid(LOCAL_EDITION_REFUSAL.into()));
        }
        if self.local_only()? {
            return Err(StoreError::Invalid(LOCAL_ONLY_REFUSAL.into()));
        }
        Ok(())
    }
}

#[cfg(all(test, feature = "remote"))]
mod tests {
    use super::*;
    use crate::{OpenOptions, Placement, StorageMode};

    fn vault(temp: &tempfile::TempDir) -> Vault {
        Vault::init_placed(
            temp.path().join("notes"),
            OpenOptions {
                index_path: Some(temp.path().join("cache/index.sqlite3")),
            },
            Placement {
                data_root: Some(temp.path().join("data")),
                storage: Some(StorageMode::Git),
            },
        )
        .unwrap()
        .0
    }

    #[test]
    fn absent_file_means_off() {
        let temp = tempfile::TempDir::new().unwrap();
        let vault = vault(&temp);
        assert!(!vault.local_only().unwrap());
        vault.refuse_local_only().unwrap();
    }

    #[test]
    fn set_then_read_round_trips() {
        let temp = tempfile::TempDir::new().unwrap();
        let vault = vault(&temp);
        vault.set_local_only(true).unwrap();
        assert!(vault.local_only().unwrap());
        let path = vault.network_file().unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            r#"{"version":1,"local_only":true}"#
        );
        let refusal = vault.refuse_local_only().unwrap_err().to_string();
        assert!(refusal.contains(LOCAL_ONLY_REFUSAL), "{refusal}");
        vault.set_local_only(false).unwrap();
        assert!(!vault.local_only().unwrap());
    }

    #[test]
    fn garbage_file_fails_closed() {
        let temp = tempfile::TempDir::new().unwrap();
        let vault = vault(&temp);
        let path = vault.network_file().unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        for bad in [
            &b"not json"[..],
            br#"{"version":1,"local_only":"no"}"#,
            br#"{"version":2,"local_only":false}"#,
            b"",
        ] {
            std::fs::write(&path, bad).unwrap();
            assert!(vault.local_only().unwrap(), "{bad:?}");
        }
    }

    #[test]
    fn online_rewrites_a_garbage_file() {
        let temp = tempfile::TempDir::new().unwrap();
        let vault = vault(&temp);
        let path = vault.network_file().unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"{{{").unwrap();
        vault.set_local_only(false).unwrap();
        assert!(!vault.local_only().unwrap());
    }
}
