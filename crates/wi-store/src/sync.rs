//! Explicit remote transport and crash-safe local application. Capture,
//! reads, maintenance and MCP never call this module's transport methods.
use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use wi_history::{BlobId, SyncTree, hash_bytes};

use crate::error::{Result, StoreError};
use crate::vault::Vault;

mod background;
mod exclusions;
mod journal;
mod local_only;
#[cfg(feature = "remote")]
mod remote;
mod transport;

pub use background::SyncHandle;
pub use local_only::{
    LOCAL_EDITION, LOCAL_EDITION_REFUSAL, LOCAL_ONLY_INTERRUPTED, LOCAL_ONLY_REFUSAL,
    LocalOnlySwitch,
};

const CONFIG: &str = "sync-config.json";
const STATE: &str = "sync-state.json";
const INTENT: &str = "sync-intent.json";
/// Files above this size never enter history (capture, writes, ingest).
pub(crate) const LIMIT: u64 = 50 * 1024 * 1024;
/// The comment line above each managed large-file exclude rule.
const LARGE_MARK: &str = "# wiki-island: file exceeds 50 MB";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Config {
    url: String,
    branch: String,
}

/// Persisted retry state, private to this device.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SyncStatus {
    pub configured: bool,
    pub failures: u32,
    pub failing_since_ms: Option<u64>,
    pub next_attempt_ms: u64,
    pub last_success_ms: Option<u64>,
    pub health_reported: bool,
    /// One plain line, once after 24 hours of continuous failure.
    pub health: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SyncReport {
    pub changed: Vec<String>,
    pub conflicts: Vec<String>,
    pub excluded: Vec<String>,
    pub pushed: bool,
    pub deferred: bool,
    /// Notes edited on this device while sync was applying: the edit stays
    /// visible and is saved as a follow-up local change.
    pub kept_local: Vec<String>,
    pub status: SyncStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Update {
    path: String,
    old: Option<BlobId>,
    new: Option<BlobId>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Intent {
    actor: crate::Ingress,
    seq: u64,
    expected: Option<String>,
    target: String,
    updates: Vec<Update>,
    conflicts: Vec<(String, String)>,
}

fn invalid(message: &str) -> StoreError {
    StoreError::Invalid(message.into())
}

impl Vault {
    /// One explicit attempt ignores the scheduler backoff. Transport is
    /// outside every engine lock; a fresh local snapshot is taken afterward.
    pub fn sync(&self) -> Result<SyncReport> {
        self.refuse_local_only()?;
        self.sync_attempt(false)
    }

    /// Background attempt honors the device's persisted backoff.
    pub fn sync_background(&self) -> Result<SyncReport> {
        self.refuse_local_only()?;
        self.sync_attempt(true)
    }

    /// The local edition has no transport; the refusal above always fires.
    #[cfg(not(feature = "remote"))]
    fn sync_attempt(&self, _background: bool) -> Result<SyncReport> {
        Err(StoreError::Invalid(LOCAL_EDITION_REFUSAL.into()))
    }

    /// Refuse protected or colliding paths. Returns the paths this device's
    /// file system cannot create (see [`Vault::creatable`]): they stay in
    /// history and on other devices, and sync goes on without them here.
    fn validate_sync_tree(&self, tree: &SyncTree) -> Result<BTreeSet<String>> {
        let mut identities = BTreeSet::new();
        for path in tree.keys() {
            // A name this device cannot store (Windows D7) is not a protected
            // path: it stays in history and is skipped here as uncreatable.
            let normalized = if crate::paths::host_can_name(path) {
                crate::paths::normalize(self.root(), path)?
            } else {
                path.clone()
            };
            if normalized != *path
                || sync_internal(path)
                || path
                    .split('/')
                    .any(|part| crate::paths::fold(part) == ".git")
            {
                return Err(invalid(
                    "The remote contains a protected path; notes were left unchanged.",
                ));
            }
            if !identities.insert(crate::paths::fold(path)) {
                return Err(invalid(
                    "The remote contains colliding file names; notes were left unchanged.",
                ));
            }
        }
        for path in &identities {
            for (at, _) in path.match_indices('/') {
                if identities.contains(&path[..at]) {
                    return Err(invalid(
                        "The remote has a file where a folder is needed; notes were left unchanged.",
                    ));
                }
            }
        }
        Ok(tree
            .keys()
            .filter(|path| !self.creatable(path))
            .cloned()
            .collect())
    }

    /// Whether `path` fits this device's file system under the vault root,
    /// with room for the sibling staging and conflict-copy names sync uses:
    /// every folder name at most 255 bytes, the file name at most 224, the
    /// whole path under the platform path limit, and no name the file
    /// system rejects outright.
    pub(crate) fn creatable(&self, path: &str) -> bool {
        const NAME_MAX: usize = 255;
        // `.<name>.wi-conflict-sync-<12 hex>` is the longest sibling.
        const SIBLING: usize = 31;
        const PATH_MAX: usize = if cfg!(target_os = "macos") {
            1024
        } else {
            4096
        };
        let mut parts = path.split('/').peekable();
        while let Some(part) = parts.next() {
            let limit = if parts.peek().is_some() {
                NAME_MAX
            } else {
                NAME_MAX - SIBLING
            };
            if part.is_empty() || part.len() > limit {
                return false;
            }
        }
        if !crate::paths::host_can_name(path) {
            return false;
        }
        let full = self.root().join(path);
        if full.as_os_str().len() + SIBLING >= PATH_MAX {
            return false;
        }
        !matches!(
            std::fs::symlink_metadata(&full),
            Err(e) if e.kind() == std::io::ErrorKind::InvalidFilename
        )
    }
}

#[cfg(feature = "remote")]
fn conflict_path(path: &str, remote: &str) -> String {
    match path.rsplit_once('/') {
        Some((dir, name)) => format!("{dir}/{}", copy_name(name, &remote[..12])),
        None => copy_name(path, &remote[..12]),
    }
}

/// `.<name>.wi-conflict-sync-<suffix>`. The copy must itself be creatable
/// (see `Vault::creatable`), so its file name stays within 224 bytes: a
/// long note name is shortened at a character boundary and ends in a
/// digest of the full name, keeping copies of different notes apart.
fn copy_name(name: &str, suffix: &str) -> String {
    const NAME_LIMIT: usize = 255 - 31;
    const ROOM: usize = NAME_LIMIT - ".".len() - ".wi-conflict-sync-".len() - 12;
    if name.len() <= ROOM {
        return format!(".{name}.wi-conflict-sync-{suffix}");
    }
    let digest = &hash_bytes(name.as_bytes())[7..15];
    let mut end = ROOM - 1 - digest.len();
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    format!(".{}~{digest}.wi-conflict-sync-{suffix}", &name[..end])
}

// Committed sync copies use the existing conflict-copy protocol. They are
// readable by path but never indexed or adopted as another active claim.
fn sync_internal(path: &str) -> bool {
    let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
    let copy = name.starts_with('.')
        && name
            .rsplit_once(".wi-conflict-sync-")
            .is_some_and(|(_, suffix)| {
                suffix.len() == 12 && suffix.bytes().all(|c| c.is_ascii_hexdigit())
            });
    if copy {
        let probe = if parent.is_empty() {
            "sync-copy".into()
        } else {
            format!("{parent}/sync-copy")
        };
        crate::paths::is_engine_internal(&probe)
    } else {
        crate::paths::is_engine_internal(path)
    }
}
