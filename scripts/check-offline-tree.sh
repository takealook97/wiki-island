#!/bin/sh
# Proves two things about normal (non-dev, non-build) dependency trees, on Linux, macOS and
# Windows, from any host:
# - the library crates on the capture, search and MCP path have no network client;
# - the local edition (the wiki-island package built with --no-default-features) has none
#   either, so that binary links no HTTP or TLS crate. Its lines are prefixed `local-edition`.
#
# It fails when a listed network, TLS or socket crate appears in a tree, or when tokio or mio
# has its `net` feature enabled. mio without `net` is the file watcher's event loop on Linux
# and is allowed. It proves nothing about runtime behavior of the whole binary.
#
# Run from anywhere: sh scripts/check-offline-tree.sh
# Tests only: WI_OFFLINE_CHECK_CRATES overrides the crates of the first pass (space
# separated), to show that the check fails on trees that do contain an HTTP client, such as
# wi-notion. The local-edition pass always inspects wiki-island.
set -eu

cd "$(dirname "$0")/.."

CRATES="${WI_OFFLINE_CHECK_CRATES:-wi-mcp wi-store wi-index}"
TARGETS="x86_64-unknown-linux-gnu aarch64-apple-darwin x86_64-pc-windows-msvc"
FORBIDDEN="reqwest ureq hyper hyper-util h2 rustls native-tls openssl openssl-sys schannel curl curl-sys socket2 tungstenite isahc attohttpc minreq webpki-roots"
# Crates that are allowed in a tree only while their `net` feature is off.
NET_FEATURE="tokio mio"

fail_count=0

# Runs cargo tree for one crate and target; the rest are cargo tree flags.
tree() {
  crate=$1
  target=$2
  shift 2
  cargo tree -p "$crate" "$@" --target "$target"
}

# Checks one crate on every target. LABEL prefixes the output; the rest are cargo tree flags.
check_crate() {
  label=$1
  crate=$2
  shift 2
  for target in $TARGETS; do
    bad=0
    names=$(tree "$crate" "$target" "$@" -e normal --prefix none) || {
      echo "error: cargo tree failed for $label$crate on $target" >&2
      exit 2
    }
    names=$(printf '%s\n' "$names" | awk '{print $1}' | sort -u)
    for name in $FORBIDDEN; do
      if printf '%s\n' "$names" | grep -qx -- "$name"; then
        echo "FAIL $label$crate $target: dependency tree contains network crate '$name'. See: cargo tree -p $crate $* -e normal --target $target -i $name" >&2
        bad=1
      fi
    done
    features=$(tree "$crate" "$target" "$@" -e normal,features) || {
      echo "error: cargo tree -e normal,features failed for $label$crate on $target" >&2
      exit 2
    }
    for name in $NET_FEATURE; do
      if printf '%s\n' "$features" | grep -Eq "(^| )$name feature \"net\""; then
        echo "FAIL $label$crate $target: $name has its 'net' feature enabled. See: cargo tree -p $crate $* -e normal,features --target $target -i $name" >&2
        bad=1
      fi
    done
    if [ "$bad" -eq 0 ]; then
      echo "ok $label$crate $target"
    else
      fail_count=$((fail_count + 1))
    fi
  done
}

for crate in $CRATES; do
  check_crate "" "$crate"
done
check_crate "local-edition " wiki-island --no-default-features

if [ "$fail_count" -ne 0 ]; then
  echo "offline tree check failed for $fail_count tree(s)." >&2
  exit 1
fi
