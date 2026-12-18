---
name: sync-ts-sdk
description: >-
  Bring this crate up to the latest @anthropic-ai/claude-agent-sdk (TypeScript)
  and claude-codes releases: port sdk.d.ts changes, update the parity
  checklist, open a PR and merge it when every check is green. Use for the daily
  scheduled sync, or when asked to sync, update parity with, or catch up to the
  TS Claude Agent SDK.
---

# Sync with the TS Claude Agent SDK

This crate mirrors the public surface of `@anthropic-ai/claude-agent-sdk`, pinned as
`parity/sdk.d.ts` and `TS_SDK_PARITY_VERSION` (`src/lib.rs`). Wire message types come from the
`claude-codes` crate, pinned with `=` in `Cargo.toml`. `parity/CHECKLIST.md` maps every TS member to
its Rust item, status and test. `DECISIONS.md` holds the binding calls; read it before porting.

A run is unattended (a daily Paseo schedule on mac-mini-m6). Everything you write is in English:
code, comments, docs, commit messages, PR text.

## 1. Detect drift

```bash
git status --porcelain   # must print nothing before anything else touches the tree
git checkout main && git pull --ff-only
gh repo set-default seidotdev/claude-agent-sdk-rust   # a fork: gh would otherwise target the parent
.agents/skills/sync-ts-sdk/scripts/main_ci.sh "$(git rev-parse HEAD)"   # CI on main as found
.agents/skills/sync-ts-sdk/scripts/check_drift.sh
gh pr list --state open --search "head:sync/"
```

- A dirty tree (the first command printed anything): stop and report it, before checkout or pull.
- `main_ci.sh` printed anything but `GREEN`: main was already broken before this run. Note the
  line; the report is `NEEDS-REVIEW` (section 6) whatever else happens. Keep going: a sync is still
  useful, and its own PR CI shows whether it is affected.
- `UP-TO-DATE`: stop. The run is done, with no branch, commit or PR.
- An open PR whose head branch starts with `sync/`: comment on it with the new versions and stop,
  so syncs never stack.
- `DRIFT`: continue on a branch `sync/ts-<latest>` (or `sync/claude-codes-<latest>` when only
  `claude-codes` moved).

Drift is detected by package version, not by a `sdk.d.ts` diff: a new TS version whose `sdk.d.ts`
is unchanged still runs every step, since the bundle logic that `src/alpha` ports by hand can
change on its own.

## 2. Read what changed

Unpack the new package in a fresh temp directory and read it there. Never run its code.

```bash
d=$(mktemp -d) && (cd "$d" && npm pack @anthropic-ai/claude-agent-sdk@<latest> && tar xzf *.tgz)
diff -u parity/sdk.d.ts "$d/package/sdk.d.ts"
gh api repos/anthropics/claude-agent-sdk-typescript/contents/CHANGELOG.md --jq .content | base64 -d
```

Read the CHANGELOG entries after the pinned version. For wire details (control request subtypes,
payload keys, defaults, CLI version cutoffs), grep `$d/package/sdk.mjs`. For `claude-codes`, read its
release notes or the diff of its `src/io/` between the two versions
(`~/github.com/meawoppl/rust-code-agent-sdks`, `git pull` it first).

## 3. Port

Copy the new `sdk.d.ts` over `parity/sdk.d.ts`, then for every changed member:

- Port public API, wire and behavior changes into Rust, following the module the checklist row
  names. Match TS semantics and defaults exactly; the only TS-only skips are the three in the
  checklist's status key.
- Add a test for each wire or behavior change, at the boundary where it shows (mock transport,
  fake CLI, parser). Gate each new or edited test with the `test-audit` skill.
- Update the member's checklist row: Rust mapping, status, verified-by, sdk.d.ts line. Add rows for
  new members and remove rows for deleted ones.
- When `claude-codes` has a newer release, bump its pin and fix what its type changes break.
- Regenerate the settings schema that `alpha::resolve_settings` validates against, on every sync:

  ```bash
  a=$(mktemp -d) && npm install --prefix "$a" acorn
  ACORN="$a/node_modules/acorn/dist/acorn.mjs" \
    node parity/extract_settings_schema.mjs "$d/package" > src/alpha/settings_schema.json
  ```

  Exit 2 means the bundle has a zod function the extractor's table does not know (the output
  names it `unported:<fingerprint>`): port it in `src/alpha/schema.rs` and add it to
  `parity/settings_schema_functions.json`. Any other non-zero exit is a step 4 failure.
- Check the TS logic that `src/alpha` ports by hand, on every sync (a new TS version included,
  whatever its `sdk.d.ts` diff):

  ```bash
  ACORN="$a/node_modules/acorn/dist/acorn.mjs" node parity/check_ported_sources.mjs "$d/package"
  ```

  Exit 3 lists each entry of `parity/ported_sources.json` whose TS source changed (`changed`),
  whose callees changed (`callee`: a declaration it uses, at any depth, even one no entry names),
  or that is missing or ambiguous, with the Rust item that ports it. Unpack the pinned version
  beside the new one (as in step 2) and rerun with `--against "<pinned>/package"`: each flagged
  line then names the new declarations to read. Read each, port what changes the behavior of the
  Rust item, and say in the PR body which ones needed no port and why. Then run the same command
  with `--update`. A missing or ambiguous entry needs a new
  `anchor` (a string literal or identifier-free piece of code that only that declaration holds,
  or `{"ref": <label>}` for a declaration it uses) before `--update` can take it. Any other
  non-zero exit is a step 4 failure.
