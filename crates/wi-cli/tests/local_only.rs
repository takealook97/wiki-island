//! The local only switch from the command line. Homes, data, caches and git
//! remotes are temporary; stand-in `git` and `gh` record any start.
#![cfg(feature = "network")]
#![cfg(unix)]
mod support;
use serde_json::Value;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const REFUSAL: &str = "These notes are set to stay on this device, so nothing was sent. Run wi setup --online to allow sync and publishing again.";
const INTERRUPTED: &str = "Local only was turned on while this was running, so it stopped. What was already sent stays where it is.";
const ON: &str =
    "Local only is on: these notes stay on this device, and sync and publishing are off.";
const OFF_EMPTY: &str =
    "Local only is off. Nothing is sent until you connect a remote or a published view.";
const OFF_CONNECTED: &str = "Local only is off; the connections saved earlier are in use again.";

struct Fixture {
    temp: tempfile::TempDir,
}
impl Fixture {
    fn new() -> Self {
        let f = Self {
            temp: tempfile::tempdir().unwrap(),
        };
        fs::create_dir_all(f.path("home")).unwrap();
        fs::create_dir_all(f.path("bin")).unwrap();
        fs::create_dir_all(f.path("stand-ins")).unwrap();
        fs::copy(env!("CARGO_BIN_EXE_wi"), f.path("bin/wi")).unwrap();
        // Service managers that only record state, as in setup_roundtrip.
        f.script(
            "bin/launchctl",
            "#!/bin/sh\ncase $1 in\nprint) test -f \"$HOME/loaded\";;\nbootstrap) touch \"$HOME/loaded\";;\nbootout) rm -f \"$HOME/loaded\";;\nesac\n",
        );
        f.script(
            "bin/systemctl",
            concat!(
                "#!/bin/sh\nshift\ncase $1 in\n",
                "show-environment) exit 0;;\n",
                "is-enabled) if test -f \"$HOME/enabled\"; then echo enabled; else echo disabled; exit 1; fi; exit 0;;\n",
                "is-active) if test -f \"$HOME/active\"; then echo active; else echo inactive; exit 3; fi; exit 0;;\n",
                "enable) touch \"$HOME/enabled\";;\n",
                "disable) rm -f \"$HOME/enabled\" \"$HOME/active\";;\n",
                "start|restart) touch \"$HOME/active\";;\n",
                "stop) rm -f \"$HOME/active\";;\n",
                "esac\nexit 0\n",
            ),
        );
        // Recording stand-ins, put first on PATH only where a test asks.
        for name in ["git", "gh"] {
            f.script(
                &format!("stand-ins/{name}"),
                &format!(
                    "#!/bin/sh\necho \"{name} $*\" >> \"{}\"\nexit 1\n",
                    f.path("started").display()
                ),
            );
        }
        f
    }
    fn script(&self, path: &str, text: &str) {
        let path = self.path(path);
        fs::write(&path, text).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fn path(&self, path: &str) -> PathBuf {
        self.temp.path().join(path)
    }
    fn command(&self, args: &[&str], stand_ins: bool) -> Command {
        let mut command = Command::new(self.path("bin/wi"));
        command
            .args(args)
            .env("HOME", self.path("home"))
            .env("USERPROFILE", self.path("home"))
            .env("APPDATA", self.path("home"))
            .env("LOCALAPPDATA", self.path("home"))
            .env("CODEX_HOME", self.path("home/.codex"))
            .env("WI_VAULT", self.path("vault"))
            .env("WI_DATA_DIR", self.path("data"))
            .env("WI_CACHE_DIR", self.path("cache"))
            .env("WI_LAUNCHCTL", self.path("bin/launchctl"))
            .env("WI_SYSTEMCTL", self.path("bin/systemctl"))
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("WI_FAULT");
        if stand_ins {
            let path = std::env::var_os("PATH").unwrap_or_default();
            let mut dirs = vec![self.path("stand-ins")];
            dirs.extend(std::env::split_paths(&path));
            command.env("PATH", std::env::join_paths(dirs).unwrap());
        }
        command
    }
    fn run(&self, args: &[&str]) -> Output {
        support::output(&mut self.command(args, false))
    }
    fn run_recorded(&self, args: &[&str]) -> Output {
        support::output(&mut self.command(args, true))
    }
    fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    }
    fn json(&self, args: &[&str]) -> Value {
        let mut args = args.to_vec();
        args.push("--json");
        serde_json::from_str(&self.ok(&args)).unwrap()
    }
    fn refused(&self, out: &Output) {
        assert!(!out.status.success(), "{out:?}");
        let text = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            text.trim_end(),
            format!("error: {REFUSAL}"),
            "one plain sentence"
        );
        assert!(!self.path("started").exists(), "a process was started");
    }
    /// Every `network.json` under the data root and the notes folder.
    fn network_file(&self) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let mut stack = vec![self.path("data"), self.path("vault")];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.file_name().is_some_and(|n| n == "network.json") {
                    found.push(path);
                }
            }
        }
        found
    }
    fn connect_remote(&self) -> PathBuf {
        let remote = self.path("remote.git");
        git(
            self.temp.path(),
            &[
                "init",
                "--bare",
                "--initial-branch=main",
                remote.to_str().unwrap(),
            ],
        );
        self.ok(&["sync", "setup", remote.to_str().unwrap()]);
        self.ok(&["write", "base.md", "--content", "base\n"]);
        self.ok(&["sync"]);
        remote
    }
    fn sync_config(&self) -> PathBuf {
        self.path("vault/.git/wi/sync-config.json")
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn setup_local_records_the_switch() {
    let f = Fixture::new();
    let text = f.ok(&["setup", "--local"]);
    assert!(text.contains(ON), "{text}");
    let files = f.network_file();
    assert_eq!(files, [f.path("vault/.git/wi/network.json")]);
    assert_eq!(
        fs::read_to_string(&files[0]).unwrap(),
        r#"{"version":1,"local_only":true}"#
    );
    assert_eq!(f.json(&["setup"])["local_only"], true);
}

#[test]
fn plain_setup_keeps_local_only_on() {
    let f = Fixture::new();
    f.ok(&["setup", "--local"]);
    let text = f.ok(&["setup"]);
    assert!(text.contains(ON), "{text}");
    assert_eq!(f.json(&["sync", "status"])["local_only"], true);
}

#[test]
fn uninstall_then_setup_keeps_local_only_on() {
    let f = Fixture::new();
    f.ok(&["setup", "--local"]);
    f.ok(&["uninstall"]);
    assert_eq!(f.network_file(), [f.path("vault/.git/wi/network.json")]);
    let text = f.ok(&["setup"]);
    assert!(text.contains(ON), "{text}");
}

#[test]
fn setup_online_turns_it_off() {
    let f = Fixture::new();
    f.ok(&["setup", "--local"]);
    let text = f.ok(&["setup", "--online"]);
    assert!(text.contains(OFF_EMPTY), "{text}");
    assert!(!text.contains(ON), "{text}");
    assert_eq!(f.json(&["sync", "status"])["local_only"], false);
    f.connect_remote();
    f.ok(&["setup", "--local"]);
    let text = f.ok(&["setup", "--online"]);
    assert!(text.contains(OFF_CONNECTED), "{text}");
    assert_eq!(f.json(&["setup", "--online"])["local_only"], false);
}

#[test]
fn local_conflicts_with_github_and_online() {
    for flags in [["--local", "--github"], ["--local", "--online"]] {
        let f = Fixture::new();
        let out = f.run_recorded(&["setup", flags[0], flags[1]]);
        assert!(!out.status.success(), "{out:?}");
        assert!(!f.path("vault").exists(), "setup ran");
        assert!(f.network_file().is_empty());
        assert!(!f.path("started").exists());
    }
}

#[test]
fn setup_github_is_refused_while_local_only() {
    let f = Fixture::new();
    f.ok(&["setup", "--local"]);
    f.refused(&f.run_recorded(&["setup", "--github"]));
}

#[test]
fn sync_is_refused_and_starts_no_git() {
    let f = Fixture::new();
    f.ok(&["setup"]);
    let remote = f.connect_remote();
    let refs = git(&remote, &["for-each-ref"]);
    f.ok(&["write", "pending.md", "--content", "pending\n"]);
    f.ok(&["setup", "--local"]);
    f.refused(&f.run_recorded(&["sync"]));
    assert_eq!(git(&remote, &["for-each-ref"]), refs);
}

#[test]
fn sync_setup_is_refused_and_keeps_settings() {
    let f = Fixture::new();
    f.ok(&["setup"]);
    f.connect_remote();
    let saved = fs::read(f.sync_config()).unwrap();
    f.ok(&["setup", "--local"]);
    f.refused(&f.run_recorded(&["sync", "setup", "https://example.invalid/other.git"]));
    assert_eq!(fs::read(f.sync_config()).unwrap(), saved);
}

#[test]
fn sync_status_reports_local_only() {
    let f = Fixture::new();
    f.ok(&["setup", "--local"]);
    let text = f.ok(&["sync", "status"]);
    assert!(
        text.contains(
            "Local only: these notes stay on this device. Run wi setup --online to allow sync again."
        ),
        "{text}"
    );
    assert_eq!(f.json(&["sync", "status"])["local_only"], true);
}

#[test]
fn sync_resumes_after_online() {
    let f = Fixture::new();
    f.ok(&["setup"]);
    let remote = f.connect_remote();
    f.ok(&["setup", "--local"]);
    f.ok(&["write", "later.md", "--content", "later\n"]);
    let refs = git(&remote, &["for-each-ref"]);
    f.ok(&["setup", "--online"]);
    f.ok(&["sync"]);
    assert_ne!(git(&remote, &["for-each-ref"]), refs);
}

/// The Notion settings in this device's state folder for the one vault.
fn notion_config(f: &Fixture) -> PathBuf {
    let config = fs::read_to_string(f.path("vault/.wiki-island/config.toml")).unwrap();
    let id = config
        .lines()
        .find_map(|line| line.strip_prefix("vault_id = "))
        .unwrap()
        .trim_matches('"');
    f.path("data/vaults").join(id).join("notion/config.json")
}

#[test]
fn publish_is_refused_and_sends_no_request() {
    let f = Fixture::new();
    f.ok(&["setup", "--local"]);
    let config = notion_config(&f);
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    let saved = br#"{"version":1,"parent_page_id":"0123456789abcdef0123456789abcdef"}"#;
    fs::write(&config, saved).unwrap();
    // A refusal before the token is read: no keychain and no request.
    f.refused(&f.run_recorded(&["publish", "notion"]));
    assert_eq!(fs::read(&config).unwrap(), saved);
}

#[test]
fn publish_setup_is_refused_before_reading_a_token() {
    let f = Fixture::new();
    f.ok(&["setup", "--local"]);
    // Standard input is closed: reading a token would fail with another sentence.
    f.refused(&f.run_recorded(&[
        "publish",
        "notion",
        "setup",
        "--parent",
        "0123456789abcdef0123456789abcdef",
    ]));
    assert!(!notion_config(&f).exists());
}

#[test]
fn publish_status_reports_local_only() {
    let f = Fixture::new();
    f.ok(&["setup", "--local"]);
    let text = f.ok(&["publish", "notion", "status"]);
    assert!(
        text.contains("Local only: these notes stay on this device. Run wi setup --online to allow publishing again."),
        "{text}"
    );
    assert_eq!(f.json(&["publish", "notion", "status"])["local_only"], true);
}

#[test]
fn doctor_shows_the_network_line_in_each_state() {
    let f = Fixture::new();
    f.ok(&["setup"]);
    let text = f.ok(&["doctor"]);
    assert!(
        text.contains("[ok] network: Nothing is connected; notes stay on this device."),
        "{text}"
    );
    assert_eq!(f.json(&["doctor"])["local_only"], false);
    f.connect_remote();
    assert!(
        f.ok(&["doctor"])
            .contains("[ok] network: Sync is connected.")
    );
    f.ok(&["setup", "--online"]);
    let config = notion_config(&f);
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(
        &config,
        br#"{"version":1,"parent_page_id":"0123456789abcdef0123456789abcdef"}"#,
    )
    .unwrap();
    assert!(
        f.ok(&["doctor"])
            .contains("[ok] network: Sync and Notion publishing are connected.")
    );
    fs::remove_file(f.sync_config()).unwrap();
    assert!(
        f.ok(&["doctor"])
            .contains("[ok] network: Notion publishing is connected.")
    );
    f.ok(&["setup", "--local"]);
    let text = f.ok(&["doctor"]);
    assert!(
        text.contains("[ok] network: Local only: nothing leaves this device."),
        "{text}"
    );
    assert_eq!(f.json(&["doctor"])["local_only"], true);
}

/// A stand-in `git` that turns local only on during its first start and
/// then runs the real `git`, so the attempt could otherwise continue.
fn flipping_git(f: &Fixture) {
    let real = String::from_utf8(
        Command::new("sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    f.script(
        "stand-ins/git",
        &format!(
            concat!(
                "#!/bin/sh\necho \"git $*\" >> \"{started}\"\n",
                "if test ! -e \"{flag}\"; then touch \"{flag}\"\n",
                "printf '{{\"version\":1,\"local_only\":true}}' > \"{record}\"\nfi\n",
                "exec \"{real}\" \"$@\"\n",
            ),
            started = f.path("started").display(),
            flag = f.path("flipped").display(),
            record = f.path("vault/.git/wi/network.json").display(),
            real = real.trim(),
        ),
    );
}

#[test]
fn a_sync_attempt_starts_no_git_after_the_switch_turns_on() {
    let f = Fixture::new();
    f.ok(&["setup"]);
    let remote = f.connect_remote();
    f.ok(&["write", "pending.md", "--content", "pending\n"]);
    let refs = git(&remote, &["for-each-ref"]);
    let state = fs::read(f.path("vault/.git/wi/sync-state.json")).unwrap();
    flipping_git(&f);
    let out = f.run_recorded(&["sync"]);
    assert!(!out.status.success(), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stderr).trim_end(),
        format!("error: {INTERRUPTED}")
    );
    let started = fs::read_to_string(f.path("started")).unwrap();
    assert_eq!(started.lines().count(), 1, "{started}");
    assert!(started.starts_with("git "), "{started}");
    assert!(started.contains(" ls-remote "), "{started}");
    assert_eq!(git(&remote, &["for-each-ref"]), refs);
    // The refusal is not a transport failure: no retry state was recorded.
    assert_eq!(
        fs::read(f.path("vault/.git/wi/sync-state.json")).unwrap(),
        state
    );
}

/// Service managers like the fixture's, except that `start` runs `hook`
/// first and exits with `code`.
fn service_stand_ins(f: &Fixture, hook: &str, code: u8) {
    f.script(
        "bin/launchctl",
        &format!(
            "#!/bin/sh\ncase $1 in\nprint) test -f \"$HOME/loaded\";;\nbootstrap) {hook}\ntouch \"$HOME/loaded\"; exit {code};;\nbootout) rm -f \"$HOME/loaded\";;\nesac\n"
        ),
    );
    f.script(
        "bin/systemctl",
        &format!(
            concat!(
                "#!/bin/sh\nshift\ncase $1 in\n",
                "show-environment) exit 0;;\n",
                "is-enabled) if test -f \"$HOME/enabled\"; then echo enabled; else echo disabled; exit 1; fi; exit 0;;\n",
                "is-active) if test -f \"$HOME/active\"; then echo active; else echo inactive; exit 3; fi; exit 0;;\n",
                "enable) touch \"$HOME/enabled\";;\n",
                "disable) rm -f \"$HOME/enabled\" \"$HOME/active\";;\n",
                "start|restart) {hook}\ntouch \"$HOME/active\"; exit {code};;\n",
                "stop) rm -f \"$HOME/active\";;\n",
                "esac\nexit 0\n",
            ),
            hook = hook,
            code = code,
        ),
    );
}

/// Stop the recorded service so the next setup starts it again.
fn stop_service(f: &Fixture) {
    for flag in ["loaded", "active", "enabled"] {
        let _ = fs::remove_file(f.path("home").join(flag));
    }
}

#[test]
fn setup_local_records_before_the_service_starts() {
    let f = Fixture::new();
    f.ok(&["setup"]);
    f.connect_remote();
    stop_service(&f);
    let record = f.path("vault/.git/wi/network.json");
    let seen = f.path("seen-at-start");
    service_stand_ins(
        &f,
        &format!(
            "cat \"{}\" > \"{seen}\" 2>/dev/null || echo absent > \"{seen}\"",
            record.display(),
            seen = seen.display(),
        ),
        0,
    );
    f.ok(&["setup", "--local"]);
    assert_eq!(
        fs::read_to_string(&seen).unwrap(),
        r#"{"version":1,"local_only":true}"#,
        "the service started before local only was recorded"
    );
}

#[test]
fn setup_local_stays_on_when_a_later_step_fails() {
    let f = Fixture::new();
    f.ok(&["setup"]);
    f.connect_remote();
    stop_service(&f);
    service_stand_ins(&f, ":", 1);
    let out = f.run(&["setup", "--local"]);
    assert!(!out.status.success(), "{out:?}");
    assert_eq!(
        fs::read_to_string(f.path("vault/.git/wi/network.json")).unwrap(),
        r#"{"version":1,"local_only":true}"#
    );
    f.refused(&f.run_recorded(&["sync"]));
}

#[test]
fn status_reports_local_only_over_damaged_settings() {
    let f = Fixture::new();
    f.ok(&["setup"]);
    f.connect_remote();
    f.ok(&["setup", "--local"]);
    fs::write(f.sync_config(), b"{{{ not json").unwrap();
    let config = notion_config(&f);
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(&config, b"{{{ not json").unwrap();
    for (args, line) in [
        (
            &["sync", "status"][..],
            "Local only: these notes stay on this device. Run wi setup --online to allow sync again.",
        ),
        (
            &["publish", "notion", "status"],
            "Local only: these notes stay on this device. Run wi setup --online to allow publishing again.",
        ),
    ] {
        assert_eq!(f.ok(args).trim_end(), line, "{args:?}");
        assert_eq!(f.json(args)["local_only"], true, "{args:?}");
    }
}

#[test]
fn setup_online_repairs_a_directory_record() {
    let f = Fixture::new();
    f.ok(&["setup"]);
    let record = f.path("vault/.git/wi/network.json");
    fs::create_dir_all(&record).unwrap();
    assert_eq!(f.json(&["sync", "status"])["local_only"], true);
    f.ok(&["setup", "--online"]);
    assert!(fs::symlink_metadata(&record).unwrap().is_file());
    assert_eq!(f.json(&["sync", "status"])["local_only"], false);
}

#[test]
fn setup_local_keeps_a_directory_record_on() {
    let f = Fixture::new();
    f.ok(&["setup"]);
    let record = f.path("vault/.git/wi/network.json");
    fs::create_dir_all(&record).unwrap();
    f.ok(&["setup", "--local"]);
    assert!(fs::symlink_metadata(&record).unwrap().is_dir());
    assert_eq!(f.json(&["sync", "status"])["local_only"], true);
}

/// The keys of a JSON object, sorted.
fn keys(value: &Value) -> Vec<String> {
    let mut keys: Vec<String> = value.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    keys
}

#[test]
fn status_and_doctor_read_no_connection_setting_while_local_only() {
    let f = Fixture::new();
    f.ok(&["setup"]);
    f.connect_remote();
    let config = notion_config(&f);
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(
        &config,
        br#"{"version":1,"parent_page_id":"0123456789abcdef0123456789abcdef"}"#,
    )
    .unwrap();
    f.ok(&["setup", "--local"]);
    let doctor_code = f.run(&["doctor", "--json"]).status.code();
    let damaged = [
        f.sync_config(),
        f.path("vault/.git/wi/sync-state.json"),
        config.clone(),
        config.with_file_name("map.json"),
    ];
    for file in &damaged {
        let saved = fs::read(file).ok();
        fs::write(file, b"{{{ not json").unwrap();
        for args in [&["sync", "status"][..], &["publish", "notion", "status"]] {
            let value = f.json(args);
            // `warnings` is the envelope every notes-folder command adds.
            assert_eq!(
                keys(&value),
                ["local_only", "warnings"],
                "{args:?} {file:?}: {value}"
            );
            assert_eq!(value["local_only"], true);
        }
        let out = f.run(&["doctor", "--json"]);
        assert_eq!(out.status.code(), doctor_code, "{file:?}: {out:?}");
        let value: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(value["local_only"], true, "{file:?}");
        match saved {
            Some(bytes) => fs::write(file, bytes).unwrap(),
            None => fs::remove_file(file).unwrap(),
        }
    }
}

/// Service managers that record every start in `service-calls`.
fn recording_service(f: &Fixture) {
    let calls = f.path("service-calls");
    for name in ["launchctl", "systemctl"] {
        f.script(
            &format!("bin/{name}"),
            &format!(
                "#!/bin/sh\necho \"{name} $*\" >> \"{}\"\nexit 0\n",
                calls.display()
            ),
        );
    }
}

/// Every file under `dir`, recursively.
fn files(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                found.push(path);
            }
        }
    }
    found
}

#[test]
fn setup_github_refuses_before_any_setup_step() {
    let f = Fixture::new();
    f.ok(&["setup", "--local"]);
    // A fresh home: any agent configuration or skill file setup writes
    // would appear here.
    fs::remove_dir_all(f.path("home")).unwrap();
    fs::create_dir_all(f.path("home")).unwrap();
    recording_service(&f);
    f.refused(&f.run_recorded(&["setup", "--github"]));
    assert!(!f.path("service-calls").exists(), "a service command ran");
    assert_eq!(files(&f.path("home")), Vec::<PathBuf>::new());
}

#[test]
fn setup_github_on_a_fresh_folder_goes_through_setup() {
    let f = Fixture::new();
    let out = f.run_recorded(&["setup", "--github"]);
    assert!(out.status.success(), "{out:?}");
    assert!(f.path("vault/.wiki-island/config.toml").exists());
    let started = fs::read_to_string(f.path("started")).unwrap();
    assert!(started.contains("gh api user"), "{started}");
}
