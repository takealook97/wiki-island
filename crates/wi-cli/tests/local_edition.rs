//! The local edition: the package built without the `network` feature.
//! Homes, data and caches are temporary; stand-in `git` and `gh` first on
//! `PATH` record any start.
#![cfg(not(feature = "network"))]
#![cfg(unix)]
mod support;
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

const REFUSAL: &str = "This is the local edition of wiki-island: notes stay on this device, and it cannot sync or publish. Install the standard edition to use those.";
const LINE: &str = "Local edition: notes stay on this device; this build cannot sync or publish.";
const DOCTOR: &str = "Local edition: this build cannot send notes anywhere.";

/// The six network commands of the local edition.
const NETWORK_COMMANDS: [&[&str]; 6] = [
    &["sync"],
    &["sync", "setup", "file:///nowhere/remote.git"],
    &["publish", "notion"],
    &[
        "publish",
        "notion",
        "setup",
        "--parent",
        "11111111111111111111111111111111",
    ],
    &["setup", "--github"],
    &["setup", "--online"],
];

struct Fixture {
    temp: tempfile::TempDir,
}
impl Fixture {
    fn new() -> Self {
        let f = Self {
            temp: tempfile::tempdir().unwrap(),
        };
        for dir in ["home", "bin", "stand-ins"] {
            fs::create_dir_all(f.path(dir)).unwrap();
        }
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
    fn setup(&self) -> String {
        self.ok(&["setup"])
    }
    fn started(&self) -> String {
        fs::read_to_string(self.path("started")).unwrap_or_default()
    }
    fn network_files(&self) -> usize {
        let mut found = 0;
        let mut stack = vec![self.path("data"), self.path("vault")];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.file_name().is_some_and(|n| n == "network.json") {
                    found += 1;
                }
            }
        }
        found
    }
}

#[test]
fn network_commands_refuse_with_the_edition_sentence() {
    let f = Fixture::new();
    f.setup();
    for args in NETWORK_COMMANDS {
        let out = f.run_recorded(args);
        assert!(!out.status.success(), "{args:?}: {out:?}");
        assert_eq!(
            String::from_utf8_lossy(&out.stderr).trim_end(),
            format!("error: {REFUSAL}"),
            "{args:?}: one plain sentence"
        );
    }
    assert_eq!(f.network_files(), 0, "the edition records no switch");
}

/// Every file and folder under the fixture, except the stand-in binaries.
fn tree(f: &Fixture) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![f.temp.path().to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            found.push(path.clone());
            if path.is_dir() {
                stack.push(path);
            }
        }
    }
    found.sort();
    found
}

#[test]
fn network_commands_refuse_first_without_a_usable_vault() {
    let f = Fixture::new();
    fs::create_dir_all(f.path("empty")).unwrap();
    for vault in [f.path("empty"), f.path("missing")] {
        let before = tree(&f);
        for args in NETWORK_COMMANDS {
            let mut full = vec!["--vault", vault.to_str().unwrap()];
            full.extend_from_slice(args);
            let out = f.run_recorded(&full);
            assert!(!out.status.success(), "{full:?}: {out:?}");
            assert_eq!(
                String::from_utf8_lossy(&out.stderr).trim_end(),
                format!("error: {REFUSAL}"),
                "{full:?}: one plain sentence"
            );
        }
        for args in [&["sync", "status"][..], &["publish", "notion", "status"]] {
            let mut full = vec!["--vault", vault.to_str().unwrap()];
            full.extend_from_slice(args);
            assert_eq!(f.ok(&full).trim_end(), LINE, "{full:?}");
            full.push("--json");
            let value: Value = serde_json::from_str(&f.ok(&full)).unwrap();
            assert_eq!(value["local_only"], true, "{full:?}: {value}");
            assert_eq!(value["local_edition"], true, "{full:?}: {value}");
        }
        assert_eq!(tree(&f), before, "a refused command created something");
    }
    assert_eq!(f.started(), "", "a git or gh process was started");
}

#[test]
fn setup_online_and_github_create_nothing() {
    let f = Fixture::new();
    let before = tree(&f);
    for args in [&["setup", "--online"][..], &["setup", "--github"]] {
        let out = f.run_recorded(args);
        assert!(!out.status.success(), "{args:?}: {out:?}");
        assert_eq!(
            String::from_utf8_lossy(&out.stderr).trim_end(),
            format!("error: {REFUSAL}"),
            "{args:?}"
        );
    }
    assert_eq!(tree(&f), before, "setup ran before the refusal");
    assert!(!f.path("vault").exists());
}

#[test]
fn no_git_or_gh_process_is_started() {
    let f = Fixture::new();
    f.setup();
    // A remote recorded by hand, as a standard edition would have left it.
    let config = f.path("vault/.git/wi/sync-config.json");
    fs::write(
        &config,
        br#"{"url":"file:///nowhere/remote.git","branch":"main"}"#,
    )
    .unwrap();
    for args in NETWORK_COMMANDS {
        f.run_recorded(args);
    }
    let watch = f.run_recorded(&["watch", "--duration", "3"]);
    assert!(watch.status.success(), "{watch:?}");
    assert_eq!(f.started(), "", "a git or gh process was started");
    assert_eq!(
        fs::read(&config).unwrap(),
        br#"{"url":"file:///nowhere/remote.git","branch":"main"}"#
    );
}

