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
git checkout main && git pull --ff-only && git status --porcelain
.agents/skills/sync-ts-sdk/scripts/check_drift.sh
```

- A dirty tree: stop and report it.
- `UP-TO-DATE`: stop. The run is done, with no branch, commit or PR.
- An open PR whose head branch starts with `sync/`: comment on it with the new versions and stop,
  so syncs never stack.
- `DRIFT`: continue on a branch `sync/ts-<latest>` (or `sync/claude-codes-<latest>` when only
  `claude-codes` moved).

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
- Bump the `claude-codes` pin to its latest release and fix what its type changes break.
- Set `TS_SDK_PARITY_VERSION`, the README parity line and the checklist title to the new version,
  and add a CHANGELOG `[Unreleased]` entry.
- Record any load-bearing call the sources did not settle in `DECISIONS.md` with the
  `log-decisions` skill.

A change is **needs-review** when porting it takes a design choice no source settles: a TS concept
with no Rust counterpart, a removal or rename of public Rust API, a semantic conflict with a
`DECISIONS.md` entry, or a CLI version cutoff you could not confirm. Port what you can, then record
each needs-review item in the PR body.

## 4. Validate

Every command must pass:

```bash
python3 parity/check_checklist.py
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-features
cargo +1.89 check --all-features
cargo test --all-features -- --ignored --skip message_parser   # live, against the logged-in claude CLI
```

`check_checklist.py` prints `OK` when every member of `sdk.d.ts` has a row and no row is stale. A
live failure caused by the environment (CLI logged out, network) is a needs-review item, never a
reason to skip the live run.

## 5. Ship

Commit on the sync branch, push it, and open a PR titled
`sync: @anthropic-ai/claude-agent-sdk <pinned> -> <latest>` (or the `claude-codes` versions). The
body lists each ported change, each test added and each needs-review item.

- Every check in step 4 passed and there are no needs-review items: wait for CI
  (`gh pr checks --watch`), then `gh pr merge --squash --delete-branch`.
- Otherwise: prefix the title with `[needs-review]` and leave the PR open.

The run is done when the PR is merged, or open with `[needs-review]` and a body that names every
open item.
