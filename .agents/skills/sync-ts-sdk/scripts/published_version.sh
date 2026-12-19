#!/usr/bin/env bash
# Prints the newest stable crates.io version of this crate, or NONE when crates.io confirms the
# crate does not exist (HTTP 404). Any other outcome (network error, other status, bad JSON) prints
# the reason and exits 2, so a failed lookup can never pass for "nothing published".
# CRATE and CRATES_API override the crate name and API base, for the self-test.
set -uo pipefail
crate=${CRATE:-sei-claude-agent-sdk}
api=${CRATES_API:-https://crates.io/api/v1}
body=$(mktemp)
trap 'rm -f "$body"' EXIT
code=$(curl -s -o "$body" -w '%{http_code}' -A "sei-claude-agent-sdk release check" "$api/crates/$crate")
rc=$?
if [ "$rc" -ne 0 ]; then echo "crates.io lookup of $crate failed: curl exit $rc"; exit 2; fi
case "$code" in
  404) echo NONE ;;
  200) python3 -c 'import json,sys; v=json.load(open(sys.argv[1]))["crate"]["max_stable_version"]; assert v, "no stable version"; print(v)' "$body" ||
         { echo "crates.io answer for $crate is not readable"; exit 2; } ;;
  *) echo "crates.io lookup of $crate returned HTTP $code"; exit 2 ;;
esac
