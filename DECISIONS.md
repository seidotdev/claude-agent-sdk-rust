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