- Set `TS_SDK_PARITY_VERSION`, the README parity line and the checklist title to the new version.
  Add a CHANGELOG `[Unreleased]` entry, and update earlier `[Unreleased]` lines that name the old
  parity version.
- Re-number every row with `python3 parity/check_checklist.py --fix-lines`: a diff shifts lines far
  beyond the members it changes.
- An older gap you notice on the way (a row marked `done` that is incomplete): fix it when a source
  settles it and it is small; otherwise correct the row's status and list it in the PR body. It
  does not make the PR needs-review.
- Record any load-bearing call the sources did not settle in `DECISIONS.md` with the
  `log-decisions` skill.

The PR is **needs-review** in exactly these cases; port what you can and name each in the PR body:

- a TS concept with no Rust counterpart;
- a removal or rename of public Rust API;
- a semantic conflict with a `DECISIONS.md` entry;
- a CLI version cutoff you could not confirm;
- any change to `parity/ported_sources.json` (a hand-ported TS function changed: a human
  reviews the port);
- a step 4 command that still fails after its retry.

Any other call no source settles: make it, record it with `log-decisions`, and list it in the PR
body; it does not block the merge.

## 4. Validate

Commit everything first: validation covers the exact commit you will merge. Every command must
pass:

```bash
python3 parity/check_checklist.py
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-features
cargo +1.89 check --all-features
ACORN="$a/node_modules/acorn/dist/acorn.mjs" node parity/check_ported_sources.mjs "$d/package"
```

Live tests run against the CLI the new SDK release pairs with (`claudeCodeVersion` in the unpacked
`$d/package/package.json`). Use the installed `claude` when its version matches; otherwise install
that version into a temp prefix. The host's own CLI serves other agents, so leave it as it is.

```bash
want=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["claudeCodeVersion"])' "$d/package/package.json")
cli_path="$PATH"
if [[ "$(claude --version 2>/dev/null | cut -d' ' -f1)" != "$want" ]]; then
  t=$(mktemp -d) && npm install --prefix "$t" "@anthropic-ai/claude-code@$want" && cli_path="$t/node_modules/.bin:$PATH"
fi
PATH="$cli_path" claude --version   # must print $want
PATH="$cli_path" cargo test --all-features --no-fail-fast -- --ignored --skip message_parser
head=$(git rev-parse HEAD)          # the validated commit
```

`check_checklist.py` prints `OK` when every member of `sdk.d.ts` has a row at its current line and
no row is stale. Live tests talk to a real model, so an inexact model reply can fail one: rerun the
failed tests once. A failure that survives the rerun, or one caused by the environment (CLI logged
out, network), is needs-review, never a reason to skip the live run.

## 5. Ship

Push the validated commit (`$head`) and open a PR titled
`sync: @anthropic-ai/claude-agent-sdk <pinned> -> <latest>` (or the `claude-codes` versions). The
body lists each ported change, each test added and each needs-review item.

- Every check in step 4 passed and there are no needs-review items: wait for CI, then merge.

  ```bash
  pr=$(gh pr view --json number --jq .number)
  for _ in $(seq 40); do gh pr checks "$pr" 2>&1 | grep -q 'no checks reported' || break; sleep 15; done
  gh pr checks "$pr" --watch --fail-fast &&
    gh pr merge "$pr" --squash --delete-branch --match-head-commit "$head"
  merged=$(gh pr view "$pr" --json mergeCommit --jq .mergeCommit.oid)
  .agents/skills/sync-ts-sdk/scripts/main_ci.sh "$merged"   # CI on the squash commit on main
  ```

  Green PR CI does not prove main: the squash commit is a new SHA with its own CI run. Anything but
  `GREEN` from `main_ci.sh` (`RED failure`, `RED cancelled`, `MISSING`, `TIMEOUT`) makes the run
  `FAILED` (section 6). Do not revert or force-push: report it and leave main to a person.

  `--match-head-commit` refuses the merge when the PR head is not the commit step 4 validated. A
  commit added after validation (a fix, a rebase onto a newer `main`) means step 4 again on the new
  head. A red CI check makes the PR needs-review.
- Otherwise: prefix the title with `[needs-review]` and leave the PR open.

The run is done when the PR is merged and main's CI on the squash commit is `GREEN`, or the PR is
open with `[needs-review]` and a body that names every open item.

## 6. Report

First remove the temp folders this run made, so daily runs do not fill the disk (a paired CLI is
about 320 MB). Name only the exact paths `mktemp -d` printed; if a shell variable is gone, use the
path you noted, and skip any folder the run never made. Never a wildcard.

```bash
rm -rf "$d" "$a" "$t"   # step 2 package, step 3 acorn, step 4 CLI
```

Your final message is the Paseo task report. A schedule run shows as succeeded whenever the agent
finishes, so the outcome lives in the report's first line, exactly one of:

- `RESULT: FAILED — main CI <RED …|MISSING|TIMEOUT> on <merged sha>: <run url>`: the merge
  landed but main's CI on that commit is not green.
- `RESULT: NEEDS-REVIEW — <reason>`: a `[needs-review]` PR is open (give its URL), any step stopped
  the run early (a dirty tree, a failed check), or main was not green at the start
  (`main CI <RED …|MISSING|TIMEOUT> on <sha> before this run: <run url>`), even when nothing else
  changed. List every reason that applies.
- `RESULT: SUCCESS — <PR url> merged as <sha>, main CI green: <run url>`.
- `RESULT: UP-TO-DATE — main CI green on <sha>: <run url>`.

`FAILED` wins over `NEEDS-REVIEW`, which wins over the others. Never report `SUCCESS` from PR CI
alone. The details follow the first line.
