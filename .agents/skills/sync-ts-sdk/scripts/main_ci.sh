#!/usr/bin/env bash
# Usage: main_ci.sh <sha>
# Waits for the CI run that a push to main started for <sha> and prints one line:
#   GREEN <url> | RED <conclusion> <url> | MISSING <sha> | TIMEOUT <url>
# A cancelled, skipped or timed-out run is RED. Exits 0 only for GREEN.
set -euo pipefail
sha=$1
repo=seidotdev/claude-agent-sdk-rust
appear=${MAIN_CI_APPEAR_SECS:-600}  # how long a run may take to show up
finish=${MAIN_CI_FINISH_SECS:-1800} # how long it may then take to finish
start=$SECONDS
while :; do
  run=$(gh run list --repo "$repo" --workflow ci.yml --branch main --event push --commit "$sha" \
    --limit 1 --json status,conclusion,url --jq '.[0] // empty | [.status, .conclusion, .url] | join("|")')
  if [[ -z $run ]]; then
    ((SECONDS - start < appear)) || { echo "MISSING $sha"; exit 1; }
  else
    IFS='|' read -r status conclusion url <<<"$run"
    if [[ $status == completed ]]; then
      [[ $conclusion == success ]] && { echo "GREEN $url"; exit 0; }
      echo "RED ${conclusion:-none} $url"
      exit 1
    fi
    ((SECONDS - start < appear + finish)) || { echo "TIMEOUT $url"; exit 1; }
  fi
  sleep 20
done
