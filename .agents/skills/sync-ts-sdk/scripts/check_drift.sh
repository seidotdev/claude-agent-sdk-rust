#!/usr/bin/env bash
# Print the pinned and latest versions of the two upstreams this crate tracks.
# Prints "UP-TO-DATE" when both pins are current, "DRIFT" otherwise.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

ts_pinned=$(sed -n 's/^pub const TS_SDK_PARITY_VERSION: &str = "\(.*\)";/\1/p' src/lib.rs)
ts_latest=$(npm view @anthropic-ai/claude-agent-sdk version)
cc_pinned=$(sed -n 's/^claude-codes = { version = "=\([^"]*\)".*/\1/p' Cargo.toml)
cc_latest=$(curl -fsS -A "sync-ts-sdk" https://crates.io/api/v1/crates/claude-codes \
  | python3 -c 'import json,sys; print(json.load(sys.stdin)["crate"]["max_stable_version"])')

echo "ts_sdk       pinned=$ts_pinned latest=$ts_latest"
echo "claude-codes pinned=$cc_pinned latest=$cc_latest"
if [[ "$ts_pinned" == "$ts_latest" && "$cc_pinned" == "$cc_latest" ]]; then
  echo "UP-TO-DATE"
else
  echo "DRIFT"
fi
