//! The "local only" switch of one notes folder on one device. While it is
//! on, the engine starts no network step for this folder. The record sits
//! beside the sync settings in the history's `wi` directory, so every
//! process that opens the folder reads the same record whatever its
//! data-root environment; it is never part of the notes, so it is never
//! synced, and it survives uninstall.

use std::path::PathBuf;

use serde_json::Value;
use wi_history::{PublisherLock, durable};

use crate::error::{Result, StoreError};
use crate::vault::Vault;

/// The one sentence every refused network entry point returns.
pub const LOCAL_ONLY_REFUSAL: &str = "These notes are set to stay on this device, so nothing was sent. Run wi setup --online to allow sync and publishing again.";

/// The sentence a step refused mid-run returns: an earlier step of the same
/// run may already have sent something.
pub const LOCAL_ONLY_INTERRUPTED: &str = "Local only was turned on while this was running, so it stopped. What was already sent stays where it is.";

/// Whether this build is the local edition: built without the `remote`
/// feature, so it contains no code that contacts a remote.
pub const LOCAL_EDITION: bool = cfg!(not(feature = "remote"));

/// The one sentence every network command of the local edition returns.
pub const LOCAL_EDITION_REFUSAL: &str = "This is the local edition of wiki-island: notes stay on this device, and it cannot sync or publish. Install the standard edition to use those.";

const FILE: &str = "network.json";

/// What `set_local_only` writes. Reading goes through `read_switch`.
#[derive(serde::Serialize)]
struct Record {
    version: u32,
    local_only: bool,
}

impl Vault {
    fn network_file(&self) -> PathBuf {
        self.sync_file(FILE)
    }

    /// Whether local only is on; see `LocalOnlySwitch::is_on`.
    pub fn local_only(&self) -> Result<bool> {
        Ok(self.local_only_switch().is_on())
    }

