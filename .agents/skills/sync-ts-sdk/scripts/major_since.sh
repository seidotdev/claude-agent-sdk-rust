#!/usr/bin/env bash
# Prints the first commit on HEAD's first-parent line after the baseline at which a major release
# became necessary: the "major pending since <sha>" of the daily report. Run it only when
# semver_bump.sh prints MAJOR for HEAD. It bisects, running semver_bump.sh (with the same
# arguments) in a temporary worktree per probe; a break that was added and later reverted can
# hide an earlier start. The baseline commit is `--baseline-rev <rev>`, else the tag v<published>.
# Exit 2 on any error.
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
shift_args=("$@")
major_at "${cs[${#cs[@]}-1]}" "${shift_args[@]}" || fail "HEAD does not need a major release"
lo=0 hi=$((${#cs[@]} - 1))
while [ "$lo" -lt "$hi" ]; do
  mid=$(((lo + hi) / 2))
  if major_at "${cs[$mid]}" "${shift_args[@]}"; then hi=$mid; else lo=$((mid + 1)); fi
done
echo "${cs[$lo]}"
