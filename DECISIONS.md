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
