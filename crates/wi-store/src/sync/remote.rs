//! The remote half of sync: the bounded `git` subprocess and the attempt
//! that drives `ls-remote`, `fetch` and `push`. Compiled only with the
//! `remote` feature; the local edition has no code that contacts a remote.

use std::fs::File;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use wi_history::{PublisherLock, SyncRepo};

use crate::error::{Result, StoreError};
use crate::vault::Vault;
use crate::work::{WorkKind, WorkRequest};

use super::*;

const TIMEOUT: Duration = Duration::from_secs(60);

impl Vault {
    pub(super) fn sync_attempt(&self, background: bool) -> Result<SyncReport> {
        let config = self
            .load_sync::<Config>(CONFIG)?
            .ok_or_else(|| invalid("Sync is not connected; run wi sync setup <url>."))?;
        if self.storage_mode() != wi_history::StorageMode::Git {
            return Err(invalid("Git remote sync is available in git mode only."));
        }
        let status = self.sync_status()?;
        let now = crate::work::now_ms();
        if background && now < status.next_attempt_ms {
            return Ok(SyncReport {
                deferred: true,
                status,
                ..Default::default()
            });
        }
        let result = self.sync_inner(&config);
        if let Err(StoreError::Invalid(message)) = &result
            && (message == LOCAL_ONLY_REFUSAL || message == LOCAL_ONLY_INTERRUPTED)
        {
            // Local only turned on during the attempt: nothing failed, so
            // the retry state is left as it was.
            return result;
        }
        let now = crate::work::now_ms();
        let guard = PublisherLock::acquire(&self.history)?;
        let mut status = self.sync_status()?;
        status.health = None;
        match &result {
            Ok(_) => {
                status.failures = 0;
                status.failing_since_ms = None;
                status.next_attempt_ms = 0;
                status.last_success_ms = Some(now);
                status.health_reported = false;
            }
            Err(_) => {
                status.failures = status.failures.saturating_add(1);
                let first = *status.failing_since_ms.get_or_insert(now);
                let seconds = 60u64
                    .saturating_mul(1u64 << status.failures.saturating_sub(1).min(6))
                    .min(3600);
                status.next_attempt_ms = now.saturating_add(seconds * 1000);
                if now.saturating_sub(first) >= 24 * 60 * 60 * 1000 && !status.health_reported {
                    status.health = Some("Notes are saved here, but sync has been unavailable for a day; check your connection and remote access.".into());
                    status.health_reported = true;
                }
            }
        }
        self.save_sync(STATE, &status)?;
        drop(guard);
        result.map(|mut report| {
            report.status = status;
            report
        })
    }

