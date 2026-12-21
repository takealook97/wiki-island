//! Explicit remote setup and synchronization. No MCP path calls these.
use super::{Output, Session};
use anyhow::{Result, bail};
use clap::Subcommand;
use std::path::Path;
#[cfg(feature = "network")]
use std::process::{Command, Stdio};

#[derive(Subcommand)]
pub(crate) enum SyncCommand {
    /// Remember the address of an existing git remote.
    Setup {
        /// HTTPS, SSH or local git remote address.
        url: String,
    },
    /// Show connection and retry status without contacting the remote.
    Status,
}

pub(crate) fn run(vault: &Session, command: Option<SyncCommand>) -> Result<Output> {
    match command {
        Some(SyncCommand::Setup { url }) => {
            let status = vault.sync_setup(&url)?;
            Ok(Output {
                human: "Sync is connected; run wi sync to synchronize now.".into(),
                json: serde_json::to_value(status)?,
            })
        }
        Some(SyncCommand::Status) => {
            // The switch first: while it is on, no connection setting is
            // read, so a damaged one neither hides it nor shows stale state.
            if vault.local_only()? {
                let mut json = serde_json::json!({"local_only": true});
                let human = if wi_store::LOCAL_EDITION {
                    json["local_edition"] = serde_json::json!(true);
                    super::edition::LOCAL_EDITION_LINE
                } else {
                    "Local only: these notes stay on this device. Run wi setup --online to allow sync again."
                };
                return Ok(Output {
                    human: human.into(),
                    json,
                });
            }
            let status = vault.sync_status()?;
            let human = if !status.configured {
                "Sync is not connected; run wi sync setup <url>."
            } else if status.failures > 0 {
                "Notes are saved here; sync will retry automatically."
            } else {
                "Sync is connected."
            };
            let mut json = serde_json::to_value(status)?;
            json["local_only"] = serde_json::json!(false);
            Ok(Output {
                human: human.into(),
                json,
            })
        }
        None => {
            let report = match vault.sync() {
                Ok(report) => report,
                Err(error) => {
                    if !vault.local_only().unwrap_or(true)
                        && let Ok(status) = vault.sync_status()
                        && let Some(line) = status.health
                    {
                        eprintln!("{line}");
                    }
                    return Err(error.into());
                }
            };
            let human = format!(
                "Notes synchronized. {} changed, {} conflict copy(s), {} large file(s) excluded.",
                report.changed.len(),
                report.conflicts.len(),
                report.excluded.len()
            );
            Ok(Output {
                human,
                json: serde_json::to_value(report)?,
            })
        }
    }
}

/// The local edition has no `gh` code; `wi setup --github` refuses.
#[cfg(not(feature = "network"))]
pub(crate) fn github(_root: &Path) -> Result<String> {
    bail!(wi_store::LOCAL_EDITION_REFUSAL)
}

/// This function is reached only by an explicit `wi setup --github`.
/// Existing repositories are reused; no force push or history rewrite.
#[cfg(feature = "network")]
pub(crate) fn github(root: &Path) -> Result<String> {
    github_with(root, &gh)
}

