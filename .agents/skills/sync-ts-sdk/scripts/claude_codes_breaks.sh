#!/usr/bin/env bash
# Usage: claude_codes_breaks.sh <pinned> <latest>
# Prints OK when moving the claude-codes pin from <pinned> to <latest> keeps its public types
# compatible (the `types` feature this crate uses), BREAKING plus the failing lints when it would
# force a major release of this crate (claude-codes types are part of our public API), or ERROR
# (exit 2). This crate's own semver check cannot see these changes: rustdoc keeps only the
# re-export paths. The crate is downloaded into a fresh temp folder, which is removed at the end.
set -uo pipefail
pinned=$1 latest=$2
w=$(mktemp -d)
trap 'rm -rf "$w"' EXIT
curl -sfL -A "sei-claude-agent-sdk sync" -o "$w/c.crate" \
  "https://crates.io/api/v1/crates/claude-codes/$latest/download" &&
  tar xzf "$w/c.crate" -C "$w" || { echo ERROR; echo "download of claude-codes $latest failed"; exit 2; }
out=$(CARGO_TARGET_DIR="$w/target" cargo semver-checks --manifest-path "$w/claude-codes-$latest/Cargo.toml" \
  --only-explicit-features --features types --baseline-version "$pinned" --release-type patch 2>&1)
case "$out" in
  *"requires new major version"*) echo BREAKING; grep -E '^--- failure ' <<<"$out" ;;
  *"requires new minor version"* | *"no semver update required"*) echo OK ;;
  *) echo ERROR; tail -20 <<<"$out"; exit 2 ;;
esac