#[test]
fn status_doctor_and_version_identify_the_edition() {
    let f = Fixture::new();
    f.setup();
    let version = f.ok(&["--version"]);
    assert_eq!(
        version.trim_end(),
        format!("wi {} (local edition)", env!("CARGO_PKG_VERSION"))
    );
    for args in [&["sync", "status"][..], &["publish", "notion", "status"]] {
        assert_eq!(f.ok(args).trim_end(), LINE, "{args:?}");
        let value = f.json(args);
        assert_eq!(value["local_only"], true, "{args:?}: {value}");
        assert_eq!(value["local_edition"], true, "{args:?}: {value}");
        let mut keys: Vec<&String> = value.as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(keys, ["local_edition", "local_only"], "{args:?}: {value}");
    }
    let doctor = f.ok(&["doctor"]);
    assert!(
        doctor.contains(&format!("[ok] network: {DOCTOR}")),
        "{doctor}"
    );
    let value = f.json(&["doctor"]);
    assert_eq!(value["local_only"], true, "{value}");
    assert_eq!(value["local_edition"], true, "{value}");
    assert!(f.started().is_empty());
}

#[test]
fn setup_reports_the_edition() {
    let f = Fixture::new();
    for args in [&["setup"][..], &["setup", "--local"]] {
        let text = f.ok(args);
        assert_eq!(
            text.trim_end().lines().last(),
            Some(LINE),
            "{args:?}: {text}"
        );
        assert!(!text.contains("Local only is on"), "{text}");
        let value = f.json(args);
        assert_eq!(value["local_only"], true, "{value}");
        assert_eq!(value["local_edition"], true, "{value}");
    }
    assert_eq!(f.network_files(), 0, "the edition records no switch");
}

#[test]
fn capture_search_and_read_work() {
    let f = Fixture::new();
    f.setup();
    f.ok(&["write", "kept.md", "--content", "an edition word\n"]);
    let found = f.json(&["search", "edition"]);
    assert_eq!(found["hits"][0]["rel_path"], "kept.md", "{found}");
    let read = f.ok(&["read", "kept.md"]);
    assert!(read.contains("an edition word"), "{read}");
    let doctor = f.json(&["doctor"]);
    assert_ne!(doctor["ok"], false, "{doctor}");
}

#[test]
fn mcp_round_trip_works() {
    let f = Fixture::new();
    f.setup();
    let mut child = f
        .command(&["mcp"], true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let (tx, messages) = std::sync::mpsc::channel::<Value>();
    let output = child.stdout.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(output).lines() {
            let Ok(line) = line else { break };
            if tx.send(serde_json::from_str(&line).unwrap()).is_err() {
                break;
            }
        }
    });
    let mut request = |id: u64, method: &str, params: Value| -> Value {
        let message = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        writeln!(input, "{message}").unwrap();
        input.flush().unwrap();
        loop {
            let v = messages.recv_timeout(Duration::from_secs(30)).unwrap();
            if v["id"] == id {
                assert!(v.get("error").is_none(), "{v}");
                return v["result"].clone();
            }
        }
    };
    let init = request(
        1,
        "initialize",
        json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}),
    );
    assert_eq!(init["protocolVersion"], "2025-11-25");
    let written = request(
        2,
        "tools/call",
        json!({"name":"wi_write","arguments":{"identifier":"m.md","content":"---\ntitle: Edition\n---\nLocal edition evidence.","operation_id":"edition-create"}}),
    );
    assert_eq!(written["isError"], false, "{written}");
    let read = request(
        3,
        "tools/call",
        json!({"name":"wi_read","arguments":{"identifier":"m.md"}}),
    );
    assert_eq!(read["isError"], false, "{read}");
    assert!(
        read.to_string().contains("Local edition evidence."),
        "{read}"
    );
    drop(request);
    let _ = child.kill();
    let _ = child.wait();
    assert!(f.started().is_empty(), "{}", f.started());
}

/// The longest the watcher may run before the test kills it and fails.
const WATCH_DEADLINE: Duration = Duration::from_secs(30);

#[test]
fn watch_ingests_a_dropped_note() {
    let f = Fixture::new();
    f.setup();
    let mut watch = f.command(&["watch", "--duration", "3"], true);
    let mut child = support::spawn(watch.stdout(Stdio::null()).stderr(Stdio::null()));
    std::thread::sleep(Duration::from_millis(1000));
    fs::write(f.path("vault/dropped.md"), "a dropped watcher word\n").unwrap();
    let deadline = std::time::Instant::now() + WATCH_DEADLINE;
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the watcher did not exit within {WATCH_DEADLINE:?}");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(status.success(), "{status:?}");
    // Read with plain git before any other wi command: a later session
    // ingests by itself, so only this shows the watcher recorded the note.
    let log = Command::new("git")
        .arg("-C")
        .arg(f.path("vault"))
        .args(["log", "--oneline", "--", "dropped.md"])
        .output()
        .unwrap();
    assert!(log.status.success(), "{log:?}");
    assert!(!log.stdout.is_empty(), "the watcher recorded no history");
    let found = f.json(&["search", "watcher"]);
    assert_eq!(found["hits"][0]["rel_path"], "dropped.md", "{found}");
    assert!(f.started().is_empty(), "{}", f.started());
}