#[cfg(feature = "network")]
fn gh(args: &[&str]) -> Option<std::process::Output> {
    let mut child = Command::new("gh")
        .args(args)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let start = std::time::Instant::now();
    loop {
        if child.try_wait().ok()?.is_some() {
            return child.wait_with_output().ok();
        }
        if start.elapsed() >= std::time::Duration::from_secs(60) {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

#[cfg(feature = "network")]
fn github_with(
    root: &Path,
    gh: &dyn Fn(&[&str]) -> Option<std::process::Output>,
) -> Result<String> {
    let vault = wi_store::Vault::open(root)?;
    // Checked before every `gh` start: local only may turn on while an
    // earlier call runs. The first start is refused as nothing was sent;
    // a later one stops a run that may already have created something.
    let started = std::cell::Cell::new(false);
    let run = |args: &[&str]| -> Result<Option<std::process::Output>> {
        if vault.local_only()? {
            if started.get() {
                bail!(wi_store::LOCAL_ONLY_INTERRUPTED);
            }
            bail!(wi_store::LOCAL_ONLY_REFUSAL);
        }
        started.set(true);
        Ok(gh(args))
    };
    if vault.storage_mode() != wi_store::StorageMode::Git {
        bail!("This folder uses file sync; remote git sync needs a git-mode notes folder.");
    }
    let fallback = "Connect an existing private repository with: wi sync setup <url>.";
    let Some(output) = run(&["api", "user", "--jq", ".login"])? else {
        return Ok(fallback.into());
    };
    if !output.status.success() {
        return Ok(fallback.into());
    }
    let login = String::from_utf8(output.stdout)?.trim().to_owned();
    if login.is_empty()
        || !login
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
    {
        bail!("Your account name could not be read; connect with wi sync setup <url>.");
    }
    let name = std::fs::canonicalize(root)
        .ok()
        .and_then(|root| super::setup_name::recorded(&root))
        .and_then(|naming| naming.name);
    let repo = repository(&login, name.as_deref());
    let Some(exists) = run(&["repo", "view", &repo, "--json", "isPrivate"])? else {
        return Ok(fallback.into());
    };
    if exists.status.success() {
        let value: serde_json::Value = serde_json::from_slice(&exists.stdout)?;
        if value["isPrivate"] != true {
            bail!(
                "The notes repository is public; connect a private remote with wi sync setup <url>."
            );
        }
    } else {
        let Some(created) = run(&["repo", "create", &repo, "--private"])? else {
            return Ok(fallback.into());
        };
        if !created.status.success() {
            return Ok(fallback.into());
        }
    }
    // A refusal here comes after a `gh` call ran, so the repository may
    // already exist at the service: "nothing was sent" would be false.
    match vault.sync_setup(&format!("https://github.com/{repo}.git")) {
        Err(wi_store::StoreError::Invalid(message))
            if message == wi_store::LOCAL_ONLY_REFUSAL && started.get() =>
        {
            bail!(wi_store::LOCAL_ONLY_INTERRUPTED)
        }
        other => other?,
    };
    Ok("Private remote sync is connected; background care will synchronize your notes.".into())
}

#[cfg(feature = "network")]
/// The hosting repository of a vault: `<login>/wiki-island-notes`, and
/// `<login>/wiki-island-notes-<name>` for a vault with a recorded name.
fn repository(login: &str, name: Option<&str>) -> String {
    match name {
        Some(name) => format!("{login}/wiki-island-notes-{name}"),
        None => format!("{login}/wiki-island-notes"),
    }
}

#[cfg(all(test, feature = "network"))]
mod tests {
    use super::*;
    #[test]
    fn named_vault_uses_its_own_repository() {
        assert_eq!(repository("owner", None), "owner/wiki-island-notes");
        assert_eq!(
            repository("owner", Some("work")),
            "owner/wiki-island-notes-work"
        );
    }
    #[cfg(unix)]
    use std::os::unix::process::ExitStatusExt;
    #[cfg(windows)]
    use std::os::windows::process::ExitStatusExt;
    fn output(ok: bool, text: &str) -> Option<std::process::Output> {
        Some(std::process::Output {
            status: std::process::ExitStatus::from_raw(if ok {
                0
            } else if cfg!(unix) {
                256
            } else {
                1
            }),
            stdout: text.as_bytes().to_vec(),
            stderr: vec![],
        })
    }
    fn fixture() -> (tempfile::TempDir, wi_store::Vault) {
        let temp = tempfile::tempdir().unwrap();
        let (vault, _) = wi_store::Vault::init_placed(
            temp.path().join("notes"),
            wi_store::OpenOptions {
                index_path: Some(temp.path().join("index.sqlite3")),
            },
            wi_store::Placement {
                storage: Some(wi_store::StorageMode::Git),
                data_root: Some(temp.path().join("data")),
            },
        )
        .unwrap();
        (temp, vault)
    }
    #[test]
    fn unavailable_auth_prints_one_connection_command_without_configuring_sync() {
        let (_temp, vault) = fixture();
        for reply in [None, output(false, "")] {
            let message = github_with(vault.root(), &|_| reply.clone()).unwrap();
            assert!(message.contains("wi sync setup <url>"));
            assert!(!vault.sync_status().unwrap().configured);
        }
    }
    #[test]
    fn no_gh_starts_after_the_switch_turns_on() {
        let (_temp, vault) = fixture();
        let calls = std::cell::RefCell::new(Vec::new());
        let error = github_with(vault.root(), &|args| {
            calls.borrow_mut().push(args.join(" "));
            // `wi setup --local` finishes while the account is looked up.
            vault.set_local_only(true).unwrap();
            output(true, "sample-owner\n")
        })
        .unwrap_err();
        assert_eq!(error.to_string(), wi_store::LOCAL_ONLY_INTERRUPTED);
        assert_eq!(*calls.borrow(), ["api user --jq .login"]);
        assert!(!vault.sync_status().unwrap().configured);
    }
    #[test]
    fn a_refusal_after_gh_ran_says_the_step_stopped() {
        let (_temp, vault) = fixture();
        let before = std::fs::read(vault.root().join(".git/wi/sync-config.json")).ok();
        let error = github_with(vault.root(), &|args| match args[0..2] {
            ["api", "user"] => output(true, "sample-owner\n"),
            // The last `gh` call: the switch is on before `sync_setup` runs.
            ["repo", "view"] => {
                vault.set_local_only(true).unwrap();
                output(true, "{\"isPrivate\":true}")
            }
            _ => panic!("unexpected command"),
        })
        .unwrap_err();
        assert_eq!(error.to_string(), wi_store::LOCAL_ONLY_INTERRUPTED);
        assert!(!vault.sync_status().unwrap().configured);
        let after = std::fs::read(vault.root().join(".git/wi/sync-config.json")).ok();
        assert_eq!(before, after);
    }
    #[test]
    fn private_repository_is_created_or_reused_and_public_is_refused() {
        for existing in [None, Some(true), Some(false)] {
            let (_temp, vault) = fixture();
            let calls = std::cell::RefCell::new(Vec::new());
            let result = github_with(vault.root(), &|args| {
                calls.borrow_mut().push(args.join(" "));
                match args[0..2] {
                    ["api", "user"] => output(true, "sample-owner\n"),
                    ["repo", "view"] => output(
                        existing.is_some(),
                        if existing == Some(true) {
                            "{\"isPrivate\":true}"
                        } else {
                            "{\"isPrivate\":false}"
                        },
                    ),
                    ["repo", "create"] => {
                        assert!(args.contains(&"--private"));
                        output(true, "")
                    }
                    _ => panic!("unexpected command"),
                }
            });
            assert_eq!(result.is_ok(), existing != Some(false));
            assert_eq!(
                vault.sync_status().unwrap().configured,
                existing != Some(false)
            );
            assert_eq!(
                calls
                    .borrow()
                    .iter()
                    .filter(|c| c.starts_with("repo create "))
                    .count(),
                usize::from(existing.is_none())
            );
        }
    }
}
