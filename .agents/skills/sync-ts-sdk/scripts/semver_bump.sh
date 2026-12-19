#!/usr/bin/env bash
# Prints the semver bump the working tree needs over the latest crates.io release of this crate:
#   NONE-PUBLISHED   nothing is on crates.io yet (exit 0)
#   PATCH | MINOR    a release may go out (exit 0); MINOR also when `src/` gained a `pub` line
#                    since the baseline, as cargo-semver-checks does not report additions
#   MAJOR            only a person cuts it (exit 0), followed by the failing lints
#   ERROR            cargo-semver-checks did not run (exit 2), followed by its output tail
# Checks the stable API: default features plus `otel`, not `unstable-alpha` (outside semver).
# Extra arguments replace the crates.io baseline, e.g. `--baseline-rev <commit>` for a dry run.
set -uo pipefail
crate=sei-claude-agent-sdk
base=("$@")
rev=""
[ "${1:-}" = "--baseline-rev" ] && rev=${2:-}
if [ ${#base[@]} -eq 0 ]; then
  published=$(cargo search "$crate" --limit 1 2>/dev/null | sed -nE "s/^$crate = \"([^\"]+)\".*/\1/p")
  if [ -z "$published" ]; then echo NONE-PUBLISHED; exit 0; fi
  base=(--baseline-version "$published")
  rev="v$published"
fi
out=$(cargo semver-checks --only-explicit-features --features otel "${base[@]}" --release-type patch 2>&1)
case "$out" in
  *"requires new major version"*) echo MAJOR; grep -E '^--- failure ' <<<"$out" ;;
  *"requires new minor version"*) echo MINOR ;;
  *"no semver update required"*)
    d=$(git diff "$rev" -- src 2>&1) || { echo ERROR; echo "git diff against '$rev' failed: $d"; exit 2; }
    if grep -qE '^\+[[:space:]]*pub[[:space:]]' <<<"$d"; then echo MINOR; else echo PATCH; fi ;;
  *) echo ERROR; tail -20 <<<"$out"; exit 2 ;;
esac
