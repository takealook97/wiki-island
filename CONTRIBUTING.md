# Contributing

wiki-island is a Rust workspace of twelve crates; the [design](docs/DESIGN.md) has the crate map. Read the [repository contract](AGENTS.md) first.

## Setup and checks

From the repository root:

```sh
rustup toolchain install 1.99 --component clippy --component rustfmt
export PATH="$HOME/.cargo/bin:$PATH"      # non-login shells and background jobs may lack it
cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
cargo run --bin wi -- --version
cargo run --bin wi -- init /tmp/wi-demo && cargo run --bin wi -- --vault /tmp/wi-demo write a.md --content 'hello'
```

The first line is the mechanical gate and the bar for every commit. `rust-toolchain.toml` selects the toolchain; dependency versions are in `Cargo.lock`. macOS arm64 (APFS) is the primary platform; Windows x86_64 (NTFS) runs on GitHub Actions ([VALIDATION](docs/VALIDATION.md#platform)).

By default, when `WI_CACHE_DIR` is not already set, cargo points it at `target/test-cache` (`.cargo/config.toml`), so tests keep their index caches there. Tests that open an index use a temporary cache (`WI_CACHE_DIR` or `OpenOptions::index_path`) and a temporary `HOME` (with `USERPROFILE`, `APPDATA` and `LOCALAPPDATA` on Windows), never the real ones. Crash tests set `WI_FAULT` on a child `wi` process only. Subprocess tests that need a fixed clock set `WI_NOW`. Tests never touch real host configs or the real `~/Library/LaunchAgents`.

### Linux container

```sh
docker run --rm -e RUSTUP_TOOLCHAIN=1.99.1 \
  -v "$PWD":/src:ro -v /tmp/wi-linux-target:/target rust:1.99-bookworm sh -ec '
  mkdir /work
  tar -C /src --exclude=./target --exclude=./.git -cf - . | tar -C /work -xf -
  cd /work
  rustup component add rustfmt clippy
  export CARGO_TARGET_DIR=/target
  cargo fmt --all --check
  cargo clippy --workspace --all-targets -- -D warnings
  cargo test --workspace'
```

### Windows

Windows code lives under `#[cfg(windows)]`; Unix code and tests stay as they are. On a Mac or Linux machine with mingw-w64 and the `x86_64-pc-windows-gnu` target, check that everything compiles before pushing:

```sh
cargo clippy --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings
cargo build --tests --workspace --target x86_64-pc-windows-gnu
```

Clippy alone does not evaluate `const` assertions; the test build does. This does not run any test. Runtime tests run on GitHub Actions `windows-latest` (and Ubuntu and macOS) through `.github/workflows/ci.yml`.

### Installer

`sh scripts/tests/install_test.sh` runs `scripts/install.sh` against a local server and a temporary `HOME`; run it with `shellcheck scripts/install.sh scripts/tests/*.sh` after any change to `scripts/`. `.github/workflows/install.yml` does both on Ubuntu and macOS. The cases are in [VALIDATION](docs/VALIDATION.md#installer-and-release).

`scripts/install.ps1` and its test `scripts/tests/install_test.ps1` run only on Windows, so a Mac or Linux machine cannot execute them. The `install-script-windows` job in `.github/workflows/install.yml` lints both with PSScriptAnalyzer, runs the test under Windows PowerShell 5.1 and PowerShell 7, and installs the latest published release with the checked-out `install.ps1`. The test uses `scripts/tests/release_server.py` and compiles fake programs with the .NET Framework `csc.exe`, so it needs a Windows runner. The registry `Path` is saved first and restored in a `finally` block, so run it only on a machine where that is acceptable. The installer's behavior is in [OPERATIONS](docs/OPERATIONS.md#windows-installer).

### Policy checks

CI runs three checks in the `policy` job of `.github/workflows/ci.yml`. They are not part of the local gate above; run them after changing a dependency or a manifest:

```sh
cargo install --locked cargo-deny      # once; CI uses cargo-deny 0.20.2
cargo deny check licenses              # every license in Cargo.lock is allowed by deny.toml
sh scripts/check-offline-tree.sh       # the wi-mcp, wi-store, wi-index and local-edition trees hold no network client
sh scripts/check-docs.sh               # documentation links and anchors resolve; tests named in docs/VALIDATION.md exist
```

The docs check needs only `sh`, `grep`, `sed`, `awk` and `find`; run it after editing or renaming a document, a heading or a test. It prints one `file:line: message` per failure. How `docs/VALIDATION.md` cites tests is described at the top of the script. `sh scripts/tests/check_docs_test.sh` and `sh scripts/tests/check_offline_tree_test.sh` test the two scripts, and CI runs them too.

The `local-edition` job tests the package built without its `network` feature; run it after touching sync, publishing or feature gates:

```sh
cargo clippy -p wiki-island --no-default-features --all-targets -- -D warnings
cargo test -p wiki-island --no-default-features --no-fail-fast
```

`deny.toml` configures only the licenses check. Add a license to its allow list only after judging that it is compatible with AGPL-3.0-only, and say why in a comment. The tree check needs only `cargo`. What each check proves and does not prove: [VALIDATION](docs/VALIDATION.md#dependency-checks).

### Releases

Pushing a tag that starts with `v` runs `.github/workflows/release.yml`. It builds `wi` and `wiki-island` for `aarch64-apple-darwin`, `x86_64-apple-darwin`, `aarch64-unknown-linux-gnu`, `x86_64-unknown-linux-gnu` and `x86_64-pc-windows-msvc`, writes `SHA256SUMS` and publishes a GitHub Release with generated notes. Running the workflow by hand (`workflow_dispatch`, optionally with a `ref`) builds the same archives as workflow artifacts and publishes nothing. Linux archives are built on Ubuntu 22.04, which sets the glibc floor ([OPERATIONS](docs/OPERATIONS.md#install-and-release)). Cut a release only from a commit whose CI is green.

### Benchmarks

Measurement is opt-in and macOS only. Scratch paths must be new and outside the repository. Methods and the regression gate are in [crates/wi-bench/README.md](crates/wi-bench/README.md); targets are in [docs/PERFORMANCE.md](docs/PERFORMANCE.md).

## Code rules

- Libraries forbid unsafe code, except `wi-sys`, which holds all Windows FFI; every unsafe block there has a `SAFETY` comment. Libraries use typed errors. No `unwrap()` or `expect()` outside tests.
- Keep `wi-note` pure. Every vault write goes through `wi-store`; every fsync through `wi_history::durable` (the workspace `clippy.toml` refuses `File::sync_all` and `sync_data`).
- Each crate declares its own dependencies. Add one only with a written reason in [DEPENDENCIES](docs/DEPENDENCIES.md): what it does, what it costs, the alternative.
- Never add a model call. Network requests belong only to remote sync and view publishing (`wi sync`, `wi publish` and their background threads) and the explicit `wi setup --github`, outside engine locks; never on capture, search, read or MCP paths.
- Test names describe behavior. Do not put phase, review or issue codes in names, comments or assertion messages.

## Where specs live

| Change to | Update |
| --- | --- |
| Behavior and scope | [DESIGN](docs/DESIGN.md) |
| Vault layout, frontmatter, config | [FORMAT](docs/FORMAT.md) |
| Lifecycle, gates, maintenance | [KNOWLEDGE](docs/KNOWLEDGE.md) |
| Write path, history, watcher, service | [OPERATIONS](docs/OPERATIONS.md) |
| MCP tools and results | [PROTOCOL](docs/PROTOCOL.md) |
| Trust and origin | [AUTHORITY](docs/AUTHORITY.md) |
| Host registration, skills export | [INTEGRATIONS](docs/INTEGRATIONS.md), [SKILLS](docs/SKILLS.md) |
| Tests and gates | [VALIDATION](docs/VALIDATION.md) |
| Targets | [PERFORMANCE](docs/PERFORMANCE.md) |

A change to the vault layout, frontmatter, lifecycle states, scope rules, protocol or index schema must update the matching spec in the same change, say whether existing vaults keep working and how an index rebuild behaves, add a validation entry, and preserve unknown frontmatter keys and Markdown syntax it does not understand. Lint and checks report findings and never rewrite a note.

## Proposing a change

1. Describe the problem, not only the solution.
2. Name which document changes.
3. Mark every claim as a decision, a proposal, an observed fact (with source) or unknown. A performance, size or quality number is a hypothesis until it names a corpus, a method, a machine and a measurement.
4. Keep changes small. One topic per change.

## Privacy

Never commit private documents, company or personal data, personal filesystem paths, tokens or secrets.

## Commits

Format: `{category}: {description}`, at most 72 characters, English.

Categories: `feat`, `fix`, `refactor`, `docs`, `test`, `chore`, `perf`, `ci`.

The description is imperative, lowercase and has no final period. Explain why in the body when it is not obvious. Example: `docs: add vault conflict scenarios`.

## License

wiki-island is licensed under the [GNU Affero General Public License v3.0 only](LICENSE). By submitting a contribution, you agree that it is licensed under the same terms and that you have the right to submit it. Do not add code copied from projects whose licenses are incompatible with AGPL-3.0. A new dependency must use an AGPL-3.0-compatible license, which CI checks with `cargo deny check licenses` ([policy checks](#policy-checks)); record it in docs/DEPENDENCIES.md as usual.
