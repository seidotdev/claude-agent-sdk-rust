#!/usr/bin/env bash
# Prints the semver bump the working tree needs over the latest crates.io release of this crate:
#   NONE-PUBLISHED   crates.io confirms nothing is published (exit 0)
#   PATCH            src/ is byte-identical and Cargo.toml equal apart from package.version
#   MINOR            anything else that is not breaking: conservative, since cargo-semver-checks
#                    does not report additions (a variant, a field in a variant, a macro-made item)
#                    and a rust-version raise is minor by policy (DECISIONS Q43)
#   MAJOR            cargo-semver-checks finds a break, or the claude-codes pin moved to a version
#                    whose public types break (they are part of our API); lint lines follow
#   ERROR            any step could not run (exit 2); nothing is assumed
# The stable API is checked: default features plus `otel`, not `unstable-alpha`.
# `--baseline-rev <rev>` compares with a git revision instead of crates.io, for dry runs and tests.
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
fail() { echo ERROR; echo "$1"; exit 2; }
b=$(mktemp -d)
trap 'rm -rf "$b"' EXIT

# The baseline tree: src/ plus the manifest as written (Cargo.toml.orig in a published crate).
if [ "${1:-}" = "--baseline-rev" ]; then
  rev=${2:?--baseline-rev needs a revision}
  base=(--baseline-rev "$rev")
  git archive "$rev" src Cargo.toml | tar x -C "$b" || fail "cannot read src/ and Cargo.toml at $rev"
else
  published=$("$here/published_version.sh") || fail "$published"
  if [ "$published" = NONE ]; then echo NONE-PUBLISHED; exit 0; fi
  base=(--baseline-version "$published")
  curl -sfL -A "sei-claude-agent-sdk release check" \
    "https://crates.io/api/v1/crates/sei-claude-agent-sdk/$published/download" |
    tar xz -C "$b" --strip-components=1 || fail "cannot download the published $published"
  mv "$b/Cargo.toml.orig" "$b/Cargo.toml" || fail "the published $published has no Cargo.toml.orig"
fi

out=$(cargo semver-checks --only-explicit-features --features otel "${base[@]}" --release-type patch 2>&1)
case "$out" in
  *"requires new major version"*) level=MAJOR; lints=$(grep -E '^--- failure ' <<<"$out") ;;
  *"requires new minor version"*) level=MINOR lints="" ;;
  *"no semver update required"*) level=PATCH lints="" ;;
  *) fail "$(tail -20 <<<"$out")" ;;
esac

# claude-codes pin, and whether anything else in the manifest moved.
manifests=$(python3 - "$b/Cargo.toml" Cargo.toml <<'EOF'
import sys, tomllib
a, b = (tomllib.load(open(p, "rb")) for p in sys.argv[1:])
pin = lambda m: m["dependencies"]["claude-codes"]["version"].lstrip("=")
pins = [pin(a), pin(b)]
for m in (a, b): m["package"].pop("version")
print(*pins, "same" if a == b else "changed")
EOF
) || fail "cannot read the claude-codes pin from both manifests"
read -r old new same <<<"$manifests"
if [ "$old" != "$new" ]; then
  cc=$("$here/claude_codes_breaks.sh" "$old" "$new") || fail "$cc"
  if [ "$(head -1 <<<"$cc")" = BREAKING ]; then
    level=MAJOR
    lints=$(printf '%s\n--- failure claude-codes %s -> %s breaks its public types:\n%s' "$lints" "$old" "$new" "$(tail -n +2 <<<"$cc")")
  fi
fi
if [ "$level" = PATCH ] && { [ "$same" != same ] || ! diff -rq "$b/src" src >/dev/null; }; then
  level=MINOR
fi
echo "$level"
if [ -n "$lints" ]; then grep -v '^$' <<<"$lints"; fi
exit 0
