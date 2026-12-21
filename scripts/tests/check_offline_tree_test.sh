#!/bin/sh
# Tests scripts/check-offline-tree.sh with a fake `cargo` first on PATH. The fake prints the
# dependency names in $FAKE_TREE_NAMES for `cargo tree --prefix none` and the lines in
# $FAKE_TREE_FEATURES for `cargo tree -e normal,features`; with --no-default-features (the
# local-edition pass) it prints $FAKE_EDITION_NAMES and $FAKE_EDITION_FEATURES when set. Every
# call's arguments are appended to $tmp/calls. The script must pass on a clean tree, fail when
# a network crate, or the `net` feature of tokio or mio, appears in either pass, and pass
# --no-default-features to both queries of the local-edition pass.
# Run from anywhere: sh scripts/tests/check_offline_tree_test.sh
set -eu

script="$(cd "$(dirname "$0")/.." && pwd)/check-offline-tree.sh"
tmp=$(mktemp -d "${TMPDIR:-/tmp}/wi-offline-test.XXXXXX")
trap 'rm -rf "$tmp"' EXIT HUP INT TERM

mkdir "$tmp/bin"
cat >"$tmp/bin/cargo" <<'SH'
#!/bin/sh
printf '%s\n' "$*" >>"$FAKE_CALLS"
case "$*" in
  *--no-default-features*features*) printf '%s\n' "${FAKE_EDITION_FEATURES-${FAKE_TREE_FEATURES:-}}" ;;
  *--no-default-features*) printf '%s\n' "${FAKE_EDITION_NAMES-${FAKE_TREE_NAMES:-}}" ;;
  *features*) printf '%s\n' "${FAKE_TREE_FEATURES:-}" ;;
  *) printf '%s\n' "${FAKE_TREE_NAMES:-}" ;;
esac
SH
chmod +x "$tmp/bin/cargo"

failed=0

# run_case NAME EXPECTED_STATUS NAMES FEATURES NEEDLE [EDITION_NAMES [EDITION_FEATURES]]
run_case() {
  name=$1
  want=$2
  : >"$tmp/calls"
  set +e
  (
    if [ $# -ge 6 ]; then export FAKE_EDITION_NAMES="$6"; fi
    if [ $# -ge 7 ]; then export FAKE_EDITION_FEATURES="$7"; fi
    PATH="$tmp/bin:$PATH" WI_OFFLINE_CHECK_CRATES=demo FAKE_TREE_NAMES=$3 FAKE_TREE_FEATURES=$4 \
      FAKE_CALLS="$tmp/calls" sh "$script" >"$tmp/out" 2>&1
  )
  got=$?
  set -e
  if [ "$got" = "$want" ] && { [ -z "$5" ] || grep -Fq -- "$5" "$tmp/out"; }; then
    echo "ok $name"
  else
    echo "FAIL $name: expected status $want containing '$5', got $got"
    cat "$tmp/out"
    failed=1
  fi
}

clean_names='demo v0.1.0
serde v1.0.0
mio v1.0.0'
clean_features='demo v0.1.0
mio v1.0.0
mio feature "default"
mio feature "os-poll"'

run_case "clean tree passes" 0 "$clean_names" "$clean_features" "ok demo"
run_case "network crate fails" 1 "$clean_names
reqwest v0.12.0" "$clean_features" "network crate 'reqwest'"
run_case "tls crate fails" 1 "$clean_names
rustls v0.23.0" "$clean_features" "network crate 'rustls'"
run_case "mio net feature fails" 1 "$clean_names" "$clean_features
mio feature \"net\"" "mio has its 'net' feature enabled"
run_case "tokio net feature fails" 1 "$clean_names" "tokio feature \"net\"" "tokio has its 'net' feature enabled"
run_case "local edition passes" 0 "$clean_names" "$clean_features" \
  "ok local-edition wiki-island x86_64-pc-windows-msvc"
run_case "local edition with an http client fails" 1 "$clean_names" "$clean_features" \
  "FAIL local-edition wiki-island" "$clean_names
ureq v3.0.0"
run_case "local edition with tokio net fails" 1 "$clean_names" "$clean_features" \
  "FAIL local-edition wiki-island x86_64-unknown-linux-gnu: tokio has its 'net' feature enabled" \
  "$clean_names" "$clean_features
tokio v1.0.0
tokio feature \"net\""

# Both queries of the local-edition pass carry --no-default-features, on every target.
run_case "local edition queries are recorded" 0 "$clean_names" "$clean_features" "ok demo"
edition_calls=$(grep -c -- "-p wiki-island" "$tmp/calls" || true)
edition_flagged=$(grep -- "-p wiki-island" "$tmp/calls" | grep -c -- "--no-default-features" || true)
edition_features=$(grep -- "-p wiki-island" "$tmp/calls" | grep -- "--no-default-features" |
  grep -c -- "normal,features" || true)
if [ "$edition_calls" -eq 6 ] && [ "$edition_flagged" -eq 6 ] && [ "$edition_features" -eq 3 ]; then
  echo "ok local edition passes --no-default-features to both queries"
else
  echo "FAIL local edition queries: $edition_calls call(s), $edition_flagged with --no-default-features, $edition_features feature queries"
  cat "$tmp/calls"
  failed=1
fi

exit "$failed"