    fn sync_inner(&self, config: &Config) -> Result<SyncReport> {
        self.recover_sync()?;
        let excluded = self.exclude_large_files()?;
        let ingress = self.auto_ingest()?;
        if !ingress.failed.is_empty() {
            return Err(invalid(
                "Some notes are waiting to be saved; sync will retry.",
            ));
        }
        let flushed = self.flush()?;
        if flushed.remaining != 0 {
            return Err(invalid("Some saves are still finishing; sync will retry."));
        }
        crate::fault::abort_at("sync_after_flush");
        let (head_ok, remote_head, _) =
            self.transport(&["ls-remote", "--symref", &config.url, "HEAD"])?;
        if !head_ok {
            return Err(invalid(
                "Sync could not reach the remote; check your connection and remote access.",
            ));
        }
        let remote_head = String::from_utf8_lossy(&remote_head);
        let branch = remote_head
            .lines()
            .find_map(|line| {
                line.strip_prefix("ref: ")
                    .and_then(|s| s.strip_suffix("\tHEAD"))
            })
            .map(str::to_owned)
            .unwrap_or_else(|| empty_remote_branch(config));
        let (ok, refs, code) =
            self.transport(&["ls-remote", "--exit-code", &config.url, &branch])?;
        if !ok && code != 2 {
            return Err(invalid(
                "Sync could not reach the remote; check your connection and remote access.",
            ));
        }
        let fetch_ref = format!(
            "refs/wi-sync/{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        );
        let remote = if refs.is_empty() {
            None
        } else {
            let spec = format!("{branch}:{fetch_ref}");
            let (ok, _, _) = self.transport(&[
                "fetch",
                "--no-tags",
                "--no-write-fetch-head",
                "--no-auto-maintenance",
                "--no-recurse-submodules",
                &config.url,
                &spec,
            ])?;
            if !ok {
                return Err(invalid("Sync could not download notes; it will retry."));
            }
            let text = std::fs::read_to_string(self.history.git_dir().join(&fetch_ref))
                .map_err(|_| invalid("Downloaded notes could not be read; sync will retry."))?;
            Some(text.trim().to_owned())
        };
        crate::fault::abort_at("sync_after_fetch");
        let applied = self.apply_remote(remote.as_deref(), excluded);
        // Private temporary ref only; never a branch or a user's ref.
        let _ = std::fs::remove_file(self.history.git_dir().join(&fetch_ref));
        let mut report = applied?;
        if !report.kept_local.is_empty() {
            self.save_kept_edits(&report.kept_local)?;
            let flushed = self.flush()?;
            if flushed.remaining != 0 {
                return Err(invalid("Some saves are still finishing; sync will retry."));
            }
        }
        crate::fault::abort_at("sync_before_push");
        if let Some(head) = SyncRepo::head(&self.history)? {
            let large =
                SyncRepo::outgoing_large_paths(&self.history, &head, remote.as_deref(), LIMIT)?;
            if !large.is_empty() {
                for path in large {
                    self.record_work(WorkRequest::new(WorkKind::RecoveryProblem, path, "A file larger than 50 MB is already in local history; notes are saved here and upload was stopped without rewriting history."))?;
                }
                return Err(invalid(
                    "Local history contains a file larger than 50 MB; your notes are saved here and upload was stopped.",
                ));
            }
            let spec = format!("{head}:{branch}");
            let (ok, _, _) =
                self.transport(&["push", "--porcelain", "--no-verify", &config.url, &spec])?;
            if !ok {
                return Err(invalid(
                    "Sync could not upload notes; they are saved here and it will retry.",
                ));
            }
            report.pushed = true;
        }
        crate::fault::abort_at("sync_after_push");
        Ok(report)
    }

    /// A bounded, noninteractive subprocess. Output is spooled to unique
    /// local files so a verbose transport cannot deadlock a full pipe.
    pub(super) fn transport(&self, args: &[&str]) -> Result<(bool, Vec<u8>, i32)> {
        // Checked before every spawn, so an attempt admitted earlier starts
        // no later step once local only is on.
        self.interrupt_local_only()?;
        let id = format!("{}-{}", std::process::id(), uuid::Uuid::new_v4().simple());
        let out_path = self.sync_file(&format!("transport-{id}.out"));
        let result = (|| {
            let out = File::create(&out_path).map_err(|e| StoreError::io(&out_path, e))?;
            let mut command = Command::new("git");
            command
                .arg("--git-dir")
                .arg(self.history.git_dir())
                .arg("--work-tree")
                .arg(self.root());
            #[cfg(not(windows))]
            command
                .args([
                    "-c",
                    "core.hooksPath=/dev/null",
                    "-c",
                    "protocol.ext.allow=never",
                    "-c",
                    "credential.interactive=false",
                ])
                .env("GIT_ASKPASS", "/usr/bin/false")
                .env("SSH_ASKPASS", "/usr/bin/false");
            #[cfg(windows)]
            {
                // D15: an empty hooks directory under the engine dir instead
                // of /dev/null, and askpass helpers that do not exist, so
                // git fails instead of prompting.
                let hooks = self.sync_file("no-hooks");
                std::fs::create_dir_all(&hooks).map_err(|e| StoreError::io(&hooks, e))?;
                let mut hooks_path = std::ffi::OsString::from("core.hooksPath=");
                hooks_path.push(hooks.as_os_str());
                let askpass = self.sync_file("no-askpass").join("askpass.exe");
                command
                    .arg("-c")
                    .arg(hooks_path)
                    .args([
                        "-c",
                        "protocol.ext.allow=never",
                        "-c",
                        "credential.interactive=never",
                    ])
                    .env("GIT_ASKPASS", &askpass)
                    .env("SSH_ASKPASS", &askpass);
            }
            command
                .args(args)
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .env_remove("GIT_COMMON_DIR")
                .env_remove("GIT_INDEX_FILE")
                .env_remove("GIT_OBJECT_DIRECTORY")
                .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
                .env_remove("GIT_NAMESPACE")
                .env_remove("GIT_CONFIG_COUNT")
                .env_remove("GIT_CONFIG_PARAMETERS")
                .env("GIT_TERMINAL_PROMPT", "0")
                .env("GCM_INTERACTIVE", "Never")
                .env("GCM_GUI_PROMPT", "false")
                .env(
                    "GIT_SSH_COMMAND",
                    "ssh -oBatchMode=yes -oConnectTimeout=15 -oStrictHostKeyChecking=yes",
                )
                .stdin(Stdio::null())
                .stdout(if args.first() == Some(&"ls-remote") {
                    Stdio::from(out)
                } else {
                    Stdio::null()
                })
                .stderr(Stdio::null());
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                command.process_group(0);
            }
            #[cfg(not(windows))]
            let mut child = command
                .spawn()
                .map_err(|_| invalid("Git is unavailable; install git to sync your notes."))?;
            // D14: the whole transport tree runs in a kill-on-close job.
            #[cfg(windows)]
            let (mut child, job) = wi_sys::process::spawn_in_job(&mut command)
                .map_err(|_| invalid("Git is unavailable; install git to sync your notes."))?;
            let start = Instant::now();
            let status = loop {
                if let Some(status) = child
                    .try_wait()
                    .map_err(|_| invalid("Sync could not finish; it will retry."))?
                {
                    break status;
                }
                if start.elapsed() >= transport_timeout() {
                    #[cfg(windows)]
                    {
                        let _ = job.terminate(1);
                    }
                    #[cfg(unix)]
                    {
                        let _ = rustix::process::kill_process_group(
                            rustix::process::Pid::from_child(&child),
                            rustix::process::Signal::KILL,
                        );
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(invalid(
                        "Sync timed out; your notes are saved and it will retry.",
                    ));
                }
                std::thread::sleep(Duration::from_millis(25));
            };
            // The leader exited: end any descendant (ssh, credential
            // helpers) before reading the spooled output.
            #[cfg(windows)]
            drop(job);
            let bytes = std::fs::read(&out_path).map_err(|e| StoreError::io(&out_path, e))?;
            Ok((status.success(), bytes, status.code().unwrap_or(-1)))
        })();
        let _ = std::fs::remove_file(out_path);
        result
    }
}

// An unborn local bare remote has no advertised HEAD oid. Retain its
// symbolic branch so a subsequent ordinary clone checks out the notes.
fn empty_remote_branch(config: &Config) -> String {
    let local = config.url.strip_prefix("file://").unwrap_or(&config.url);
    let root = Path::new(local);
    if root.is_dir() {
        for head in [root.join("HEAD"), root.join(".git/HEAD")] {
            if let Ok(text) = std::fs::read_to_string(head)
                && let Some(branch) = text.trim().strip_prefix("ref: ")
                && branch.starts_with("refs/heads/")
                && !branch.contains(':')
                && !branch.chars().any(char::is_control)
            {
                return branch.into();
            }
        }
    }
    format!("refs/heads/{}", config.branch)
}

fn transport_timeout() -> Duration {
    if cfg!(feature = "fault-injection")
        && let Some(ms) = std::env::var("WI_SYNC_TIMEOUT_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
    {
        return Duration::from_millis(ms.clamp(1, 60_000));
    }
    TIMEOUT
}
