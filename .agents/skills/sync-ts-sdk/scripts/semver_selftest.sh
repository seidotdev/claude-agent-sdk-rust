#!/usr/bin/env bash
# Regression check for semver_bump.sh, major_since.sh and published_version.sh: each case edits a
# fresh worktree of a fixed commit and asserts the bump the current scripts print against it.
# The fixed commit keeps the edits valid when the sync later moves pins or code; what is under
# test is the bump rules, not the current tree. Run from the repository root.
# Exit 0 when every case holds, 1 otherwise. Needs network (crates.io) and cargo-semver-checks.
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
w=$(mktemp -d)
trap 'git worktree remove --force "$w/tree" >/dev/null 2>&1; rm -rf "$w"' EXIT
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$(git rev-parse --show-toplevel)/target}"
bad=0
fix=81cbf2f32143f3f90e5493317ad49de8109736ec   # claude-codes =2.1.352, rust-version 1.89

edit() { # <file> <old> <new>: replace exactly one occurrence, or fail the case
  python3 - "$w/tree/$1" "$2" "$3" <<'EOF'
import sys
f, a, b = sys.argv[1:]
s = open(f).read()
assert s.count(a) == 1, f"{a!r} occurs {s.count(a)} times in {f}"
open(f, "w").write(s.replace(a, b))
EOF
}

case_() { # <name> <expected first line> [<expected text in the output>] -- edits run before
  local name=$1 want=$2 grepfor=${3:-} got
  got=$(cd "$w/tree" && "$here/semver_bump.sh" --baseline-rev "$fix")
  if [ "$(head -1 <<<"$got")" = "$want" ] && { [ -z "$grepfor" ] || grep -qF "$grepfor" <<<"$got"; }; then
    echo "ok   $name: $want"
  else
    echo "FAIL $name: want $want${grepfor:+ with '$grepfor'}, got:"; sed 's/^/     /' <<<"$got"; bad=1
  fi
}

fresh() {
  git worktree remove --force "$w/tree" >/dev/null 2>&1
  git worktree add -q --detach "$w/tree" "$fix" || { echo "FAIL cannot create a worktree"; exit 1; }
}

fresh
case_ "unchanged API" PATCH

fresh && edit src/types/config.rs $'    Deny,\n    Mask,\n}' $'    Deny,\n    Mask,\n    Redact,\n}'
case_ "variant added to a #[non_exhaustive] enum" MINOR

fresh && edit src/types/messages.rs 'Url { url: String },' 'Url { url: String, alt: Option<String> },' &&
  edit src/types/messages.rs 'Self::Url { url: url.into() }' 'Self::Url { url: url.into(), alt: None }'
case_ "field added to a #[non_exhaustive] variant" MINOR

fresh && edit src/types.rs $'        Disabled => "disabled",\n' $'        Disabled => "disabled",\n        Paused => "paused",\n'
case_ "variant added through a macro" MINOR

fresh && edit Cargo.toml 'rust-version = "1.89"' 'rust-version = "1.90"'
case_ "rust-version raised" MINOR

fresh && edit src/types.rs $'    pub fn new(total: i32) -> Self {\n        Self { total }\n    }\n' ''
case_ "public method removed" MAJOR inherent_method_missing

fresh && edit Cargo.toml 'version = "=2.1.352"' 'version = "=2.1.353"'
case_ "claude-codes pin moved, compatible" MINOR

fresh && edit Cargo.toml 'version = "=2.1.352"' 'version = "=2.1.351"'
case_ "claude-codes pin moved, breaking" MAJOR "claude-codes 2.1.352 -> 2.1.351 breaks"

# The first commit that needs a major, from fixed history: 2732b81 is the last commit before
# every public type became #[non_exhaustive] in 94fd199.
first=$("$here/major_since.sh" --baseline-rev 2732b81)
if [ "$first" = 94fd199c5f28f011e40eb4316e4a850b5106e040 ]; then echo "ok   first pending major: 94fd199"
else echo "FAIL first pending major: want 94fd199, got $first"; bad=1; fi

# The pending major starts at the current uninterrupted MAJOR period, not at an earlier break
# that was reverted: c1 compatible, c2 break, c3 still broken, c4 revert, c5 new break -> c5.
# A bisection answers c2 here. A commit that does not build after c5 must stop the scan (exit 2).
fresh
hist=$(cd "$w/tree" && set -e &&
  commit() { git -c user.name=selftest -c user.email=selftest@invalid commit -qam "$1"; git rev-parse HEAD; } &&
  tb=$'    pub fn new(total: i32) -> Self {\n        Self { total }\n    }\n' &&
  echo "// selftest: a compatible change" >> src/lib.rs && commit c1 >/dev/null &&
  python3 -c 'import sys; f,a,b=sys.argv[1:]; s=open(f).read(); assert s.count(a)==1; open(f,"w").write(s.replace(a,b))' src/types.rs "$tb" "" && commit c2 >/dev/null &&
  echo "// selftest: another compatible change" >> src/lib.rs && commit c3 >/dev/null &&
  python3 -c 'import sys; f,a,b=sys.argv[1:]; s=open(f).read(); assert s.count(a)==1; open(f,"w").write(s.replace(a,b))' src/types.rs $'impl TaskBudget {\n' $'impl TaskBudget {\n'"$tb" && commit c4 >/dev/null &&
  python3 -c 'import sys; f,a,b=sys.argv[1:]; s=open(f).read(); assert s.count(a)==1; open(f,"w").write(s.replace(a,b))' src/types.rs '    pub fn new(preset: impl Into<String>) -> Self {' '    pub(crate) fn new(preset: impl Into<String>) -> Self {' && commit c5)
since=$(cd "$w/tree" && "$here/major_since.sh" --baseline-rev "$fix")
if [ -n "$hist" ] && [ "$since" = "$hist" ]; then echo "ok   pending major after a revert and a new break: c5"
else echo "FAIL pending major after a revert and a new break: want c5 ${hist:-<history not built>}, got $since"; bad=1; fi
(cd "$w/tree" && echo "not rust" >> src/lib.rs && git -c user.name=selftest -c user.email=selftest@invalid commit -qam c6)
since=$(cd "$w/tree" && "$here/major_since.sh" --baseline-rev "$fix"); rc=$?
if [ "$rc" = 2 ] && [[ $since == ERROR* ]]; then echo "ok   scan stops on ERROR: exit 2"
else echo "FAIL scan stops on ERROR: want exit 2, got $rc: $since"; bad=1; fi

# Registry discovery fails closed: only a confirmed 404 is NONE.
pv() { local got; got=$(env "$@" "$here/published_version.sh"); echo "$? $(head -1 <<<"$got")"; }
check_pv() { # <name> <expected "exit first-line" pattern> <env...>
  local name=$1 want=$2 got; shift 2
  got=$(pv "$@")
  if [[ $got == $want ]]; then echo "ok   $name: $got"; else echo "FAIL $name: want $want, got $got"; bad=1; fi
}
check_pv "crate not on crates.io" "0 NONE" CRATE=sei-claude-agent-sdk-does-not-exist
check_pv "crate on crates.io" "0 [0-9]*.[0-9]*.[0-9]*" CRATE=claude-codes
check_pv "registry unreachable" "2 *" CRATES_API=http://127.0.0.1:9

exit "$bad"
