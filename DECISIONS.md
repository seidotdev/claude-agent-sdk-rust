<!-- AI-maintained, append-only -->
# Decisions

## Q1 — interactive/fork-base — irreversible-action

**Question:** Which Rust project to fork as the base of a Rust Claude Agent SDK, and how to publish the fork?
**Options considered:** tyrchen/claude-agent-sdk-rs (stalled since 2026-02, can_use_tool unwired) / meawoppl/rust-code-agent-sdks `claude-codes` (best message types, thin client) / joshrotenberg/claude-wrapper (CLI-flag wrapper, no control protocol) / PandelisZ/claude-agent-sdk-rust (most complete runtime)
**Chosen:** Public GitHub-native fork of PandelisZ/claude-agent-sdk-rust at seidotdev/claude-agent-sdk-rust; crate renamed `sei-claude-agent-sdk`, not published to crates.io.
**Decided-by:** human
**Justification:** A four-way audit against TS `sdk.d.ts` 0.3.350 found PandelisZ closest to the Agent SDK shape (reader/router runtime, canUseTool, hooks, SDK MCP, sessions). Message types come from `claude-codes` instead. Parity target is the TS SDK, not Python.
**Outcome:** applied
**Ref:** 1caa285

## Q2 — interactive/maintenance — tradeoff

**Question:** How to keep the fork aligned with the TS SDK, which releases almost daily?
**Options considered:** weekly openroutine with human-merged PRs / daily Paseo schedule with auto-merge on green / manual
**Chosen:** Daily Paseo schedule on mac-mini-m6 (06:00 America/Los_Angeles) runs the `sync-ts-sdk` skill; its PR is squash-merged automatically when CI and the host live tests pass, otherwise left open titled `[needs-review]`.
**Decided-by:** human
**Justification:** No outside users yet and sei pins a git rev, so an unattended merge has a small blast radius. Cost: no human reads routine changes before they land.
**Outcome:** applied
**Ref:** (pending)

## Q3 — sdk/02-message-types — tradeoff

**Question:** What shape should the public `Message` take once message types come from `claude-codes`?
**Options considered:** wrap `ClaudeOutput` plus `Unknown(Value)` / flat enum of our own wrapping each claude-codes type / keep the fork's `Message` and add variants
**Chosen:** `#[non_exhaustive] enum Message { Output(claude_codes::ClaudeOutput), Unknown(serde_json::Value) }`. `Unknown` holds only an unrecognized top-level `type`; a missing `type` or a corrupt payload of a known type stays a parse error with context. Control frames keep being routed by the runtime and never reach the user stream.
**Decided-by:** advisor
**Justification:** New upstream variants arrive by a version bump with no code change, and `ClaudeOutput`'s helpers come for free. Cost: one extra match level for callers. Worker's pick was the same.
**Outcome:** applied
**Ref:** (pending)

## Q4 — sdk/02-message-types — deviation

**Question:** What to do with tests that assert the fork's old `Message` shape and Python-parity behavior?
**Options considered:** rewrite all / delete all type-shape tests / rewrite, deleting only assertions of abandoned Python behavior
**Chosen:** Rewrite affected tests for the new types; delete only assertions that depend on abandoned Python behavior (e.g. `py_repr`, dropping unknown content blocks). Keep control-protocol, concurrency, session and MCP coverage, and keep small boundary checks for a known message, an unknown top-level type and a corrupt known message. Gate with `test-audit`.
**Decided-by:** advisor
**Justification:** The upstream tests were bulk AI-generated, not human-written, and the Python parity they assert was dropped (Q1).
**Outcome:** applied
**Ref:** (pending)

## Q5 — sdk/02-message-types — gate-resolution

**Question:** Which `claude-codes` version to pin, and does it move the parity version?
**Options considered:** `=2.1.350` (same patch number as the TS parity version) / `=2.1.351` (latest)
**Chosen:** `=2.1.351`, `default-features = false`, `features = ["types"]`. `TS_SDK_PARITY_VERSION` and `parity/sdk.d.ts` stay at 0.3.350. Compatibility is checked with real wire fixtures, never inferred from version numbers; a required field the target CLI does not send must be fixed before claiming parity.
**Decided-by:** advisor
**Justification:** Slightly newer types are harmless and the daily routine moves the pin forward; the CLI-to-SDK version mapping is unproven.
**Outcome:** applied
**Ref:** (pending)

## Q6 — sdk/03-parity — deviation