    /// A reader of this folder's switch that needs no open vault, for a
    /// check made between network steps on another thread.
    pub fn local_only_switch(&self) -> LocalOnlySwitch {
        LocalOnlySwitch {
            path: self.network_file(),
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
        let bytes = serde_json::to_vec(&Record {
            version: 1,
            local_only: on,
        })
        .map_err(|_| StoreError::Invalid("The local only setting could not be saved.".into()))?;
        // The publisher lock is never held across a network step, so it
        // serializes concurrent writers (they share one temporary name)
        // and orders this write against a connection setup.
        let _guard = PublisherLock::acquire(&self.history)?;
        let path = self.network_file();
        // A directory at the path is a damaged record and already reads on.
        // Turning on leaves it in place, so the switch never reads off in
        // between. Turning off removes an empty one so the rename below can
        // replace it; a non-empty one is never removed, and the write fails.
        if std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_dir()) {
            if on {
                return Ok(());
            }
            let _ = std::fs::remove_dir(&path);
        }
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

    /// The check made before each later step of a run the entry check
    /// admitted: the run may already have sent something.
    #[cfg(feature = "remote")]
    pub(crate) fn interrupt_local_only(&self) -> Result<()> {
        if self.local_only()? {
            return Err(StoreError::Invalid(LOCAL_ONLY_INTERRUPTED.into()));
        }
        Ok(())
    }
}

/// The switch of one notes folder, read afresh on every call.
#[derive(Debug, Clone)]
pub struct LocalOnlySwitch {
    path: PathBuf,
}

impl LocalOnlySwitch {
    /// No directory entry at the path means off. Any entry that is not a
    /// regular file holding a JSON object with `"version": 1` and a
    /// boolean `"local_only"` means on, so a damaged record never sends
    /// anything. The local edition is always on and reads no file.
    pub fn is_on(&self) -> bool {
        if LOCAL_EDITION {
            return true;
        }
        match std::fs::symlink_metadata(&self.path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return false,
            Ok(meta) if meta.is_file() => {}
            _ => return true,
        }
        let Ok(bytes) = std::fs::read(&self.path) else {
            return true;
        };
        read_switch(&bytes).unwrap_or(true)
    }
}

/// The recorded value, or `None` when the bytes are not the expected record.
fn read_switch(bytes: &[u8]) -> Option<bool> {
    let Value::Object(record) = serde_json::from_slice::<Value>(bytes).ok()? else {
        return None;
    };
    if record.get("version")?.as_u64()? != 1 {
        return None;
    }
    record.get("local_only")?.as_bool()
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
        let path = vault.network_file();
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
        let path = vault.network_file();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        for bad in [
            &b"not json"[..],
            br#"{"version":1,"local_only":"no"}"#,
            br#"{"version":2,"local_only":false}"#,
            br#"[1,false]"#,
            br#"{"version":1}"#,
            br#"{"local_only":false}"#,
            br#"{"version":"1","local_only":false}"#,
            b"false",
            b"",
        ] {
            std::fs::write(&path, bad).unwrap();
            assert!(vault.local_only().unwrap(), "{bad:?}");
        }
        std::fs::write(&path, br#"{"version":1,"local_only":false}"#).unwrap();
        assert!(!vault.local_only().unwrap());
    }

    #[test]
    fn a_directory_at_the_path_fails_closed() {
        let temp = tempfile::TempDir::new().unwrap();
        let vault = vault(&temp);
        std::fs::create_dir_all(vault.network_file()).unwrap();
        assert!(vault.local_only().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn a_dangling_symlink_fails_closed() {
        let temp = tempfile::TempDir::new().unwrap();
        let vault = vault(&temp);
        let path = vault.network_file();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(temp.path().join("missing.json"), &path).unwrap();
        assert!(vault.local_only().unwrap());
    }

    #[test]
    fn the_record_sits_beside_the_sync_settings() {
        let temp = tempfile::TempDir::new().unwrap();
        let vault = vault(&temp);
        vault.set_local_only(true).unwrap();
        let beside = vault.sync_file(super::super::CONFIG).with_file_name(FILE);
        assert_eq!(vault.network_file(), beside);
        assert_eq!(beside, vault.root().join(".git/wi").join(FILE));
        assert!(beside.is_file());
        let mut stack = vec![temp.path().join("data")];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                assert_ne!(entry.file_name(), FILE, "{:?}", entry.path());
                if entry.path().is_dir() {
                    stack.push(entry.path());
                }
            }
        }
    }

    #[test]
    fn handles_with_different_data_roots_read_the_same_switch() {
        let temp = tempfile::TempDir::new().unwrap();
        let first = vault(&temp);
        let second = Vault::open_placed(
            temp.path().join("notes"),
            OpenOptions {
                index_path: Some(temp.path().join("other-cache/index.sqlite3")),
            },
            Placement {
                data_root: Some(temp.path().join("other-data")),
                storage: None,
            },
        )
        .unwrap();
        assert_ne!(
            first.device_state_dir().unwrap(),
            second.device_state_dir().unwrap()
        );
        first.set_local_only(true).unwrap();
        assert!(second.local_only().unwrap());
        second.set_local_only(false).unwrap();
        assert!(!first.local_only().unwrap());
    }

    #[test]
    fn concurrent_switch_writers_all_succeed() {
        let temp = tempfile::TempDir::new().unwrap();
        drop(vault(&temp));
        let root = temp.path().join("notes");
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let root = root.clone();
                let data = temp.path().join("data");
                let index = temp.path().join("cache/index.sqlite3");
                std::thread::spawn(move || {
                    let vault = Vault::open_placed(
                        root,
                        OpenOptions {
                            index_path: Some(index),
                        },
                        Placement {
                            data_root: Some(data),
                            storage: None,
                        },
                    )
                    .unwrap();
                    for _ in 0..20 {
                        vault.set_local_only(true).unwrap();
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        assert!(vault(&temp).local_only().unwrap());
    }

    #[test]
    fn sync_setup_rechecks_after_waiting_for_its_lock() {
        let temp = tempfile::TempDir::new().unwrap();
        let vault = vault(&temp);
        vault
            .sync_setup("https://example.invalid/first.git")
            .unwrap();
        let config = vault.sync_file(super::super::CONFIG);
        let state = vault.sync_file(super::super::STATE);
        let saved = (
            std::fs::read(&config).unwrap(),
            std::fs::read(&state).unwrap(),
        );
        // The second handle is opened before the lock is taken: opening
        // replays under the same lock, which would otherwise hold the setup
        // before its first check and let it pass without the re-check.
        let root = vault.root().to_path_buf();
        let data = temp.path().join("data");
        let index = temp.path().join("cache/index.sqlite3");
        let (opened, wait_opened) = std::sync::mpsc::channel();
        let (go, wait_go) = std::sync::mpsc::channel::<()>();
        let setup = std::thread::spawn(move || {
            let second = Vault::open_placed(
                root,
                OpenOptions {
                    index_path: Some(index),
                },
                Placement {
                    data_root: Some(data),
                    storage: None,
                },
            )
            .unwrap();
            opened.send(()).unwrap();
            wait_go.recv().unwrap();
            second
                .sync_setup("https://example.invalid/second.git")
                .map(|_| ())
        });
        wait_opened.recv().unwrap();
        let guard = PublisherLock::acquire(&vault.history).unwrap();
        go.send(()).unwrap();
        // The setup passes its first check (off) and waits for the lock.
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert!(!setup.is_finished(), "the setup did not wait for the lock");
        std::fs::write(vault.network_file(), br#"{"version":1,"local_only":true}"#).unwrap();
        drop(guard);
        let refusal = setup.join().unwrap().unwrap_err().to_string();
        assert!(refusal.contains(LOCAL_ONLY_REFUSAL), "{refusal}");
        assert_eq!(
            (
                std::fs::read(&config).unwrap(),
                std::fs::read(&state).unwrap()
            ),
            saved
        );
    }

    #[test]
    fn turning_on_leaves_a_directory_record_in_place() {
        let temp = tempfile::TempDir::new().unwrap();
        let vault = vault(&temp);
        let path = vault.network_file();
        std::fs::create_dir_all(&path).unwrap();
        vault.set_local_only(true).unwrap();
        assert!(std::fs::symlink_metadata(&path).unwrap().is_dir());
        assert!(vault.local_only().unwrap());
    }

    #[test]
    fn turning_on_never_reads_off_when_the_write_cannot_happen() {
        let temp = tempfile::TempDir::new().unwrap();
        let vault = vault(&temp);
        let path = vault.network_file();
        std::fs::create_dir_all(&path).unwrap();
        std::fs::create_dir_all(path.with_extension("tmp")).unwrap();
        vault.set_local_only(true).unwrap();
        assert!(vault.local_only().unwrap());
    }

    #[test]
    fn turning_on_leaves_a_non_empty_directory_record_in_place() {
        let temp = tempfile::TempDir::new().unwrap();
        let vault = vault(&temp);
        let path = vault.network_file();
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("kept"), b"kept").unwrap();
        vault.set_local_only(true).unwrap();
        assert_eq!(std::fs::read(path.join("kept")).unwrap(), b"kept");
        assert!(vault.local_only().unwrap());
    }

    #[test]
    fn turning_off_removes_an_empty_directory_record() {
        let temp = tempfile::TempDir::new().unwrap();
        let vault = vault(&temp);
        let path = vault.network_file();
        std::fs::create_dir_all(&path).unwrap();
        vault.set_local_only(false).unwrap();
        assert!(std::fs::symlink_metadata(&path).unwrap().is_file());
        assert!(!vault.local_only().unwrap());
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir_all(&path).unwrap();
        std::fs::create_dir_all(path.with_extension("tmp")).unwrap();
        assert!(vault.set_local_only(false).is_err());
        assert!(!vault.local_only().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn turning_on_replaces_a_symlink() {
        let temp = tempfile::TempDir::new().unwrap();
        let vault = vault(&temp);
        let path = vault.network_file();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let target = temp.path().join("elsewhere.json");
        std::fs::write(&target, b"kept").unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        vault.set_local_only(true).unwrap();
        assert!(std::fs::symlink_metadata(&path).unwrap().is_file());
        assert!(vault.local_only().unwrap());
        assert_eq!(std::fs::read(&target).unwrap(), b"kept");
    }

    #[test]
    fn set_local_only_fails_on_a_non_empty_directory() {
        let temp = tempfile::TempDir::new().unwrap();
        let vault = vault(&temp);
        let path = vault.network_file();
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("kept"), b"kept").unwrap();
        assert!(vault.set_local_only(false).is_err());
        assert_eq!(std::fs::read(path.join("kept")).unwrap(), b"kept");
        assert!(vault.local_only().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn set_local_only_replaces_a_symlink() {
        let temp = tempfile::TempDir::new().unwrap();
        let vault = vault(&temp);
        let path = vault.network_file();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let target = temp.path().join("elsewhere.json");
        std::fs::write(&target, b"kept").unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        vault.set_local_only(false).unwrap();
        assert!(std::fs::symlink_metadata(&path).unwrap().is_file());
        assert!(!vault.local_only().unwrap());
        assert_eq!(std::fs::read(&target).unwrap(), b"kept");
    }

    #[test]
    fn online_rewrites_a_garbage_file() {
        let temp = tempfile::TempDir::new().unwrap();
        let vault = vault(&temp);
        let path = vault.network_file();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"{{{").unwrap();
        vault.set_local_only(false).unwrap();
        assert!(!vault.local_only().unwrap());
    }
}
