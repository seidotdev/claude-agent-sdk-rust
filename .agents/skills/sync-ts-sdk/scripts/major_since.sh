#!/usr/bin/env bash
# Prints the start of the current uninterrupted MAJOR period: the oldest commit X on HEAD's
# first-parent line after the baseline such that X and every later commit up to HEAD need a major
# release. That is the "major pending since <sha>" of the daily report. A break that was reverted
# earlier is not part of it. Run it only when semver_bump.sh prints MAJOR for HEAD. It scans back
# from HEAD, running semver_bump.sh (with the same arguments) in a temporary worktree per commit,
# and stops at the first commit that needs no major. Not a bisection: the predicate is not
# monotonic (break, revert, new break). The baseline commit is `--baseline-rev <rev>`, else the
# tag v<published>. Any ERROR stops it with exit 2.
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
fail() { echo "ERROR: $1"; exit 2; }
if [ "${1:-}" = "--baseline-rev" ]; then
  start=${2:?--baseline-rev needs a revision}
else
  published=$("$here/published_version.sh") || fail "$published"
  [ "$published" = NONE ] && fail "nothing is published, so no major can be pending"
  start="v$published"
fi
commits=$(git rev-list --first-parent --reverse "$start..HEAD") || fail "cannot list commits after $start"
read -r -d '' -a cs <<<"$commits"
[ "${#cs[@]}" -gt 0 ] || fail "no commits after $start"
w=$(mktemp -d)
trap 'git worktree remove --force "$w/tree" >/dev/null 2>&1; rm -rf "$w"' EXIT
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$(git rev-parse --show-toplevel)/target}"

major_at() { # <commit> [semver_bump.sh args]: 0 when it needs a major, 1 when not; exits on ERROR
  local c=$1 r
  shift
  git worktree remove --force "$w/tree" >/dev/null 2>&1
  git worktree add -q --detach "$w/tree" "$c" || fail "cannot check out $c"
  r=$(cd "$w/tree" && "$here/semver_bump.sh" "$@") || fail "semver_bump.sh at $c: $r"
  [ "$(head -1 <<<"$r")" = MAJOR ]
}
first=""
for ((i = ${#cs[@]} - 1; i >= 0; i--)); do
  if major_at "${cs[$i]}" "$@"; then first=${cs[$i]}; else break; fi
done
[ -n "$first" ] || fail "HEAD does not need a major release"
echo "$first"
