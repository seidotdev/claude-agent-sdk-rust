<!-- AI-maintained, append-only -->
# Decisions

## Q1 — interactive/fork-base — irreversible-action

**Question:** Which Rust project to fork as the base of a Rust Claude Agent SDK, and how to publish the fork?
**Options considered:** tyrchen/claude-agent-sdk-rs (stalled since 2026-02, can_use_tool unwired) / meawoppl/rust-code-agent-sdks `claude-codes` (best message types, thin client) / joshrotenberg/claude-wrapper (CLI-flag wrapper, no control protocol) / PandelisZ/claude-agent-sdk-rust (most complete runtime)
**Chosen:** Public GitHub-native fork of PandelisZ/claude-agent-sdk-rust at seidotdev/claude-agent-sdk-rust; crate renamed `sei-claude-agent-sdk`, not published to crates.io.
**Decided-by:** human
**Justification:** A four-way audit against TS `sdk.d.ts` 0.3.350 found PandelisZ closest to the Agent SDK shape (reader/router runtime, canUseTool, hooks, SDK MCP, sessions). Message types come from `claude-codes` instead. Parity target is the TS SDK, not Python.
**Outcome:** applied; superseded by Q43 (publishing only)
**Ref:** 1caa285

## Q2 — interactive/maintenance — tradeoff

**Question:** How to keep the fork aligned with the TS SDK, which releases almost daily?
**Options considered:** weekly openroutine with human-merged PRs / daily Paseo schedule with auto-merge on green / manual
**Chosen:** Daily Paseo schedule on mac-mini-m6 (06:00 America/Los_Angeles) runs the `sync-ts-sdk` skill; its PR is squash-merged automatically when CI and the host live tests pass, otherwise left open titled `[needs-review]`.
**Decided-by:** human
**Justification:** No outside users yet and sei pins a git rev, so an unattended merge has a small blast radius. Cost: no human reads routine changes before they land.
**Outcome:** applied
**Ref:** 89e0092 (sync-ts-sdk skill); Paseo schedule 197c7a1a on mac-mini-m6

## Q3 — sdk/02-message-types — tradeoff

**Question:** What shape should the public `Message` take once message types come from `claude-codes`?
**Options considered:** wrap `ClaudeOutput` plus `Unknown(Value)` / flat enum of our own wrapping each claude-codes type / keep the fork's `Message` and add variants
**Chosen:** `#[non_exhaustive] enum Message { Output(claude_codes::ClaudeOutput), Unknown(serde_json::Value) }`. `Unknown` holds only an unrecognized top-level `type`; a missing `type` or a corrupt payload of a known type stays a parse error with context. Control frames keep being routed by the runtime and never reach the user stream.
**Decided-by:** advisor
**Justification:** New upstream variants arrive by a version bump with no code change, and `ClaudeOutput`'s helpers come for free. Cost: one extra match level for callers. Worker's pick was the same.
**Outcome:** applied
**Ref:** 672b7a1

## Q4 — sdk/02-message-types — deviation

**Question:** What to do with tests that assert the fork's old `Message` shape and Python-parity behavior?
**Options considered:** rewrite all / delete all type-shape tests / rewrite, deleting only assertions of abandoned Python behavior
**Chosen:** Rewrite affected tests for the new types; delete only assertions that depend on abandoned Python behavior (e.g. `py_repr`, dropping unknown content blocks). Keep control-protocol, concurrency, session and MCP coverage, and keep small boundary checks for a known message, an unknown top-level type and a corrupt known message. Gate with `test-audit`.
**Decided-by:** advisor
**Justification:** The upstream tests were bulk AI-generated, not human-written, and the Python parity they assert was dropped (Q1).
**Outcome:** applied
**Ref:** 672b7a1

## Q5 — sdk/02-message-types — gate-resolution

**Question:** Which `claude-codes` version to pin, and does it move the parity version?
**Options considered:** `=2.1.350` (same patch number as the TS parity version) / `=2.1.351` (latest)
**Chosen:** `=2.1.351`, `default-features = false`, `features = ["types"]`. `TS_SDK_PARITY_VERSION` and `parity/sdk.d.ts` stay at 0.3.350. Compatibility is checked with real wire fixtures, never inferred from version numbers; a required field the target CLI does not send must be fixed before claiming parity.
**Decided-by:** advisor
**Justification:** Slightly newer types are harmless and the daily routine moves the pin forward; the CLI-to-SDK version mapping is unproven.
**Outcome:** applied
**Ref:** 672b7a1

## Q6 — sdk/03-parity — deviation