**Question:** TS replaces the child environment when `env` is given; the fork merged it into the parent's. Keep the merge?
**Options considered:** keep merge and document a parity exception (worker's pick) / match TS
**Chosen:** Match TS: an omitted `env` inherits the parent; an explicit `env` replaces it (an optional map keeps the distinction). Document starting from `std::env::vars()` plus overrides. Verify CLI resolution with explicit empty and custom environments.
**Decided-by:** advisor
**Justification:** No existing users; partial-env convenience is not a reason for a parity exception, and merging would leak parent secrets into an explicit environment.
**Outcome:** applied
**Ref:** (pending)

## Q7 — sdk/03-parity — tradeoff

**Question:** TS sends MCP servers and settings in `initialize` by default, which older CLIs reject. What should the Rust default be?
**Options considered:** argv default until a version gate exists (worker's pick) / version gate now
**Chosen:** Implement the CLI-version gate now: default to `initialize` on CLI versions that support each delivery mode, fall back to argv on older or unrecognized versions, keep both explicit modes, and fail clearly when an explicitly requested mode is unsupported. Verify each feature's cutoff; never infer the TS-to-CLI mapping from patch numbers.
**Decided-by:** advisor
**Justification:** The warn-only old-CLI policy is not permission to send unsupported defaults, and deferring the gate leaves the default off-parity.
**Outcome:** applied
**Ref:** (pending)

## Q8 — sdk/03-parity — gate-resolution

**Question:** Do alpha exports (`resolveSettings` and its dependents, `startup`/`prewarm`) count toward full parity?
**Options considered:** defer and list as known gaps (worker's pick) / implement
**Chosen:** Implement them with Rust equivalents, marked alpha. A concrete platform blocker is reported as such, never replaced by a no-op.
**Decided-by:** advisor
**Justification:** Full `sdk.d.ts` parity (decision 6 of the grilling session) excludes only TS-only items, not alpha ones; parity is not defined by current sei usage.
**Outcome:** applied
**Ref:** (pending)

## Q9 — sdk/03-parity — tradeoff

**Question:** How to make the in-process MCP server table replaceable for `set_mcp_servers`, and how to stop `reinitialize` replays from calling `can_use_tool` twice?
**Options considered:** fixed table / `RwLock` table; no dedupe / connection-scoped in-flight request-id dedupe
**Chosen:** `RwLock` table: clone handler `Arc`s under a short read lock, never hold it across `await`, keep routing correct during replacement and the registry usable if the control request fails. Bounded, connection-scoped request-id dedupe: a replay gets the response without a second callback; entries are cleared on completion, cancellation and disconnect.
**Decided-by:** advisor
**Justification:** Both preserve correctness under concurrency without leaving requests waiting forever.
**Outcome:** applied
**Ref:** (pending)

## Q10 — sdk/03-parity — deviation

**Question:** Remove the Python-style JSON writer (`py_json`), which changes mirrored transcript bytes?
**Options considered:** keep / remove
**Chosen:** Remove it; new writes use standard JSON serialization. Readers keep accepting existing escaped and new UTF-8 transcripts, including non-ASCII at byte-window boundaries. Existing user transcripts are never rewritten or deleted.
**Decided-by:** advisor
**Justification:** Within the agreed removal of Python behavior; matches TS `JSON.stringify`.
**Outcome:** applied
**Ref:** (pending)

## Q11 — sdk/03-parity — gate-resolution

**Question:** `claude-codes` requires `UserMessage.session_id` to be a UUID. Is that acceptable at our boundary?
**Options considered:** accept and file upstream / adapt at our boundary
**Chosen:** Check the pinned TS declaration for absent or empty session ids and support every form valid under it with a minimal adapter at our parser boundary. No upstream issue or PR is required to finish the fork.
**Decided-by:** advisor
**Justification:** One observed CLI stream does not prove other forms impossible.
**Outcome:** applied
**Ref:** (pending)

## Q12 — sdk/03-parity — gate-resolution

**Question:** Where does the parity checklist live, and what language do repo artifacts use?
**Options considered:** keep the checklist outside the repo / in the repo
**Chosen:** Keep the full parity checklist in the repo with explicit mappings and verification status, so the daily skill can detect missing members. All code, comments, docs, commit messages and maintenance prompts are in English.
**Decided-by:** advisor (checklist); user (English: "all docs and code should be in English")
**Justification:** The daily sync needs a machine-checkable inventory; the user set the language rule.
**Outcome:** applied
**Ref:** (pending)

## Q13 — sdk/03-parity — gate-resolution

**Question:** Q7 set `Auto` (version-gated initialize) as the default for all three delivery options. Is that what TS does?
**Options considered:** `Auto` for all three / follow the `@default` of each option in `parity/sdk.d.ts`
**Chosen:** Follow sdk.d.ts: `mcp_servers_delivery` defaults to `Auto` (TS `@default 'initialize'`, gated for older CLIs as Q7 requires); `settings_delivery` and `plugin_delivery` default to `Argv` (TS `@default 'argv'`). `Auto` stays available for both.
**Decided-by:** agent
**Justification:** `parity/sdk.d.ts` lines 2209, 2302 and 2574 state the defaults. Q7 rested on the worker's earlier claim that TS defaults settings to initialize, which the declaration contradicts; Q7's gate still governs every `Auto` default.
**Outcome:** applied
**Ref:** (pending)
**Supersedes:** Q7 — only the default for settings and plugin delivery

## Q14 — sync/ts-0.3.352 — tradeoff

**Question:** TS 0.3.352 adds `code: 'SESSION_NOT_FOUND'` to the errors of `renameSession`, `tagSession`, `deleteSession` (and the archive pair). How does a Rust caller see it?
**Options considered:** new `ClaudeSDKError::SessionNotFound` variant (breaks callers matching `IO(NotFound)`) / keep `IO(NotFound)` and expose the code through `ClaudeSDKError::error_code()` / no change (`io::ErrorKind::NotFound` only)
**Chosen:** Keep `ClaudeSDKError::IO` with `io::ErrorKind::NotFound` and the same message, wrap a private `SessionNotFound` marker inside it, and make `error_code()` return `Some("SESSION_NOT_FOUND")` for it.
**Decided-by:** agent
**Justification:** No source settles the Rust form. This keeps every existing match and message, adds no variant, and gives one machine-readable accessor beside the control-request `error_code` (TS `errorCode`), although TS names this one `code`. The marker is set only in `sessions_fs::not_found`, whose callers are exactly the TS set (the sdk.mjs `Object.assign(e,{code:"SESSION_NOT_FOUND"})` call sites).
**Outcome:** assumed
**Ref:** https://github.com/seidotdev/claude-agent-sdk-rust/pull/1