**Question:** TS replaces the child environment when `env` is given; the fork merged it into the parent's. Keep the merge?
**Options considered:** keep merge and document a parity exception (worker's pick) / match TS
**Chosen:** Match TS: an omitted `env` inherits the parent; an explicit `env` replaces it (an optional map keeps the distinction). Document starting from `std::env::vars()` plus overrides. Verify CLI resolution with explicit empty and custom environments.
**Decided-by:** advisor
**Justification:** No existing users; partial-env convenience is not a reason for a parity exception, and merging would leak parent secrets into an explicit environment.
**Outcome:** applied
**Ref:** 297544e

## Q7 — sdk/03-parity — tradeoff

**Question:** TS sends MCP servers and settings in `initialize` by default, which older CLIs reject. What should the Rust default be?
**Options considered:** argv default until a version gate exists (worker's pick) / version gate now
**Chosen:** Implement the CLI-version gate now: default to `initialize` on CLI versions that support each delivery mode, fall back to argv on older or unrecognized versions, keep both explicit modes, and fail clearly when an explicitly requested mode is unsupported. Verify each feature's cutoff; never infer the TS-to-CLI mapping from patch numbers.
**Decided-by:** advisor
**Justification:** The warn-only old-CLI policy is not permission to send unsupported defaults, and deferring the gate leaves the default off-parity.
**Outcome:** applied
**Ref:** 28127ae

## Q8 — sdk/03-parity — gate-resolution

**Question:** Do alpha exports (`resolveSettings` and its dependents, `startup`/`prewarm`) count toward full parity?
**Options considered:** defer and list as known gaps (worker's pick) / implement
**Chosen:** Implement them with Rust equivalents, marked alpha. A concrete platform blocker is reported as such, never replaced by a no-op.
**Decided-by:** advisor
**Justification:** Full `sdk.d.ts` parity (decision 6 of the grilling session) excludes only TS-only items, not alpha ones; parity is not defined by current sei usage.
**Outcome:** applied
**Ref:** ba8184e, e13be31

## Q9 — sdk/03-parity — tradeoff

**Question:** How to make the in-process MCP server table replaceable for `set_mcp_servers`, and how to stop `reinitialize` replays from calling `can_use_tool` twice?
**Options considered:** fixed table / `RwLock` table; no dedupe / connection-scoped in-flight request-id dedupe
**Chosen:** `RwLock` table: clone handler `Arc`s under a short read lock, never hold it across `await`, keep routing correct during replacement and the registry usable if the control request fails. Bounded, connection-scoped request-id dedupe: a replay gets the response without a second callback; entries are cleared on completion, cancellation and disconnect.
**Decided-by:** advisor
**Justification:** Both preserve correctness under concurrency without leaving requests waiting forever.
**Outcome:** superseded by Q40 (duplicate handling only)
**Ref:** 68943e1 (RwLock table), 1baaaff (request-id dedupe)

## Q10 — sdk/03-parity — deviation

**Question:** Remove the Python-style JSON writer (`py_json`), which changes mirrored transcript bytes?
**Options considered:** keep / remove
**Chosen:** Remove it; new writes use standard JSON serialization. Readers keep accepting existing escaped and new UTF-8 transcripts, including non-ASCII at byte-window boundaries. Existing user transcripts are never rewritten or deleted.
**Decided-by:** advisor
**Justification:** Within the agreed removal of Python behavior; matches TS `JSON.stringify`.
**Outcome:** applied
**Ref:** 863ad0e

## Q11 — sdk/03-parity — gate-resolution

**Question:** `claude-codes` requires `UserMessage.session_id` to be a UUID. Is that acceptable at our boundary?
**Options considered:** accept and file upstream / adapt at our boundary
**Chosen:** Check the pinned TS declaration for absent or empty session ids and support every form valid under it with a minimal adapter at our parser boundary. No upstream issue or PR is required to finish the fork.
**Decided-by:** advisor
**Justification:** One observed CLI stream does not prove other forms impossible.
**Outcome:** applied
**Ref:** 9116d49

## Q12 — sdk/03-parity — gate-resolution

**Question:** Where does the parity checklist live, and what language do repo artifacts use?
**Options considered:** keep the checklist outside the repo / in the repo
**Chosen:** Keep the full parity checklist in the repo with explicit mappings and verification status, so the daily skill can detect missing members. All code, comments, docs, commit messages and maintenance prompts are in English.
**Decided-by:** advisor (checklist); user (English: "all docs and code should be in English")
**Justification:** The daily sync needs a machine-checkable inventory; the user set the language rule.
**Outcome:** applied
**Ref:** a901612 (checklist), 89e0092 (checker), 863ad0e (English)

## Q13 — sdk/03-parity — gate-resolution

**Question:** Q7 set `Auto` (version-gated initialize) as the default for all three delivery options. Is that what TS does?
**Options considered:** `Auto` for all three / follow the `@default` of each option in `parity/sdk.d.ts`
**Chosen:** Follow sdk.d.ts: `mcp_servers_delivery` defaults to `Auto` (TS `@default 'initialize'`, gated for older CLIs as Q7 requires); `settings_delivery` and `plugin_delivery` default to `Argv` (TS `@default 'argv'`). `Auto` stays available for both.
**Decided-by:** agent
**Justification:** `parity/sdk.d.ts` lines 2209, 2302 and 2574 state the defaults. Q7 rested on the worker's earlier claim that TS defaults settings to initialize, which the declaration contradicts; Q7's gate still governs every `Auto` default.
**Outcome:** applied
**Ref:** 9bd0569
**Supersedes:** Q7 — only the default for settings and plugin delivery

## Q14 — sync/ts-0.3.352 — tradeoff

**Question:** TS 0.3.352 adds `code: 'SESSION_NOT_FOUND'` to the errors of `renameSession`, `tagSession`, `deleteSession` (and the archive pair). How does a Rust caller see it?
**Options considered:** new `ClaudeSDKError::SessionNotFound` variant (breaks callers matching `IO(NotFound)`) / keep `IO(NotFound)` and expose the code through `ClaudeSDKError::error_code()` / no change (`io::ErrorKind::NotFound` only)
**Chosen:** Keep `ClaudeSDKError::IO` with `io::ErrorKind::NotFound` and the same message, wrap a private `SessionNotFound` marker inside it, and make `error_code()` return `Some("SESSION_NOT_FOUND")` for it.
**Decided-by:** agent
**Justification:** No source settles the Rust form. This keeps every existing match and message, adds no variant, and gives one machine-readable accessor beside the control-request `error_code` (TS `errorCode`), although TS names this one `code`. The marker is set only in `sessions_fs::not_found`, whose callers are exactly the TS set (the sdk.mjs `Object.assign(e,{code:"SESSION_NOT_FOUND"})` call sites).
**Outcome:** assumed
**Ref:** https://github.com/seidotdev/claude-agent-sdk-rust/pull/1

## Q15 — sdk/04-review — gate-resolution

**Question:** `resolveSettings` merged only the four settings files. May it stay a permanent `partial`?
**Options considered:** accept a documented partial (worker's pick) / complete the declared behavior, reusing a read-only CLI path if one exists
**Chosen:** Complete it. No read-only CLI path exists (an `initialize` + `get_settings` probe ran a project SessionStart hook), so the Rust resolver now ports per-source filtering, git-root local deny rules, the policy tier (server-managed, MDM via `plutil` / Windows registry, managed file and drop-ins), host `managedSettings` / `managedSettingsOverride` and `machinePolicy.didNotLoad`. The row stays `partial` until schema validation, `managedSourcesBehavior: "merge"`, WSL and the cloud and host-provider branches are ported. MDM is read on every call (TS caches 30 minutes). `ResolvedSettings` gains `machine_policy` and `managed_settings_override`.
**Decided-by:** advisor
**Justification:** Q8 required reporting a blocker, not approving an exception; the remaining gaps are size, not platform. User hooks never run to inspect settings.
**Outcome:** applied
**Ref:** e13be31

## Q16 — sdk/04-review — deviation

**Question:** `prewarm` sent the prompt after the claim answered (a refused claim was an `Err`) and lacked `exited`. Fix?
**Options considered:** keep / match TS
**Chosen:** Match TS: claim order as TS writes it, `claimed()` returns `ClaimInfo` or `ClaimError` with TS's reasons, `exited()` added, and refused or dropped spares leave no child process. The `claim` / `WarmQuery::query` prompt is one user turn, as TS's string prompt; `initialization_result()` describes the claimed session only once `claimed` settles. `startup` stays `partial`: TS excludes SessionStart/Setup hook and sign-in time from its timeout, not yet ported.
**Decided-by:** advisor
**Justification:** No platform reason for either deviation.
**Outcome:** applied
**Ref:** https://github.com/seidotdev/claude-agent-sdk-rust/pull/2

## Q17 — sdk/04-review — tradeoff

**Question:** An allow without `updated_input` sent the original input as `updatedInput` (CLI 2.0.0 needs it); TS omits it. Keep for all CLIs?
**Options considered:** keep for all CLIs (worker's pick) / raise the minimum CLI / gate by CLI version
**Chosen:** Gate it: omit the key on CLI 2.1.207 and newer, send the original input on older or unknown versions. The minimum CLI stays 2.0.0. Every session with `can_use_tool` now runs `claude --version` before spawn (about 0.1–0.3 s).
**Decided-by:** advisor
**Justification:** The cutoff was verified by reading the answer schema in the 2.1.206 and 2.1.207 binaries (required, then optional); TS CHANGELOG 0.3.207 describes the same change.
**Outcome:** applied
**Ref:** 1ad8277

## Q18 — sdk/04-review — gate-resolution

**Question:** How may the daily sync validate and merge, and which CLI do its live tests use?
**Options considered:** `claude update` the host CLI and merge on green / exact-head merges against an isolated paired CLI
**Chosen:** Merge only the commit step 4 validated (`gh pr merge --match-head-commit`). Live tests use the CLI the TS release pairs with (`claudeCodeVersion` in its package.json): the installed one when it matches, otherwise that version installed into a temp prefix; the host CLI is never updated. The dirty-tree check runs before checkout. `SESSION_NOT_FOUND` (Q14) applies only to the five session mutation functions; a negative test covers `fork_session`.
**Decided-by:** advisor
**Justification:** SDK maintenance must not change a CLI other agents use, and nothing untested may merge.
**Outcome:** applied
**Ref:** 94136c8, https://github.com/seidotdev/claude-agent-sdk-rust/pull/1

## Q19 — sdk/04-review — deviation

**Question:** User and replay messages lost a non-UUID `session_id` (read as `None`). Is that parity?
**Options considered:** keep the lossy adapter / preserve the original string in a local wrapper
**Chosen:** `Message` gains a third variant, `User(SdkUserMessage)`, holding the claude-codes payload and `session_id: Option<String>` exactly as received; `""` and any string round-trip, absent or `null` is `None`, and a non-string `session_id` is a parse error. Callers matching `Output(ClaudeOutput::User)` break.
**Decided-by:** advisor
**Justification:** Acceptance with data loss is not parity. Payload types stay from claude-codes.
**Outcome:** applied
**Ref:** 4c0d23d
**Supersedes:** Q3 — `Message` now has three variants; Q11 — the session id is preserved, not dropped

## Q20 — sdk/04-review — gate-resolution

**Question:** The `sandbox` row was marked `done` with fields missing. What does complete mean?
**Options considered:** leave partial / add every TS field
**Chosen:** Add every field of the TS sandbox types with exact keys, and keep unknown keys in an `extra` map at the top level only, where TS keeps them.
**Decided-by:** advisor
**Justification:** Older gaps are carried forward and implemented, not hidden.
**Outcome:** applied
**Ref:** fe832ce, f2e7322

## Q21 — sdk/05-startup — deviation

**Question:** TS's `startup` timeout pauses for sign-in. Does Rust pause too?
**Options considered:** pause during sign-in / count sign-in time
**Chosen:** Count sign-in time. Only SessionStart and Setup hook time is excluded, up to 600000 ms.
**Decided-by:** assumed
**Justification:** The TS bundle stops the clock for sign-in only through `onStartupAuthStatus`, which is not in `sdk.d.ts`. The public contract has no sign-in pause to match.
**Outcome:** applied
**Ref:** a3db835

## Q22 — sdk/05-startup — compatibility

**Question:** `claim` and `WarmQuery::query` now take `impl Into<QueryPrompt>`. What happens to content-block callers?
**Options considered:** drop content blocks / send them as a one-message stream
**Chosen:** Content blocks convert to a one-message stream, so existing multimodal callers keep working.
**Decided-by:** assumed
**Justification:** No breakage for a shape TS also accepts as an `SDKUserMessage` stream.
**Outcome:** applied
**Ref:** a3db835

## Q23 — sdk/06-prompt — parity

**Question:** TS 0.3.352 writes a string prompt as `[{type: "text", text}]`; Rust wrote a plain string. Match it?
**Options considered:** keep plain string / match TS
**Chosen:** Match TS in `query`, `stream_query`, `SpareProcess::claim` and `WarmQuery::query`. `ClaudeAgentClient::query(text)` is Rust-only and keeps the plain string.
**Decided-by:** assumed
**Justification:** Verified in `sdk.mjs` 0.3.352 (`DU`). All 16 live tests pass against CLI 2.1.352. The client method has no TS counterpart to match.
**Outcome:** applied
**Ref:** 65ecee0

## Q24 — sdk/07-settings — dependency

**Question:** `resolve_settings` needs SHA-256 for checkout markers and URL parsing for policy sources. Hand-write or depend?
**Options considered:** hand-written helpers / the `sha2` and `url` crates
**Chosen:** Depend on `sha2` and `url`; the hand-written SHA-256 is removed.
**Decided-by:** advisor
**Justification:** Standard crates beat ~60 lines of untested crypto code.
**Outcome:** applied
**Ref:** 7e00fcf, 6ef7fc5

## Q25 — sdk/07-settings — source-of-truth

**Question:** No JSON schema for `Settings` ships in either npm package. What does `resolve_settings` validate against?
**Options considered:** hand-written Rust types / spawn the CLI / extract the bundle's zod schema statically
**Chosen:** `parity/extract_settings_schema.mjs` parses the bundle with acorn, never runs it, and writes `src/alpha/settings_schema.json`. The daily sync reruns it; exit 2 flags an unported zod function.
**Decided-by:** assumed
**Justification:** Spawning the CLI runs start-up hooks (verified). Hand-written types would drift from a ~2,850-line interface. The extractor reproduces the committed file byte for byte from 0.3.352.
**Outcome:** applied
**Ref:** f1a9a35, 6523f15

## Q26 — sdk/07-settings — deviation

**Question:** In a cloud session, which managed files count as account-writable?
**Options considered:** TS's full ownership walk / an `access(2)` write check
**Chosen:** `access(2)`.
**Decided-by:** assumed
**Justification:** Smaller, and it answers the question TS asks. Listed as a known gap on the `resolveSettings` row.
**Outcome:** superseded by Q31
**Ref:** 6ef7fc5

## Q27 — sdk/07-settings — source-of-truth

**Question:** The managed-document reader `lu` builds closures over the schema. Extract it, or port it?
**Options considered:** extend the static extractor / port `lu` by hand in `src/alpha/managed.rs`
**Chosen:** Port by hand. Its constant tables (withheld grants, allowed providers, AWS variable names, `NEVER_SYNTHESIZED`) live in `managed.rs`, so the daily schema regeneration does not update them; a sync that changes `lu` must port it by hand.
**Decided-by:** assumed
**Justification:** `lu` is code, not schema data; the data it reads is already in `settings_schema.json`.
**Outcome:** superseded by Q34
**Ref:** 1b60592

## Q28 — sdk/07-settings — scope

**Question:** TS sets `lostSignInPins` and WSL `heldDocuments`. Port them?
**Options considered:** port / skip
**Chosen:** Skip both. Nothing in `core-htp8sts0.mjs` or `sdk.mjs` reads `lostSignInPins`, and WSL `heldDocuments` is always empty because `Xl` returns false for WSL's `reg.exe`.
**Decided-by:** assumed
**Justification:** Both are no-ops in the 0.3.352 bundle.
**Outcome:** applied
**Ref:** 305389c

## Q29 — sdk/07-settings — shortcut

**Question:** Two managed-document edge cases are smaller to approximate. Accept that?
**Options considered:** full port / marked shortcut
**Chosen:** A fatal hook entry drops the whole `hooks` block, and the git-URL wildcard check reads only the host. Both carry `shortcut:` comments. MDM and HKCU use fixed labels where TS names the key it read; that only changes repaired AWS pair placeholder names.
**Decided-by:** assumed
**Justification:** Narrow effects inside an alpha API; the comments say when to upgrade.
**Outcome:** superseded by Q31
**Ref:** 1b60592, d141b33

## Q30 — sdk/08-regex — parity

**Question:** Do credential-mask and marketplace patterns compile exactly as TS `new RegExp(p)` (no flags) does?
**Options considered:** `fancy-regex` / `regress` alone / `regress` plus non-Unicode-mode rules / `oxc_regular_expression`
**Chosen:** `regress` 0.12 behind one helper (`js_capture_groups`), fed by a small tokenizer that applies the non-Unicode-mode rules, each citing ES2025 §22.2 or Annex B.1.2: code-unit source, `\u{` as identity escape, surrogate escapes as single units, and no quantifier after `\b`/`\B`.
**Decided-by:** advisor
**Justification:** Node rejected or accepted 31 of 73 corpus patterns differently from `fancy-regex`. After the fix, 0 mismatches in about 1.7M fuzzed patterns against node v26.15.0. `oxc_regular_expression` needs Rust 1.98 and a large dependency tree.
**Outcome:** applied
**Ref:** 1b75056, db25e68

## Q31 — sdk/08-settings — parity

**Question:** The Q26 and Q29 approximations are not approved parity exceptions. What replaces them?
**Options considered:** keep as documented shortcuts / port the pinned TS behavior
**Chosen:** Port TS: hook entries drop at TS granularity (`fN`, `pN`, `Qm`, `_k`, `lu`); full git-URL wildcard check (`ru`, `E_` and its URL helpers) via the `url` crate's WHATWG setters; real MDM/HKCU source keys (`sd`, `DS`); the account-writable walk `Xl` (`xu`, `mo`, `ch`, `ah`, `up`/`Mu`, `uh`) with its network-path classification `wu` (`po`, `fn`/`Hu`). Also ported the plist lint split of `bl`. `Ft`'s lookahead is a `regex` match plus a next-character check, exact because the pattern can match only one way.
**Decided-by:** advisor
**Justification:** Node runs of the copied pure TS functions agree with Rust: 0 mismatches on about 60,000 git URLs, 708 ownership paths, 600,000 lexical network paths, and 49 of 50 link fixtures (the one difference, `/dev/fd/3`, depends on each process's open descriptors).
**Outcome:** applied
**Ref:** a29cc6f, a444c7a

## Q32 — sdk/08-settings — scope

**Question:** The extractor's fallback for an unnamed zod function (`schema.rs`) accepts the value. Keep it?
**Options considered:** keep / remove
**Chosen:** Keep. It pairs with the extractor's exit 2, which makes the daily sync port the function; the pinned `settings_schema.json` has no `unported:` entry, so it is unreachable on 0.3.352.
**Decided-by:** assumed
**Justification:** It is a sync signal, not a parity gap on the pinned build.
**Outcome:** applied
**Ref:** a29cc6f

## Q33 — sdk/08-process — workflow

**Question:** How do sub-agents land their work?
**Options considered:** PR with exact-head merge / push the checked commit to main
**Chosen:** Land worktrees on main directly: run every gate on the exact commit, rebase, re-run the gates if the rebase changed it, `git push origin HEAD:main`, never force. The unattended daily sync keeps its PR flow, so needs-review changes still wait for a human.
**Decided-by:** user
**Justification:** User instruction, 2026-12-18.
**Outcome:** applied
**Ref:** a444c7a, d795beb

## Q34 — sdk/08-sync — source-of-truth

**Question:** How does the daily sync notice a change to hand-ported TS logic when `sdk.d.ts` does not change?
**Options considered:** nothing / per-entry fingerprints only / fingerprints plus a transitive closure hash
**Chosen:** `parity/ported_sources.json` holds 240 entries, each found by a string or code anchor, with a fingerprint of its own declaration and a `deep` hash over every declaration it uses, transitively. `check_ported_sources.mjs` exits 3 on any change; `--against <old>` names the changed declarations. Any change to the baseline makes the sync PR needs-review.
**Decided-by:** advisor
**Justification:** Own fingerprints alone miss callees no Rust comment cites. With `deep`, tampering one uncited callee (`Tn`) exits 3 and names it. One release step (0.3.351 to 0.3.352) flags 10 entries by their own code and 45 by callees, so a release that touches this area is needs-review either way.
**Outcome:** applied
**Ref:** d795beb, 6a5dacc


## Q35 — sdk/09-sessions — parity

**Question:** `src/sessions` still followed Python SDK ports (first prompt, field readers, summaries, import, paths) while the checklist said `done`. Port to TS?
**Options considered:** keep Python behavior / port TS 0.3.352
**Chosen:** Port TS. One `Vs` port (with `Uz`) serves every prompt reader. Summaries persist TS keys and still read the old snake_case keys. Import is keyed by `directory` or the current directory (TS `zn`), and a sidecar's own `type` wins over `agent_metadata`; both reverse earlier tests. The 39 ported `sdk.mjs` functions join the source baseline with a `module` field.
**Decided-by:** advisor
**Justification:** Full `sdk.d.ts` parity; Python is not a reference (Q3). Node runs of the copied TS functions agree with Rust on 430,244 values, 0 mismatches.
**Outcome:** applied
**Ref:** 6acc1ac

## Q36 — sdk/09-sessions — parity

**Question:** How far do the message chain, project-folder lookup, import spread, `Date.parse` and error texts follow TS?
**Options considered:** keep Python-era behavior / port TS 0.3.352
**Chosen:** Port TS `F2`/`P2`/`U2`/`L2`/`BY`/`aD`/`egt` (chain), `Hr`/`A2e`/`rw` (folders), JS object spread for string sidecars, V8 14.6 `DateParser` with its legacy fallback, and TS error texts. Breaking: `SessionMessage.extra` holds fields TS returns beyond `sdk.d.ts`, and malformed chains error where TS throws. `include_fired_prompts` and `include_command_rows` are exposed because TS reads them at runtime though `sdk.d.ts` does not declare them. On import, a line that parses to a non-object is skipped (a store entry must be an object). `fork_session` no longer requires a UUID `up_to_message_id`. The `forkSession` and `deleteSession` rows were wrongly `done` and are now `partial`.
**Decided-by:** advisor
**Justification:** Node runs of the copied TS functions agree with Rust: 51,529 chain calls, 60 files of 5 to 11 MiB, 3,822 folder queries, and over 500,000 date strings, all 0 mismatches.
**Outcome:** applied
**Ref:** 5aacf40, ee76b66

## Q37 — sdk/10-internal — parity

**Question:** `src/internal` modules that cited no TS function (session resume, transcript mirror, argv, transport, permission conversions) still followed the Python port. Port to TS?
**Options considered:** keep / port TS 0.3.352
**Chosen:** Port TS (`kie`, `Zpt`, `lft`, `vie`, `bie`, `Ypt`, `Cu`, `cR`, `zn`; `dT`, `AU`, `fP`, `pse`; `nU.initialize`, `vU`, `tR`, `ydt`, the sandbox merge; `nU`, `JM`, `Cdt`, `sse`, `i_`, `Ce`, `qu`; `kpt`, `_ie`, `ph`, `aU`, MCP `pP`/`CX`/`pI`). Resume now reads the macOS Keychain as TS does (`qpt` and helpers), adding `aes-gcm` to decrypt its overflow item. System prompts go in initialize. The Python-era `user` and `max_buffer_size` options and the dead `protocol.rs`/`message_parser.rs` are removed. `--await-initialize` is never sent: TS adds it only for its bundled CLI. CLI discovery on PATH stays as a documented Rust extension (TS runs its bundled binary).
**Decided-by:** advisor
**Justification:** Node runs of the copied TS functions agree with Rust on about 700,000 values (argv 190,035 option sets alone), 0 mismatches. Eight checklist rows had been wrongly `done`.
**Outcome:** applied
**Ref:** 8bad981

## Q38 — sdk/10-sessions — parity

**Question:** How are `forkSession`, `deleteSession`, the git worktree listing, `localeCompare` and the `Date.parse` time-zone source closed?
**Options considered:** keep as partial / port TS
**Chosen:** Port TS `DY` (fork along the chain), `Xie` (delete with tombstones and sweep), `qs`/`jz`/`rK`/`tK`/`az` and the Windows `So`/`n$`/`r$` path rules. `localeCompare` uses ICU 78.3 root collation through `icu_collator`, with data built by `parity/collation_data` to match node v26 (ICU4X's compiled data differs). `Date.parse` keeps the OS tz database: TS's own answer follows the runtime's tz data (node v26.15.0 and bun 1.4.5 disagree on Sao Paulo 1965 times), so there is no single reference.
**Decided-by:** advisor
**Justification:** 0 mismatches against node: fork 17,300 cases, delete 2,200 config trees, `az` 36,000 cases, 220,000 `n$`/`qs` values, 144,000 win32 strings, 600,000 `localeCompare` pairs.
**Outcome:** applied
**Ref:** 6582e24

## Q39 — sdk/10-identity — parity

**Question:** Which `CLAUDE_CODE_ENTRYPOINT` and `CLAUDE_AGENT_SDK_VERSION` does the crate send the CLI?
**Options considered:** `sdk-ts` + `0.3.352` / `sdk-rust` + `0.3.352` / keep `sdk-rust` + the crate version
**Chosen:** `sdk-ts` and `TS_SDK_PARITY_VERSION`, exactly as TS. A value already set in the environment still wins.
**Decided-by:** user
**Justification:** The CLI treats only `sdk-cli`, `sdk-ts` and `sdk-py` as SDK entrypoints (classification `claude_code_sdk`, SDK memory flags), so `sdk-rust` changed CLI behavior. Cost: the CLI's analytics count these sessions as TS SDK sessions.
**Outcome:** applied
**Ref:** 8695ebd

## Q40 — sdk/11-deviations — parity

**Question:** How are the last unapproved deviations closed (Windows sandbox paths, JSON lines serde_json rejects, reused MCP request ids, lone surrogates, error texts, uncited top-level behavior)?
**Options considered:** keep as documented shortcuts / port TS
**Chosen:** Port TS. Sandbox paths use node's `path.win32` rules on Windows. One `JSON.parse` port reads every CLI line: any depth, JS key order, numbers as JS doubles (out of range becomes ±Infinity, written back as `null`); a lone surrogate becomes U+FFFD where a value reaches a caller (a Rust `String` cannot hold one) and is kept where TS writes text back (keychain merge, resume files, `--settings`). A reused in-flight MCP request id runs again, as TS `pI`. Errors display TS's bare messages and carry TS's runtime fields in `ErrorMetadata`, plus a `TelemetrySafe` variant. A duplicate in-flight control request is skipped, as TS: the first handler's single answer, under the same `request_id`, answers the replay too, so Q9's two conditions (one callback, the replay answered) still hold. Options TS reads at runtime without declaring them are exposed (Q36 precedent).
**Decided-by:** advisor
**Justification:** The source sweep finds no unapproved deviation. Node runs of the copied TS functions agree with Rust on over 2 million values, 0 mismatches.
**Outcome:** applied
**Ref:** 3a04618

## Q41 — sdk/11-deviations — gate-resolution

**Question:** fa9e60c removed the CLI-version gate (Q7, Q13, Q17) to copy TS exactly. Keep that?
**Options considered:** keep the removal / restore the gate
**Chosen:** Restore it. `Delivery::Auto` sends in initialize only on a CLI verified for that mode, else argv; an explicit `Initialize` on a CLI known to be too old fails before spawn; `updatedInput` is filled only below 2.1.207 or on an unknown version. Cutoffs, from the binaries: MCP servers 2.1.326, settings 2.1.327, plugins 2.1.261, managed settings 2.1.323, disallowed tools 2.1.327, additional directories 2.1.336, `required_by_organization` plugins 2.1.326 (string evidence only). A custom transport or `CLAUDE_AGENT_SDK_SKIP_VERSION_CHECK` counts as an unknown version.
**Decided-by:** advisor
**Justification:** Decision (10) keeps CLI 2.0.0 as the minimum, and the gate gives exactly TS behavior on every CLI at or above each cutoff. Without it, a CLI below 2.1.326 exits on MCP servers in initialize, and one below 2.1.207 turns an allow into a deny. A live run on CLI 2.1.300 with an in-process MCP server and an allow without `updated_input` started and ran the tool.
**Outcome:** applied
**Ref:** d2c4380


## Q42 — sdk/12-verification — evidence

**Question:** Q41 gates `required_by_organization` plugins at 2.1.326 on string evidence only, and Q38 sorts recovered calls with ICU root collation while TS `localeCompare` uses the runtime's default locale. Do either change real behavior?
**Options considered:** keep the string evidence and the open doubt / verify both live
**Chosen:** Keep the 2.1.326 cutoff and root collation; both are now verified. Cutoff: each CLI got an initialize naming a required plugin `dup` (from dir A) plus an unmarked `dup` on `--plugin-dir` (dir B), with an empty `CLAUDE_CONFIG_DIR`. 2.1.325 loaded both copies (`dup:whichA`, `dup:whichB` in `system/init`) and has no `requiredByOrganization` string in its binary, so it ignores the key; 2.1.326 loaded only A (its schema: `requiredByOrganization: T(!0).optional().catch(void 0)`, "an unmarked copy of its name does not load beside it"). `localeCompare`: its only caller (`sessions/chain.rs`) compares transcript `timestamp` strings. All 1,056,404 timestamps in this host's 7,343 transcripts have the CLI's `toISOString` shape, and on 20,002 such pairs node v26.15.0 gives code-unit order in all 16 locales tried (default, `und`, `en-US`, `tr`, `da`, `sv`, `lt`, `ja`, `zh`, `de-u-co-phonebk`, `ar`, `th`, `hi`, `fr-CA`, `en-u-kn`, `en-u-kf-upper`), so the default locale cannot change the order of CLI-written input. Only a custom session store holding non-ISO timestamps could see a locale difference.
**Decided-by:** advisor
**Justification:** The advisor asked to verify the cutoff beyond string presence where practical and to settle the Q38 locale doubt for supported inputs. Both are now backed by behavior, not by reading strings.
**Outcome:** applied
**Ref:** 463f4d4

## Q43 — release/1.0 — irreversible-action

**Question:** How is the crate released: version, where it is published, and how releases happen after the first one?
**Options considered:** 0.7.0 as a git tag only / 1.0.0 under full semver on crates.io / 1.0.0 with a relaxed semver policy
**Chosen:** 1.0.0 under full semver, published to crates.io as `sei-claude-agent-sdk` (MIT), plus a git tag and GitHub release; consumers no longer need a git dependency. Before 1.0: every crate-owned public type is `#[non_exhaustive]` (Q44); `alpha` sits behind the off-by-default `unstable-alpha` feature, outside the semver promise (`2732b81`); the package `include`s only `src/**`, `README.md`, `LICENSE` and `CHANGELOG.md`; docs.rs builds with all features. `cargo semver-checks` against the last crates.io release gates CI and the daily sync and sets the bump. After 1.0 the daily sync releases patch and minor changes on its own after a green merge, merges a TS change that needs a major without releasing it (`NEEDS-REVIEW — major pending`), and holds back a `claude-codes` bump that would break our API (exact `=` pin kept); majors are cut only on request. Publishing uses OIDC trusted publishing after one manual first publish with a token from 1Password `Automation`. MSRV stays 1.89; raising it is a minor release.
**Decided-by:** human
**Justification:** The user chose 1.0.0, crates.io, and no legal block on publishing a hand port of the TS bundle under MIT. `#[non_exhaustive]` makes an upstream addition a minor release, so full semver does not force a major on nearly every sync. `claude-codes` ships breaking type changes as patches (2.1.351 → 2.1.352 adds `ToolResultMeta.parts`, which `cargo semver-checks` flags as major), and holding such bumps costs nothing at runtime: serde ignores unknown fields and unknown message types become `Message::Unknown`.
**Outcome:** applied. 1.0.0 is on crates.io (published 2026-12-19 from `06f5dc7`, tag `v1.0.0`, GitHub release with the CHANGELOG section); `soulmachine` is its only owner. docs.rs built 1.0.0 on nightly with every feature and shows the `unstable-alpha` badge. Releases after 1.0.0 go through the daily sync and trusted publishing (Q46); the first OIDC upload is still untested and waits for a normal release.
**Supersedes:** Q1 — only "not published to crates.io"; sei no longer needs a git dependency
**Ref:** 2732b81

## Q44 — release/1.0-api — tradeoff

**Question:** Which public types get `#[non_exhaustive]` before 1.0, and how do callers still build them?
**Options considered:** the 217 types a grep estimated / every crate-owned externally reachable struct and enum, plus named-field variants
**Chosen:** All of them. rustdoc JSON (`--all-features`, crate-owned items only, so `claude-codes` re-exports are excluded) lists 263 types, 198 structs and 65 enums, and 30 enum variants with named fields; all are marked, including the macro-generated ones. Callers build a marked type with an existing builder or helper, with `Default` plus `pub` field assignment, or with a `new(required…)` constructor. The set of types callers must build comes from the public API, not only from tests: parameters of public functions, the outputs of user-implemented traits and callbacks (custom transports, session stores, `can_use_tool` and the other callbacks), and their fields, transitively. 27 constructors were added where such a type had no path (for example `SessionKey::new`, `SessionStoreListEntry::new`, `MCPTool::new`, `MCPServerConfig::stdio`, `ReadRegistryPolicy::new`; two more, `ClaudeSDKError::control_request` and `CanUseToolShadowedWarning::new`, for SDK-built types that are not `Deserialize` but that a mock transport or a test of a callback must build). SDK-built types that callers only receive and that implement `Deserialize` (hook inputs, callback requests) get no constructor; a mock builds them from JSON. Matches over marked enums in tests end with an arm that fails on an unexpected variant, never a silent wildcard.
**Decided-by:** advisor
**Justification:** The rule in Q43 is about every public type, not a count. A named-field variant left unmarked would still make a new TS field on it a major release.
**Outcome:** applied
**Ref:** feat!: mark every public type #[non_exhaustive] (the commit after 2732b81)


## Q45 — release/1.0-semver-gate — tradeoff

**Question:** How do `cargo semver-checks` results gate CI and set the daily sync's release, given what the tool can and cannot see?
**Options considered:** fail CI on every commit that needs more than the current version / enforce only on release commits and report otherwise; for patch versus minor: count added `pub` lines / compare the whole public API / call any change to `src/` or the manifest minor
**Chosen:** `.agents/skills/sync-ts-sdk/scripts/semver_bump.sh` prints `NONE-PUBLISHED`, `PATCH`, `MINOR`, `MAJOR` or `ERROR` against the published crate itself (its downloaded `src/` and original `Cargo.toml`; `--baseline-rev` only for tests), for the stable API (default features plus `otel`; `unstable-alpha` excluded). `MAJOR`: cargo-semver-checks finds a break, or the `claude-codes` pin moved to a version whose types break (`claude_codes_breaks.sh` runs the tool on `claude-codes` itself). `PATCH` only when `src/` is byte-identical and the manifest equal apart from `package.version`; anything else is `MINOR`. `NONE-PUBLISHED` only on a confirmed HTTP 404 from crates.io (`published_version.sh`); every failed lookup or step is `ERROR`, exit 2, in the helper and in CI. CI enforces the bump on a release commit (a version not yet on crates.io; an explicit major covers any need) and only prints it on other commits, so a merged change waiting for a major keeps main green. The daily report names the start of the current uninterrupted MAJOR period: the oldest commit X on main's first-parent line since the release such that X and every later commit up to HEAD need a major, so a break that was reverted earlier does not count. `major_since.sh` finds it by scanning back from HEAD to the first commit that needs no major (not a bisection: break, revert and new break make the predicate non-monotonic) and stops with exit 2 on any `ERROR`. The report repeats that SHA every day until the major is cut, upstream changes or not. `semver_selftest.sh` keeps these rules checked in CI and in the sync's gates.
**Decided-by:** advisor (corrections to the agent's first version)
**Justification:** The first version counted added `pub` lines, which under-bumps: a variant added to a `#[non_exhaustive]` enum, a field added to a marked variant and a macro-made item add no `pub` line, and a `rust-version` raise is minor by policy but touches only `Cargo.toml`. cargo-semver-checks reports none of these, and parsing Rust is out of scope, so any change is conservatively minor. Our rustdoc keeps only `claude-codes` re-export paths, so our own check cannot see its breaks. `cargo search` hid lookup failures. The self-test covers unchanged API (`PATCH`), the four under-bump cases (`MINOR`), a removed method and a breaking `claude-codes` pin (`MAJOR`), a compatible pin (`MINOR`), the first pending major in fixed history (`94fd199`), a revert-and-rebreak history (compatible, break, still broken, revert, new break: the answer is the new break, where the earlier bisection answered the reverted one), a scan that stops on `ERROR`, and the registry answering 404, 200 and nothing; with the new rules disabled, 6 of its cases fail.
**Outcome:** applied
**Ref:** fix(ci): fail-closed semver gate that sees additions and claude-codes breaks (the commit after 81cbf2f)

## Q46 — release/1.0-publish-workflow — assumption

**Question:** Which workflow publishes to crates.io, and which identity does the trusted-publishing entry bind?
**Options considered:** a workflow named `publish.yml`, as the sync skill first assumed; `publish-crates.yml` with environment `crates-io`, as the `trusted-publish` skill fixes them; storing a long-lived `CARGO_REGISTRY_TOKEN` secret instead of OIDC.
**Chosen:** `.github/workflows/publish-crates.yml`, started by a published GitHub release, in environment `crates-io`, with `id-token: write` on its only job. The job is skipped for the tag `v1.0.0`; every later release runs it. It checks that the release tag is `v` plus the `Cargo.toml` version, then gets a 30-minute token from `rust-lang/crates-io-auth-action@v1` and runs `cargo publish`. The crates.io trust entry binds owner `seidotdev`, repository `claude-agent-sdk-rust`, workflow `publish-crates.yml` and environment `crates-io`. The sync skill finds the publish run by the release tag (a release run's branch is its tag) and confirms the version with `published_version.sh`, not `cargo search`.
**Decided-by:** agent (step 5 of the approved release plan, Q43)
**Justification:** The trust entry matches these four values character for character, so renaming the file or the environment breaks publishing until the entry changes. The tag check stops a release made on the wrong commit from publishing that commit's version. `cargo search` hides lookup failures (Q45), and `gh run list --limit 1` after a fixed wait could watch an older run. `release: published` also fires for `v1.0.0`, but that version is published by hand with a token (Q43): crates.io adds a trust entry only to a crate that exists, so on `v1.0.0` the OIDC exchange would fail, or `cargo publish` would find the version already published, and the run would be red. Skipping by that one literal tag leaves every later release on the normal trusted-publishing job.
**Outcome:** applied. 1.0.0 was published by hand on 2026-12-19 from `06f5dc7` (tag `v1.0.0`, signed) with a `publish-new` token limited to this crate; the release's `publish-crates.yml` run (50556753787) skipped its job as intended. The trust entry was then saved on crates.io (GitHub, `seidotdev/claude-agent-sdk-rust` with owner ID 361977459, workflow `publish-crates.yml`, environment `crates-io`), and the token was revoked: crates.io now answers 403 to it, and its 1Password item is marked revoked. 2.0.0 was the first trusted-publishing upload: the `v2.0.0` release's run 51465734612 published `dfc1a3c` on 2026-12-23 with no token. Afterwards crates.io was set to require trusted publishing for this crate (token uploads are refused), and the GitHub `crates-io` environment accepts only `v*` tags, so a job on a branch cannot get the OIDC token. The sync skill now makes an annotated tag, because this host's `tag.gpgsign = true` refuses a tag without a message.
**Ref:** ci: add the trusted-publishing workflow for crates.io; release: prepare 1.0.0 (the `v1.0.0` skip); fix(sync): tag releases as annotated tags

## Q47 — sync/ts-0.3.353-baseline — tradeoff

**Question:** Two hand-ported glue functions (`Kle` and `Ole`, in `src/sessions/paths/git_lookup.rs::stops`) lost their anchors in 0.3.353 and have no string literal or labeled callee that picks them out uniquely. Keep, rewrite or drop their baseline entries?
**Options considered:** anchors on minified identifiers (break again on the next rename); drop both entries; build a new anchor kind for pure glue code.
**Chosen:** drop both entries. `GR`, which calls both, keeps its `deep` fingerprint, whose closure contains them, so a change to either still fails `check_ported_sources.mjs` and blocks auto-merge. The 0.3.353 sync also added five helper entries (`Qn (tool aliases)`, `FA`, `es (sdk)`, `Yue (sdk)`, `rT (sdk)`) that exist only so other anchors can refer to them, and `extract_settings_schema.mjs` now emits the `registry` and `sandboxRegistry` tables the 0.3.353 settings merge reads. The baseline holds 619 entries.
**Decided-by:** agent (finishing the stopped 2026-12-20 sync, approved by the user on 2026-12-21)
**Justification:** Q34 requires that an unreviewed semantic change blocks auto-merge, not that every function has its own entry. The deep closure keeps that guarantee for these two, and an anchor built on minified names would need a new fix on almost every release.
**Outcome:** applied on `sync/ts-0.3.353`; the check against 0.3.353 reports 619/619 unchanged.
**Ref:** sync: TS 0.3.352 -> 0.3.353

## Q48 — sync/ts-0.3.358 — tradeoff

**Question:** TS `readUsageStats` returns more than its declared `UsageStats` type: `totalDays`, `peakActivityDay`, `webSearchRequests`/`costUSD`/`contextWindow`/`maxOutputTokens` per model, and `sessionId`/`timestamp`/`messageCount` on `longestSession`. All counts are JS numbers, and saved totals can hold any finite number. What shape does `alpha::read_usage_stats` return?
**Options considered:** the declared type only, numbers as `f64`; every runtime field; the declared type with integer counts.
**Chosen:** the declared `sdk.d.ts` type only. Token counts, message, session and tool-call counts and durations are `f64`. `active_days` and the streaks are `usize`, because they are array lengths in TS. Per-model maps are `BTreeMap`s, so they iterate by name, not in TS insertion order.
**Decided-by:** agent
**Justification:** `sdk.d.ts` is the contract this crate mirrors (CHECKLIST), and the extra fields are TS internals of `/stats` that may go away without notice. `f64` keeps TS's values exactly: a saved total can be fractional or negative, so an integer type would need a lossy conversion. The API is behind `unstable-alpha` (Q8), so a later change costs no major release.
**Outcome:** applied
**Ref:** sync: TS 0.3.353 -> 0.3.358
