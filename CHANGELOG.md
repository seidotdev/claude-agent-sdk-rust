# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).
From 1.0.0 a breaking change bumps the major version; raising the minimum Rust
version is a minor release, and the `unstable-alpha` feature is outside the
semver promise. Before 1.0.0, breaking changes bumped the minor version.

## [Unreleased]

## [3.0.0] - 2026-12-24

### Breaking

- `claude-codes` pinned to `=2.1.358` (was `=2.1.353`). Its `ClaudeModel` enum, part
  of this crate's public API through the `claude_codes` re-export, gains `Opus56` and
  `Sonnet56`. An exhaustive `match` on `ClaudeModel` needs arms for them, or a `_` arm.
  Nothing else changes: this release holds the same code as 2.1.0.

## [2.1.0] - 2026-12-24

Parity with `@anthropic-ai/claude-agent-sdk` 0.3.358 (`TS_SDK_PARITY_VERSION`).

### Added

- `SandboxFilesystemConfig::ask`: paths closed to sandboxed commands until the user
  allows them. They merge as `allow` and `deny` do, and count as denied reads.
- `unstable-alpha`: `read_usage_stats` (Claude Code's `/stats` from the local
  transcripts and saved totals), `copy_transcript_for_fork`, `copy_subagents_for_fork`
  and `load_remote_control_host` (environment calls, folder offers, work secrets and the
  sessions watch), as TS 0.3.358.

### Changed

- `fork_session` restores the skills a `/compact` kept when the fork ends at its output,
  copies memory-mode rows, gives voice-call rows new ids, and writes a missing
  `timestamp` last, as TS 0.3.358. It also points the `promptUuid` of
  `opened_file_in_ide` rows at the copied prompt.
- `list_sessions` and `get_session_info` title a session with only a voice call
  "Voice call".
- Prompts in "shown" mode use each `hostText` item's `shown` text.
- The macOS keychain lookup runs `security` with a clean `PATH` from `/`.
- `unstable-alpha`: `resolve_settings` validates against the 0.3.358 settings schema,
  normalizes and merges sandbox `filesystem.ask` across tiers, and reads a network deny
  with a wildcard port as TS does.

## [2.0.0] - 2026-12-23

Breaking: the sandbox settings follow the 0.3.353 keys (see Changed).
Parity with `@anthropic-ai/claude-agent-sdk` 0.3.353 (`TS_SDK_PARITY_VERSION`).

### Added

- `ClaudeSDKError::session_stopped()` and `session_stopped` on `ProcessError`,
  `ResultError` and `ClaudeSDKError::TypeError`: set when the last `result` before the
  error carried `session_stopped: true` (TS `sessionStopped`).
- `ToolPermissionContext::prompt_question` and `prompt_detail`: the `can_use_tool`
  request's `prompt_question` and `prompt_detail`, when strings.

### Changed

- `fork_session` marks the fork `ended-by-model` when the last conversation it copies was
  ended by the model, and keeps `requestSessionId` on scheduled-task carry attachments
  that hold calls, as TS 0.3.353.
- `get_session_messages` returns `tool_result_meta[].hook_framing` for a call a hook
  refused, and `api_error_params` on an assistant message whose context was fully
  compacted.
- `list_subagents` and the subagent readers no longer treat aside chat histories as
  subagents.
- `unstable-alpha`: `resolve_settings` merges tiers under the CLI's 0.3.353 settings-key
  registry. A tier can no longer set keys reserved to a higher source, a strictest key
  (such as `disableArtifact`) cannot be loosened by a later tier, whole keys (such as
  `fallbackModel`) replace the earlier value, and a project's `sandbox` keeps only the
  members a project may set. Provenance follows the same rules.
- `unstable-alpha`: `resolve_settings` normalizes sandbox network and filesystem
  `allow`/`ask`/`deny` rules into the keys the engine reads, and an unreadable managed
  `sandbox` again reads as its `credentials` locks (and as `network.covers` only when the
  value names it).

- **Breaking:** the sandbox settings follow the 0.3.353 keys. `SandboxSettings::default`
  is now `limits` (`SandboxLimits::All` / `Network`); `SandboxNetworkConfig::applies_to`
  is now `covers` (`SandboxNetworkCovers`); the six network lists `allow_read` …
  `deny_write` are now `allow`, `ask` and `deny`, whose entries name a `domain`;
  `SandboxNetworkConfig::default` and `SandboxFilesystemConfig::default` are gone, and
  `SandboxFilesystemConfig` gains `allow` and `deny`. `SandboxDefault`,
  `SandboxNetworkDefault` and `SandboxNetworkAppliesTo` are removed. The CLI dropped the
  old keys, so a value in them did nothing on a 2.1.353 CLI.
- The `sandbox` option merges into `settings` as TS `EO` does: the option's
  `network.allow` or `allowedDomains` replaces both of the settings' lists (and
  `filesystem.allow` or `allowWrite` likewise), a `filesystem.deny` entry without
  `access` filters `allowRead` like `denyRead`, and `limits: "all"` restricts files.
- `claude-codes` pinned to `=2.1.353` (docs only: the `conversation_ended` terminal
  reason and the two `rewind_*_v1` capabilities, both open strings).

## [1.0.0] - 2026-12-19

First release as `sei-claude-agent-sdk`, the fork published from
[seidotdev/claude-agent-sdk-rust](https://github.com/seidotdev/claude-agent-sdk-rust).
Versions 0.1.0 to 0.5.1 below belong to PandelisZ's `claude-code-sdk-rust`;
0.6.0 was never released. This release reaches parity with
`@anthropic-ai/claude-agent-sdk` 0.3.352 (`TS_SDK_PARITY_VERSION`): every
member of its `sdk.d.ts` is ported, except the few that exist only in
TypeScript. It needs Rust 1.89 or newer.

### Changed

- The crate package holds only `src/`, `README.md`, `LICENSE` and
  `CHANGELOG.md`; tests, `parity/` and the journal stay in the repository.
  docs.rs builds with every feature on and labels feature-gated items.
- **Breaking:** every public struct and enum is `#[non_exhaustive]`, and so is
  every enum variant with named fields, so a field or variant TS adds later is
  a minor release. Outside the crate, build these types with their builder,
  with `Default` and field assignment, or with a constructor; match them with a
  wildcard arm. New constructors: `SessionKey::new`,
  `SessionListSubkeysKey::new`, `SessionStoreListEntry::new`,
  `SessionSummaryEntry::new`, `sessions::SessionQueryOptions::new`,
  `sessions::SessionMutationOptions::new`, `MCPTool::new`,
  `McpServerToolPolicy::new`, `PermissionRuleValue::new`,
  `SDKPluginConfig::new`, `SystemPromptFile::new`, `ToolsPreset::new`,
  `TaskBudget::new`, `ElicitationResult::new`,
  `PermissionRequestHookSpecificOutput::new`, `SandboxAwsPair::new`,
  `SandboxCredentialEnvVar::new`, `SandboxCredentialFile::new`,
  `SandboxRipgrep::new`, `ReadRegistryPolicy::new`,
  `ImageSource::{base64, url}`, `MCPContent::{audio, resource_link, resource}`,
  `MCPServerConfig::{stdio, sse, http, sdk}`, `UserDialogResult::completed`,
  `PermissionRequestDecision::{allow, deny}`, `ClaudeSDKError::control_request`
  and `CanUseToolShadowedWarning::new`.
- **Breaking:** `alpha` (`startup`, `prewarm`, `resolve_settings` and the rest)
  is now behind the `unstable-alpha` cargo feature, off by default and outside
  the semver promise: it changes as TS changes its alpha APIs, in minor releases.

- **Breaking:** `prompt_suggestions`, `agent_progress_summaries`, `forward_subagent_text`,
  `per_task_stop_affordance`, `ask_when_auto_mode_cannot_check`, `rapid_followup_preempt`,
  `forward_nested_subagent_tool_calls`, `offers_bypass_switch_back` and `keeps_bypass_held` are
  `Option<bool>`: an explicit `false` is sent as `false` and unset leaves the key out, as TS. The
  builder methods still take `bool`.
- **Breaking:** `settings_delivery` is `Option<Delivery>` (`None` behaves as `Argv`). As TS `Eie`,
  leaving it unset with inline settings or `sandbox`, together with an explicit `cli_path` or a
  custom transport, logs TS's `DeprecationWarning` (`CLAUDE_SDK_SETTINGS_ARGV_DEPRECATED`) once per
  process.
- An empty `cli_path` is treated as unset, as TS treats a falsy `pathToClaudeCodeExecutable`.
- **Breaking:** `CLIConnectionError`, `CLINotFoundError`, `ProcessError`, `ResultError`,
  `alpha::ClaimError` and `ClaudeSDKError::ControlRequest` have a new
  `metadata: Option<Box<ErrorMetadata>>`. Errors TS throws as `TelemetrySafeError` are now
  `ClaudeSDKError::TelemetrySafe` (with TS's `telemetry_message`), no longer `Session` or `Other`:
  invalid session ids in fork, import, delete, archive and the store rename/tag, a missing
  `up_to_message_id`, skill-name rejections and claim-time hook settings.
  `ClaudeSDKError::error_code()` also returns TS `code` (Node's errno name for a failed CLI spawn,
  `ENOTEMPTY` for a session folder delete could not empty).
- **Breaking:** `PermissionUpdate` and `PermissionRuleValue` have a flattened `extra` that keeps
  unknown keys, `null`s and values of another shape. `ToolPermissionContext::suggestions` and
  `PermissionResult::Allow::updated_permissions` are `serde_json::Value`s, passed and sent as
  given, so echoing the suggestions sends what TS sends. `ToolPermissionContext::request` and
  `HookContext::request` hold the request as received; the `can_use_tool` callback runs for any
  `tool_name` and `input`.
- **Breaking:** `control_cancel_request` only fires the handler's signal, as TS
  `handleControlCancelRequest` does: the callback keeps running and its answer is sent. Nothing is
  written after close.
- **Breaking:** `ElicitationRequest` and `UserDialogRequest` decode any request: their fields are
  `Option`s and other values go in `extra`. `ElicitationResult::extra` (`_meta` and other keys)
  is sent as given. `control_{error,success}_response_payload` take an optional request id.
- Control requests are answered whatever their `request_id` (an absent id is left out), as TS
  does. A frame without `request` gets TS's "Cannot read properties of undefined (reading
  'subtype')".
- **Breaking:** `ToolPermissionContext` has the fields TS passes at runtime (`decision_reason_type`,
  `decision_reason_code`, `server_policy_ask_only`, `plan_floor_ask_only`,
  `checked_call_ask_only`, `ask_only_false_cause`, `turn_in_own_words`, `non_blocking`,
  `managed_rules_only`, `no_sandbox`, `protected_file`, `link_outside` (`LinkOutside`),
  `command_reason`, `ask_rule_source`, `tool_warning`, `plugin`, `requires_user_interaction`,
  `server_prompt`, `computer_folder` (`ComputerFolder`)), each behind TS's type check. The
  response's `toolUseID` is the request's value as given. `ControlCallbacks` gains
  `allowed_control_requests`.
- A control request delivered again while its first delivery is in flight (a `reinitialize`
  replay) is skipped, as TS `handleControlRequest` does (the first response was written twice);
  one that arrives after close is skipped. A replayed `can_use_tool` request drops the keys TS
  clears (`server_policy_ask_only`, `plan_floor_ask_only`, `org_ceiling_ask_only`,
  `checked_call_ask_only`, `ask_only_false_cause`, `no_sandbox`, `turn_in_own_words`,
  `call_token`).
- **Breaking:** `ClaudeAgentClient::connect` returns once `initialize` is written, as TS
  `query()`. It waits for and checks the answer only when initialize holds the prompt (a hook set
  to block, or settings or MCP servers sent in initialize); an error answer no longer ends the
  session.
- **Breaking:** `initialization_result`, `supported_commands`, `supported_models`,
  `supported_agents` and `account_info` are async. They wait for the initialize answer and fail
  with its error; `supported_commands` waits for the answer before it uses the latest
  `commands_changed` list. After `disconnect` they keep answering from the last session, as TS
  does after `close`; an answer still pending at close fails with TS's "Query closed before
  response received".
- **Breaking (alpha):** after `SpareProcess::claim`, `initialization_result()` waits for the
  claim's answer and keeps the parked process's answer when the claim is refused or has no
  `initialize`, as TS `claimSession`.
- An empty prompt stream with bidirectional needs keeps stdin open for the run when the initialize
  answer has `resumes_deferred_tool: true`, as TS `sendStream`.
- **Breaking:** error texts and shapes follow TS. `Display` of every `ClaudeSDKError` is the bare
  message (no `IO error: `, `Serialization error: `, `Session error: `, `MCP error: ` or
  `Control request error: {subtype} - ` prefix), and `ResultError` no longer appends
  `(exit code: N)`. `ResultError` gains `api_error`, `api_error_code`, `startup_failure_reason`,
  `startup_failure_label_length` and `resume_failed`; `ProcessError` gains `signal` and
  `resume_failed`; `ControlRequest` gains `refusal_cause`. TS `TypeError`s are the new
  `ClaudeSDKError::TypeError { message, resume_failed }` (was `Other`), and
  `ClaudeSDKError::resume_failed()` reads TS `resumeFailed`.
- **Breaking:** `query()` waits for the initialize answer only when TS `promptHold` applies (a hook
  set to block, settings or MCP servers in initialize); otherwise the prompt follows initialize at
  once and an error answer does not end the query. A failed check or the hold timeout ends the CLI
  at once (TS `closeNow`).
- **Breaking:** prompt streams follow TS `sendStream`: an `update_environment_variables` item is
  skipped with TS's warning (unless `env` names a Claude Desktop entrypoint), a control item is
  TS's `TypeError` (it ends a prompt's session, and fails `stream_input` / `query_stream`), and a
  history item warns once. A prompt stream that panics or fails to write aborts the session with
  TS's "Claude Code process aborted by user"; `stream_input` returns that failure and leaves stdin
  open.
- **Breaking:** transport `close` ends the CLI in the background as TS `shutDown` does (2 s EOF
  grace, SIGTERM, SIGKILL 5 s later) and returns once it exits or after 2 s (TS
  `performCleanup`). `run_client_stream` still returns only after the CLI exits.
- **Breaking:** `ContextUsageCategory::color` is `Option<String>`; `ContextUsageCategory` gains
  `kind` (`ContextUsageCategoryKind`) and `extra`, and `ContextUsageResponse` gains `extra`, so
  the CLI answer is kept as TS returns it.
- **Breaking:** removed the unused `mcp::MCPServerConfig`, `mcp::MCPServerStatus` and
  `mcp::MCPConnectionStatus`; use the `types::` types.
- `rewind_files` sends `dryRun: false` when given; `read_file` returns an answer it cannot decode
  as TS does (unchecked). `set_model(None)` leaves out `model`; `mcp_server_status()` returns the
  bare list (TS `mcpServerStatus`).
- In-process MCP servers follow TS's `Protocol` (`pI`): a message that is not a strict JSON-RPC
  request, notification or response is neither run nor answered (was a Rust-only "Invalid
  JSON-RPC message" error); a reused request id runs again, `notifications/cancelled` stops the
  latest one, and answers are routed by `<server>:<id>` as TS `Query` does.

- Forked to `seidotdev/claude-agent-sdk-rust`. The crate is now `sei-claude-agent-sdk` (import `sei_claude_agent_sdk`), version 0.6.0, `publish = false`.
- Parity target moves from the Python SDK to the TypeScript `@anthropic-ai/claude-agent-sdk`.
- MSRV is 1.89. Removed the unused `tokio-util` dependency.
- Test: `tests/version_probe.rs` checks that `claude --version` runs only when a gated choice needs it, never with `CLAUDE_AGENT_SDK_SKIP_VERSION_CHECK` set (an empty value does not skip) or a custom transport, and that a skipped or unknown version falls back as an old CLI.
- The CLI is spawned with `CLAUDE_CODE_ENTRYPOINT=sdk-ts` and `CLAUDE_AGENT_SDK_VERSION` set to `TS_SDK_PARITY_VERSION`, as TS sends them (it was `sdk-rust` and the crate version, which the CLI does not recognize as an SDK entrypoint). Explicit values in the environment still win.
- A string prompt to `query`, `stream_query`, `SpareProcess::claim` and `WarmQuery::query` is now sent as one text block (`content: [{type: "text", text}]`), as TS 0.3.352 writes it. `ClaudeAgentClient::query` (Rust-only) still sends a plain string.
- **Breaking:** output messages now use the `claude-codes` crate's wire types
  (pinned `=2.1.352`, re-exported as `sei_claude_agent_sdk::claude_codes`).
  `Message` is now `#[non_exhaustive] enum Message { Output(ClaudeOutput),
  Unknown(serde_json::Value) }`. The fork's own output types are gone
  (`AssistantMsg`/`ResultMsg`/... variants, `ContentBlock`, `AssistantContent`,
  `UserContent`, `ServerToolName`, `MessageOrigin`, `SystemInitData`,
  `Task*Message`, `HookEventMessage`, `MirrorErrorMessage`, `RateLimitInfo`,
  `ModelUsage` and their enums); use the `claude_codes` equivalents.
  `MessageResponse::blocks` and `StreamEvent::{RateLimit, ConversationReset}`
  carry `claude_codes` types.
- Parsing: a message whose top-level `type` claude-codes does not know is now
  yielded as `Message::Unknown` (it was dropped). A message that is not an
  object or has no string `type`, or a known type whose payload does not parse,
  is a `MessageParseError` with the raw data. Python parity is dropped: unknown
  content blocks are kept as `ContentBlock::Unknown`, no top-level field copying,
  no lenient coercions, no Python error wording.
  `internal::parser::parse_message_value` now returns `Result<Message>`.
- The SDK's `mirror_error` message is now a `system` message shaped like the
  TypeScript `SDKMirrorErrorMessage` (`key: {projectKey, sessionId, subpath?}`).
- `TokenUsage::total_tokens` is always `input_tokens + output_tokens`.
- **Breaking:** dropped Python-isms. Removed the `ClaudeSDKClient` alias (use
  `ClaudeAgentClient`). `get_server_info()` is now `initialization_result()`
  (TS `initializationResult()`).
- **Breaking:** `skills` no longer implies `--setting-sources=user,project`;
  as in TS, `--setting-sources` is sent only when `setting_sources` is set.
- **Breaking:** hook outputs are sent as returned; the `async_` / `continue_`
  key renaming is gone (write `async` / `continue`, or use the typed outputs).
- **Breaking:** `SystemPromptPreset` and `ThinkingConfig` serialize with TS
  camelCase keys (`excludeDynamicSections`, `budgetTokens`); snake_case input
  is still accepted.
- Prompts sent by `query()` / `query_stream()` carry `session_id: ""`, as TS
  `query()` writes, instead of `"default"`.
- Transcript, fork, title/tag and resume files are written with standard JSON
  (`serde_json`, raw UTF-8) instead of Python's `ensure_ascii` format. Readers
  accept both, and existing files are never rewritten.
- `--max-budget-usd` uses the shortest number form (`1`, not `1.0`). Error
  messages quote values as JSON (`"x"`), not Python `repr`. Titles, tags and
  skill names are trimmed with Unicode whitespace rules (`str::trim`).
- Docs and comments describe the TS SDK, not the Python one.
- **Breaking:** a `user` message (replays included) is now `Message::User(SdkUserMessage)`,
  no longer `Message::Output(ClaudeOutput::User)`. `SdkUserMessage::session_id` keeps the
  string as received (absent, `""`, any string or a UUID, all valid under TS
  `SDKUserMessage`) and serializes it back; `payload` is the `claude_codes::io::UserMessage`
  with `session_id: None`. A non-string `session_id` is a `MessageParseError`.
- Session readers now follow TS 0.3.352, not the Python SDK. One port of TS `Vs`
  reads prompt text for `firstPrompt`, the summary fold, fork titles and the archive
  check. It unwraps `<pasted_content id="…">` blocks, gives `! <cmd>` for
  `<bash-input>`, skips leading tags and interruption notices, reads VS Code
  selections and plugin prompts, and cuts at 200 UTF-16 units. Lite fields use the TS
  scanners: titles and tags only from typed entries, the `custom-title.json` sidecar,
  `relocated` cwd, image or document and cross-session summaries, `Date.parse` for
  `createdAt`, and TS title sanitizing.
- **Breaking:** `fold_session_summary` writes TS's keys (`firstPrompt`, `createdAt`,
  `summaryHint`, ...), so TS reads the summaries. Summaries with the old snake_case
  keys still list and fold.
- Session listing: equal mtimes are ordered by descending session id. The store form
  pages before it reads rows, as TS. `get_session_info_from_store` takes `cwd` from
  the entries only.
- Project paths: `sanitize_path` and its hash count UTF-16 units. NFC is applied
  only on macOS. `git worktree list` runs without hooks, fsmonitor or the
  `ANTHROPIC_`/`AWS_`/`CLAUDE_`/`OTEL_` variables, as TS.
- `import_session_to_store` keys the import by `directory` (else the current
  directory), as TS. It skips unparseable lines and unreadable sidecars instead of
  failing. A sidecar's own `type` now wins over `agent_metadata`.
- Fork timestamps use JS `toISOString` form (milliseconds).
- **Breaking:** `get_session_messages` and `get_subagent_messages` (and their store
  forms) now build the chain as TS `U2` / `aD`: compact boundaries' preserved
  messages and segments, orphaned parallel tool calls, host rows, delivered queued
  commands, trailing queued-command rows, and the message shape TS returns. Past
  5 MiB a transcript is read from its last compact boundary, as TS. A subagent
  chain stops at rows the TS reader drops (`progress`). Where TS rejects (a
  malformed `preservedMessages`), `get_session_messages` returns an error.
  `SessionMessage.extra` holds the fields TS sets beyond `sdk.d.ts`
  (`timestamp`, `is_meta`, `origin`, `tool_result_meta`, ...).
  `SessionQueryOptions` gains `include_fired_prompts` and `include_command_rows`
  (`IncludeCommandRows`), TS `includeFiredPrompts` / `includeCommandRows`.
- Every local session function finds project folders as TS: a folder name cut at
  200 characters counts only when a transcript in it records the path,
  `CLAUDE_CODE_PROJECT_DIR_NAME`, the Linux short name with a SHA-256 suffix.
  Listing drops rows whose recorded `cwd` is another directory with the same
  folder name, and hides a session handed over to one that started. Transcripts
  that are symlinks are not read. Fork skips empty transcripts.
- `Date.parse` for `createdAt` follows V8's legacy parser for strings that are
  not in the ES date-time format, and the ES format reads as V8 does.
- `import_session_to_store` spreads a string or array sidecar as JS does (by
  index), and parses lines and sidecars as `JSON.parse` does.
- Session errors use TS's text: `Invalid sessionId: <id>`, `tag must be non-empty
  (use null to clear)`, and the store messages that name `sessionStore.listSessions`
  and `sessionStore.listSubkeys`. `fork_session` no longer checks that
  `up_to_message_id` is a UUID; an unknown id is "Message <id> not found in
  session <id>", as TS.
- `fork_session` and `fork_session_via_store` build the fork as TS `DY`: rows
  relinked as TS, `up_to_message_id` found along the conversation chain (or as
  a queued command's source) and the cut trimmed at compact boundaries, with
  `state:kept` rows after it; row references in attachments and compact
  boundaries renamed; and the session's ledger lines carried over
  (`hybrid-organization`, `session-owner`, `curious-sprout`, `isolation-latch`,
  `api-request-route`, `atis-latch`, `tools-used`, `data-flow-*`,
  `derived-from`, `relocated`, `history-suppression`). Lines are written as
  `JSON.stringify` writes them; a row without a `timestamp` keeps none.
- `delete_session` deletes as TS `Xie`: `<id>.jsonl.superseded-rc-*` files go
  first, tombstones are written under `<config>/state/deleted-transcripts`, the
  `<id>` folder removal errors instead of failing silently, and leftover `<id>`
  and `<id>.superseded-N` folders are swept.
- The local session functions list git worktrees as TS `qs`: no listing when
  the `git` on `PATH` is macOS's `/usr/bin/git` stub without developer tools
  (TS `jz`), loader variables (`LD_*`, `DYLD_*`) scrubbed as TS `rK`, and on
  Windows git found as TS `az` finds it. Windows network and device paths are
  recognized as TS `So` / `n$` and never resolved.
- `get_session_messages` and `get_subagent_messages` order recovered parallel
  calls with ICU 78.3's root collation (node v26's ICU, Han in radical-stroke
  order) for every string, not only ASCII. New dependencies: `icu_collator`
  and `icu_provider_blob`; the data is built by `parity/collation_data`.

### Added

- Options TS reads at runtime but `sdk.d.ts` does not declare: `append_subagent_system_prompt`,
  `code_running_mcp_tools`, `web_search_isolation_exempt_mcp_servers`, `rapid_followup_preempt`,
  `forward_nested_subagent_tool_calls`, `offers_bypass_switch_back`, `keeps_bypass_held`,
  `workspace_trust` (plus `alpha::ClaimOptions::workspace_trust`), `workload`,
  `args_in_environment`, `disallowed_tools_delivery`, `additional_directories_delivery`,
  `managed_settings_delivery`, `SDKPluginConfig::required_by_organization`, `host_spawn`,
  `on_process_spawned`, `on_process_exit`, `get_oauth_token` and `get_host_auth_token` (with
  `OAuthTokenRequest`, `OAuthTokenAnswer`, `OAuthDeclineReason`, `HostAuthTokenRequest`,
  `HostAuthTokenAnswer`), and `AskUserQuestionConfig::{extended_questions,
  optional_descriptions}`. Initialize carries `agentSdkVersion` for a Claude Desktop entrypoint
  and `sdkMcpServerManifests` on the first request, as TS. An `sdk-url` extra arg keeps settings,
  MCP servers and required plugins on argv, as TS.
- `ErrorMetadata` and `ClaudeSDKError::telemetry_message()`, `error_class()`, `startup_mark()`,
  `startup_mark_age_ms()`, `startup_hooks_open()`: the runtime fields TS 0.3.352 sets on its
  errors (spawn failures, CLI exit, error result, failed control request, initialize timeout,
  claim errors).
- `alpha::startup` and `alpha::prewarm` ask the CLI for start-up marks
  (`CLAUDE_CODE_SDK_READS_STARTUP_MARKS=1`) and report the last `keep_alive` `startup_mark` and
  its age on an `initialize_timeout`, as TS.
- `ClaudeAgentOptions::allowed_control_requests` (TS `allowedControlRequests`): any other control
  request subtype gets "Control request not allowed by this host".
- `ClaudeAgentClient::set_mcp_servers_with_options` with
  `SetMcpServersOptions::connect_in_background` (TS `setMcpServers(servers,
  {connectInBackground})`).
- `SimpleMCPServer::with_tool_policies` (TS `McpSdkServerConfig.tools`, normalized as TS
  `Kdt`/`Dse`), sent in initialize `sdkMcpServerConfigs` and `mcp_set_servers`;
  `set_mcp_servers` replaces the policy of a registered server and keeps its timeout.
- `MCPServerStatus::source`, `MCPToolInfo` `_meta`, the claude.ai proxy config `timeout`, and
  `MCPServerConfig` `timeout`, `alwaysLoad` and `tools`.
- `ClaudeAgentClient::stream_input` (TS `streamInput`: closes stdin when the stream ends).

- `claude-codes` 2.1.352: `ToolResultMeta::parts` (`ToolResultPart`, `ToolResultPartKind`), the
  segments of an AskUserQuestion, Grep, Glob or agent result's text (CLI 2.1.352+).
- `SandboxSettings` has every TS key: `failIfUnavailable`, `filesystem`
  (`SandboxFilesystemConfig`), `credentials` (`SandboxCredentialsConfig`),
  `allowNestedUserNamespaces`, `allowNewRepositories`, `enableWeakerNetworkIsolation`,
  `allowAppleEvents`, `allowManagedExcludedCommandsOnly`, `ripgrep`, `bwrapPath`,
  `socatPath`, and `extra` for unmodeled keys (the TS schema is loose).
  `SandboxNetworkConfig` gains `strictAllowlist` and `tlsTerminate`.
- An allow `PermissionResult` without `updated_input` leaves `updatedInput` out of the
  `can_use_tool` answer on Claude Code 2.1.207 or newer, as TS does; older or unknown
  versions still get the original input, which they require. Sessions with `can_use_tool`
  now probe `claude --version` before spawn.
- Parity with `@anthropic-ai/claude-agent-sdk` 0.3.352:
  `ContextUsageCategory.id` (`ContextUsageCategoryId`);
  `ClaudeSDKError::error_code()` returns `"SESSION_NOT_FOUND"` when
  `rename_session`, `tag_session`, `archive_session`, `unarchive_session` or
  `delete_session` cannot find the session; sandbox settings gain `default`,
  `filesystem.default` and, in `network`, the request
  rules (`allow_read`, `allow_write`, `ask_read`, `ask_write`, `deny_read`,
  `deny_write`), `default`, `applies_to`, `trust_git_over_ssh`,
  `allow_local_ports` and the `tls_terminate` keys `exclude_domains`,
  `only_where_needed` and `extra_ca_cert_paths`.
- Alpha `alpha::startup` / `WarmQuery` and `alpha::prewarm` /
  `SpareProcess` (TS `startup`, `prewarm`). As in TS, `SpareProcess::claim`
  writes the claim and the prompt without waiting for the answer and returns
  the session; `SpareProcess::claimed()` settles with the claim's answer or a
  `ClaimError` (`not_a_spare`, `cwd_not_found`, ..., `spare_exited`,
  `spare_closed`, `settings_not_applied`, `option_not_applied`), and a
  refused claim's prompt gets the CLI's `not_claimed` error result.
  `SpareProcess::exited()` resolves when the process exits. A refused,
  closed or dropped spare leaves no process or parking directory behind.
  `claim` and `WarmQuery::query` take a `QueryPrompt`, as TS takes
  `string | AsyncIterable<SDKUserMessage>`: a string is a single user turn
  (stdin closes once the run ends, so the process exits); a
  `QueryPrompt::messages` stream keeps stdin open while it yields and closes
  it once the stream has ended and the run is over. `QueryPrompt` now also
  converts from `UserMessageInput` and content blocks (one user message).
  As in TS, `startup` counts at most `initialize_timeout_ms` (default 60000,
  no longer `CLAUDE_CODE_STREAM_CLOSE_TIMEOUT`) while the CLI initializes;
  without a value, time in which the CLI reports a SessionStart or Setup
  hook running is not counted, for at most 10 minutes. The timeout error
  says how long was not counted and which hooks were running.
- Alpha `alpha::match_denied_models` and `alpha::filter_escalating_default_mode`.
- Alpha `alpha::resolve_settings` (TS `resolveSettings`): file tiers with the
  CLI's per-source filtering, a remembered checkout root's local
  restrictions, and the policy tier (server-managed settings, macOS MDM
  profile, Windows registry, managed file and drop-ins, `managed_settings`,
  `managed_settings_override`, `read_registry_policy`), with
  `machine_policy.did_not_load`. Settings files are checked against the
  CLI's settings schema (extracted statically from the TS bundle; a file
  that fails does not load); `managedSourcesBehavior: "merge"`, WSL's
  inherited Windows policy, the cloud cowork session's held managed files
  and TS's 30-minute process-wide MDM read cache are ported. Managed
  documents (managed files, MDM, server-managed settings, `managed_settings`,
  the override) are read with the CLI's policy-tolerant schema: a field that
  fails is dropped, a lock reads as its restrictive value, a list keeps its
  valid entries, and a document of substitutes only binds beside the next
  source instead of winning.
  New dependencies: `sha2` (checkout markers), `url` (schema URL checks),
  `regress` (credential-mask `extract` and marketplace `hostPattern` /
  `pathPattern` patterns, checked with ECMAScript syntax as `new RegExp`).
  Merged admin tiers re-pair
  `sandbox.credentials.awsPairs` as TS does: a lower tier's AWS names stay
  suppressed. Cloud sessions: an allow-list only a held managed file sets
  gives way to the host's (TS `heldInTheHostsPlace`). Every admin tier's lock
  switches bind the host, a managed `remoteControlAtStartup: false` keeps a
  server from turning Remote Control on, and under WSL a registry read that
  did not load reads no managed file.
- `ClaudeAgentClient::set_mcp_servers` (TS `setMcpServers`): sends
  `mcp_set_servers` and returns `McpSetServersResult`. The in-process server
  table is now behind an `RwLock` (DECISIONS Q9); as TS it changes before the
  request and a running tool call finishes on its server.
- SDK MCP extras: `SdkMcpTool::search_hint` / `always_load` (TS `tool()`
  `searchHint` / `alwaysLoad`, sent in `_meta`), and
  `SimpleMCPServer::with_instructions` / `with_always_load` / `with_timeout`
  (TS `createSdkMcpServer` `instructions` / `alwaysLoad` / `timeout`; the
  timeout goes in initialize `sdkMcpServerConfigs`).
- `sessions::archive_session` / `unarchive_session` (TS `archiveSession` /
  `unarchiveSession`): a `<session>/archived.json` mark beside the transcript;
  the transcript is never touched. `SDKSessionInfo.archived` reports it (a
  human prompt sent after the mark reads as unarchived).
- `ListSessionsOptions.include_programmatic` (TS `includeProgrammatic`,
  default `true`) and `SessionQueryOptions.include_system_messages` (TS
  `includeSystemMessages`). **Breaking:** `get_session_messages_from_store`
  takes an `include_system_messages` argument.
- TS constant lists: `BUILTIN_TOOL_NAMES`, `LEGACY_TOOL_NAME_ALIASES`,
  `EXIT_REASONS`, `USAGE_LIMIT_ERROR_PREFIXES`, `ORG_POLICY_LIMIT_PREFIXES`,
  `USAGE_WARNING_PREFIXES`, `USAGE_TRANSITION_PREFIXES`.
- `TS_SDK_PARITY_VERSION` (`"0.3.352"`): the `sdk.d.ts` version this crate tracks.
- `parity/sdk.d.ts` (the exact 0.3.352 file) and `parity/CHECKLIST.md`: one
  row per TS `Query` method, `Options` field, hook event, incoming control
  request, top-level export and `SDKMessage` member, with its Rust mapping,
  status and verifying test.
- `parity/ported_sources.json` and `parity/check_ported_sources.mjs`: a
  fingerprint of each TS function and constant table that `src/alpha` ports by
  hand (240 entries, found in the bundle by a string or code anchor, not by
  minified name). Each entry also has a `deep` fingerprint over every
  declaration it uses, transitively. The check exits 3 naming each entry whose
  source or callees changed, or that is missing or ambiguous; `--against
  <old-package-dir>` names the changed declarations; `--update` rewrites the
  baseline. The daily sync
  runs it on every new TS version, so a change to hand-ported logic is noticed
  even when `sdk.d.ts` does not change. `parity/bundle.mjs` holds the acorn
  parsing and fingerprint code it shares with `extract_settings_schema.mjs`.
- GitHub Actions CI: fmt, clippy `-D warnings`, tests, MSRV check.
- CLI-flag options from TS: `project_config_root` (`--project-config-root`),
  `agent` (builder `main_agent`, `--agent`), `debug` / `debug_file`,
  `persist_session` (`false` sends `--no-session-persistence`),
  `allow_dangerously_skip_permissions`, `permission_prompts` (`Host`/`None`),
  `managed_settings` (`--managed-settings <json>`), `tool_config`
  (`askUserQuestion.previewFormat`, sent as
  `CLAUDE_CODE_QUESTION_PREVIEW_FORMAT`), `SDKPluginConfig::skip_mcp_discovery`
  (`--plugin-dir-no-mcp`), and the `AgentDefinition` fields
  `critical_system_reminder_experimental`, `auto_compact_window`,
  `omit_claude_md`, `observer`, `observer_message`.
- Initialize-request options from TS: `title`, `plan_mode_instructions`,
  `tool_aliases` (builder `tool_alias`), `prompt_suggestions`,
  `agent_progress_summaries`, `per_task_stop_affordance`,
  `ask_when_auto_mode_cannot_check`, `jsonSchema` (from a `json_schema`
  `output_format`, also kept on `--json-schema`), and the block-list system
  prompt (`SystemPrompt::Blocks`, `SystemPromptText::Blocks`,
  `SYSTEM_PROMPT_DYNAMIC_BOUNDARY`), which goes in initialize `systemPrompt`
  with no `--system-prompt` flag.
- `mcp_servers_delivery`, `settings_delivery` and `plugin_delivery`
  (`Delivery::{Auto, Argv, Initialize}`). Defaults follow TS `vU`, gated by
  CLI version (DECISIONS Q7, Q13): `Auto` for MCP servers (initialize on
  Claude Code 2.1.326+, argv on an older or unknown CLI), `Argv` for
  settings and plugins. In initialize mode a raw `mcp_servers_config` stays on
  argv. As TS, unconfirmed `settings_applied` (or a CLI that does not
  report `mcp_servers_applied`) ends the session; unloaded servers or
  plugins only warn.
- Builder `settings_json(serde_json::Value)`.
- TS validation guards: `fallback_model` equal to `model`, `persist_session =
  false` with `session_store`, and a non-object `managed_settings` fail before
  spawn.

- **Breaking:** `ClaudeAgentOptions::env` is now `Option<HashMap<String,
  String>>` and, as TS `env`, replaces the CLI's environment instead of being
  merged into it (DECISIONS Q6). `None` inherits this process's environment.
  Start from `std::env::vars()` to keep it; the builder's `env_var` does that
  on its first call. `CLAUDE_CODE_ENTRYPOINT` and `CLAUDE_AGENT_SDK_VERSION`
  are now set only when absent. Without an explicit `env`, the inherited
  `CLAUDE_CODE_QUESTION_EXTENDED`, `CLAUDE_CODE_QUESTION_OPTIONAL_DESCRIPTIONS`
  and `CLAUDE_CODE_AGENT_PROGRESS_SUMMARIES` are dropped, as TS does. A bare
  `cli_path` name is resolved on this process's `PATH` before spawn.

- **Breaking:** `SystemPromptCustom::prompt` is now `SystemPromptText`
  (`Text(String)` or `Blocks(Vec<String>)`); `SystemPromptCustom::new` still
  takes a `&str` or `String`. `SystemPrompt` gains a `Blocks` variant.
- stdio/SSE/HTTP MCP servers reach the CLI in the initialize request by
  default, as TS, when `claude --version` reports 2.1.326 or newer; an older
  or unknown CLI (or `CLAUDE_AGENT_SDK_SKIP_VERSION_CHECK`, or a custom
  transport) gets them on argv.

- `Query` control methods on `ClaudeAgentClient`, each sending the TS
  subtype and payload and returning a typed result (`types::control`):
  `set_mcp_permission_mode_override`, `set_max_thinking_tokens`,
  `apply_flag_settings`, `update_settings`, `reinitialize`,
  `supported_commands` (follows `commands_changed`), `supported_models`,
  `supported_agents`, `account_info`,
  `usage_experimental_may_change_do_not_rely_on_this_api_yet`, `read_file`
  (`None` on any failure, as TS `null`), `reload_plugins`, `reload_skills`,
  `reload_output_styles`, `seed_read_state`, `read_mcp_resource` and
  `background_tasks`.
- `reinitialize` answers the permission requests the CLI replays in an
  initialize response (`pending_permission_requests`). A control request
  delivered again while its first delivery is in flight runs no second
  callback and gets the first one's response (DECISIONS Q9); the in-flight
  table is emptied on completion, `control_cancel_request` and disconnect.
- `ClaudeSDKError::ControlRequest` carries the CLI's `error_code` (also
  `ClaudeSDKError::error_code()`), e.g. `reload_plugins_busy`.

- **Breaking:** control methods return what TS returns: `interrupt` the
  `InterruptReceipt` (`None` on older CLIs), `set_permission_mode` the mode in
  effect, `rewind_files(id, dry_run)` the `RewindFilesResult`,
  `get_context_usage(detail)` takes the TS `detail`, and
  `initialization_result()` returns a typed `InitializationResult` (unmodeled
  keys in `extra`).
- **Breaking:** control requests other than the connect-time `initialize` no
  longer time out after 60 s; as TS, they wait for the answer or the end of
  the session. Dropping the call's future sends `control_cancel_request`.
- In-process MCP server names now always go in the initialize
  `sdkMcpServers`, as TS, and never on `--mcp-config` (they went on
  `--mcp-config` as `type: "sdk"` entries when MCP delivery was argv).
- **Breaking:** typed hooks cover all 35 TS `HOOK_EVENTS`. `HookEvent` has a
  variant per event plus `Other(String)` (no longer `Copy`); `HOOK_EVENTS`
  lists the names. `HookInput` has a typed struct per event plus
  `Unknown(Value)` for an unknown event; each struct keeps unmodeled keys in
  `extra`. `BaseHookInput` gains `agent_id`, `agent_type`, `model` and
  `context_window`; the per-event `agent_id`/`agent_type` fields of
  `PreToolUse`, `PostToolUse`, `PostToolUseFailure` and `PermissionRequest`
  moved there. Tool inputs gain `mcp_server`; `UserPromptSubmit` gains
  `source`, `session_title`, `attachments`; `PermissionRequest`
  `permission_suggestions` is `Vec<PermissionUpdate>`.
- **Breaking:** hook outputs: `PermissionRequestHookSpecificOutput.decision`
  is a typed `PermissionRequestDecision`; new `Setup` and
  `PreSkillShellCommand` specific outputs; `PostToolUse` gains
  `classifier_context`; `SyncHookJSONOutput` gains `terminal_sequence`;
  `HookDecision` gains `Approve`.
- **Breaking:** `can_use_tool` gets every public TS context field:
  `ToolPermissionContext` gains `signal` (`AbortSignal`), `mcp_server`,
  `default_to_no`, `auto_mode_unchecked`, `suppress_always_allow_rule`,
  `request_id` and `matched_ask_rule`. `PermissionResult::Allow`/`Deny` gain
  `decision_classification` (`PermissionDecisionClassification`), and
  `PermissionResult::NoResponse` (TS `null`) writes no response. The
  response now carries the request's `toolUseID`, as TS. The missing-callback
  error text gains TS's final period.
- `on_elicitation` (TS `onElicitation`) answers `elicitation` control
  requests with an `ElicitationResult`; without it every elicitation is
  declined (`{"action": "decline"}`), as TS. Before, Rust answered an error.
- `on_user_dialog` and `supported_dialog_kinds` (TS `onUserDialog`,
  `supportedDialogKinds`): the kinds go in the initialize request, and
  `request_user_dialog` requests reach the callback (`UserDialogRequest` to
  `UserDialogResult`). Without a callback, as TS, no answer is written.
  Kinds without a callback fail at option intake, as TS. `reinitialize` also
  answers the dialogs replayed in `pending_user_dialog_requests`.
- Both callbacks get `ControlRequestOptions` (`signal`, `request_id`) and
  may return `None` (TS `null`) after answering out-of-band.
- **Breaking:** the `CanUseToolFuture` type alias is gone; the three
  callback types (`CanUseToolCallback`, `OnElicitationCallback`,
  `OnUserDialogCallback`) share one definition.
- Incoming control requests answer as TS: an unknown subtype's error carries
  `error_code: "unsupported_request"`; `oauth_token_refresh`,
  `host_auth_token_refresh` and `remote_control_work_secret` get TS's
  missing-callback errors; `remote_tool_call`, `remote_plumbing_call`,
  `remote_tools_probe` and `remote_tools_reannounce` get no answer.
  `keep_alive` frames no longer reach the message stream.
- `HookContext` gains `signal`. An `AbortSignal` fires when the CLI sends
  `control_cancel_request` for the request or the session closes.

### Fixed

- The CLI-version gate (DECISIONS Q7, Q13, Q17) is back: `Delivery::Auto` (the
  `mcp_servers_delivery` default), the `claude --version` probe, and the original input in
  an allow without `updated_input` for a CLI older than 2.1.207 or of unknown version. The
  newer delivery options are gated at their verified cutoffs: `managed_settings_delivery`
  2.1.323, `disallowed_tools_delivery` 2.1.327, `additional_directories_delivery` 2.1.336;
  `Auto` uses initialize from the cutoff, and an explicit `Initialize` fails before spawn on
  an older CLI. `required_by_organization` plugins go in initialize only on 2.1.326 or newer.
- Sandbox path forms on Windows use node's `path.win32` rules (TS `Xoe`/`Joe`), and the home
  directory follows libuv (`HOME`, else `USERPROFILE`).
- CLI output lines are read as `JSON.parse` reads them: any nesting depth, numbers as the double
  JS reads (out-of-range numbers become ±Infinity, written back as `null` as `JSON.stringify`
  does), JS key order. A lone surrogate escape no longer drops the frame: it becomes U+FFFD where
  the value reaches a caller (a Rust `String` cannot hold it), and is kept where TS writes the text
  back (keychain merge, resume settings and credentials, `--settings` sandbox merge).
- The error result follows TS `ph.readMessages` (its text, the frames that keep or clear it, and
  the replacement of any reader error). A result with a malformed `errors` ends the reader with
  V8's `TypeError`. A request the closed session never answers fails with TS's "Query closed
  before response received"; `reinitialize` on an ended session fails as TS `initialize`.

- An inherited `CLAUDE_AGENT_SDK_VERSION` (set by an outer SDK session) no longer reaches the
  CLI: the CLI gets this crate's version, as TS does. An explicit `env`/`env_var` value still wins.
- `thinking` `enabled` without a budget now sends `--thinking adaptive` (it sent
  nothing), and `max_thinking_tokens = 0` sends `--thinking disabled` (it sent
  `--max-thinking-tokens 0`), as TS does.
- Credential-mask `extract` and marketplace `hostPattern` / `pathPattern`
  patterns are checked with an ECMAScript parser (`regress`) instead of
  `fancy-regex`: JS-only forms such as `\q`, `\c`, `\1` without a group and
  `[^]` now pass, and non-JS forms such as `(?i)a`, `(?P<n>a)`, `a{2,1}` and a
  duplicated group name now fail, as with TS's `new RegExp(pattern)`.
  Without the `u` flag the check also reads the pattern as UTF-16 code units
  and applies the Annex B rules: `[😀-😁]`, `[\u{1F600}-\u{1F601}]`,
  `\u{2}{3}` and a quantified `\b` or `\B` now fail, as in JS.
- Alpha `resolve_settings` now follows the pinned CLI in five places it
  approximated: a managed document's `hooks` survive a fatal hook entry when
  the rest passes the schema; a marketplace git URL's wildcard is checked on
  the normalized URL; MDM documents carry the plist or registry-key name that
  seeds repaired AWS pair names; a plist `plutil` rejects ends the walk unless
  it lints; and a cloud session decides which managed files the account
  could change by mode bits, links and a walk from `/` (not by `access(2)`
  alone).
- Alpha `resolve_settings`: in a cloud session, a managed file reached through
  a link now has its place judged as TS `wu` does. A path or link text that
  names a network share (`/net/<host>`, `/Network/Servers/<host>`, macOS
  `/Network`, UNC `//server/share`, `\??\`, `/.vol`, but not
  `//wsl$/<distro>`) is a network path; a link whose text climbs with `..`, a
  name that cannot be read, or a managed folder on a share leaves the file
  unverified, so it is held. Before, the link was resolved with `realpath`
  alone.
- Session-store resume follows TS `kie` / `lft` (it followed the Python SDK).
  **Breaking:** `continue_conversation` resumes the newest listed session as
  is (a sidechain is no longer skipped). The temp tree is
  `<tmpdir>/claude-resume-<uuid>/.claude/claude-resume-<8 hex>` (new
  `MaterializedResume::root`, removed with TS's retries); the CLI also gets
  `CLAUDE_SECURESTORAGE_CONFIG_DIR`, and the project key honours
  `CLAUDE_CODE_PROJECT_DIR_NAME` (TS `zn`). Store errors pass through and
  timeouts use TS's text (`SessionStore.load() timed out after <ms>ms for
  session <id>`). An unreadable credentials file, or a failed write of it,
  now fails the resume. Redaction also drops the refresh token of
  `hybridOauth` and of a cloud-bound `hybridGatewayIdp`, and the whole
  `chatHistoryOauth`; a falsy `refreshToken` stays. The resume also copies
  `.config.json`, `.claude-<env>-oauth.json` and `state/hybrid-settings*.json`;
  `.claude.json` keeps its mode; `additionalMarketplaces` is stripped from
  settings. A subagent subpath is checked as TS `Zpt` does (lexically: `.`
  segments pass). Files are written with `JSON.stringify` output. On macOS the
  Keychain read uses TS's service name (`gie`), account (`mie`) and merges an
  encrypted overflow item (`hie`/`pie`/`cie`; new `aes-gcm` dependency).
- The transcript mirror follows TS `dT`: its byte threshold counts UTF-16 units
  of `JSON.stringify(entries)`, an empty frame is still appended, a timeout is
  reported as `SessionStore.append() timed out after <ms>ms for <filePath>`
  and not retried, and the projects folder is not NFC-normalized (TS `vU`).
  A session store with a custom transport logs TS's warning.
- `file_path_to_session_key` strips one `.jsonl` suffix, not every one (TS
  `AU`).
- `InMemorySessionStore` lists in insertion order, keys summaries as TS does,
  and keeps mtimes rising across `clear()` (TS `fP`).
- **Breaking:** option-validation errors use TS's messages and order (TS
  `pse`); an empty `resume` no longer satisfies the `continue` check.
- **Breaking:** removed `PermissionUpdate::to_dict` / `from_dict`. `can_use_tool`
  `updated_permissions` are sent as they serialize, as TS sends the result as
  given: no validation, no `"session"` default, no all-or-nothing drop. A
  suggestion that does not decode is skipped. Added
  `PermissionUpdateDestination::CliArg`.
- `CanUseToolShadowedWarning` follows TS `kpt` (rule and text); `skills` adds
  no implicit `Skill`.
- Initialize leaves out `hooks` when there are none and a matcher's `matcher`
  when unset; `sdkMcpServerConfigs` sends only a positive timeout;
  `hook_on_failure_supported` must be exactly `true`; the hook-guard errors use
  TS's texts. A hook callback's value is sent as is. Control request ids follow
  TS.
- `query` waits for initialize as TS does: 660 s only with a blocking hook or
  initialize-delivered settings, otherwise no limit.
  `CLAUDE_CODE_STREAM_CLOSE_TIMEOUT` is no longer read.
  `ClaudeAgentClient::connect` uses a fixed 60 s (TS `startup()`'s default).
- **Breaking (in-process MCP):** `mcp_message` and the in-process server answer
  as TS `pP`/`CX`/`pI`: an unknown server is a control error, a non-request is
  acknowledged, a cancelled request gets no answer, capabilities are
  `{tools:{}}`, `tools/*` without tools is "Method not found", protocol
  `2024-10-07` is accepted, `MCP error -32602` texts, and tool content keeps
  its MCP shape. `answer_mcp_control_request` returns
  `Result<Option<Value>, String>`; removed `answer_mcp_message`,
  `MISSING_SERVER_OR_MESSAGE` and `REQUEST_CANCELLED`.
- Removed the dead `internal::protocol` and `internal::message_parser` modules.
- **Breaking:** argv matches TS 0.3.352 `nU.initialize`: TS order,
  `--flag=value` tokens, `tR` splitting (a value joins with `=` only when it
  starts with `-` and has two or more characters), JS number formatting, and
  `JSON.stringify` for `--json-schema`, `--managed-settings` and
  `--mcp-config`. `extra_args` behave as a JS object and `settings` follows
  them. `continue_conversation` with a `session_store` no longer sends
  `--continue`. Skill names are checked as TS `ydt`; a duplicate skill gives a
  duplicate rule. Plugin type is checked only on the argv path. Removed the
  non-TS Windows metacharacter rejection.
- **Breaking:** every system prompt except `system_prompt_file` goes in
  initialize (`systemPrompt` / `appendSystemPrompt`, `[""]` when unset), never
  as `--system-prompt` or `--append-system-prompt`.
- **Breaking:** `sandbox` merges into `settings` as TS `eR` does. A settings
  file path with `sandbox` is an error ("Cannot use both a settings file path
  and the sandbox option…"), and invalid inline JSON gives "Invalid JSON
  provided to the settings option.".
- The "MCP servers not loaded" warning fires only on the first initialize.
- **Breaking:** the subprocess transport follows TS `nU`. The `stderr` callback
  gets raw chunks, not lines, and stderr is always piped. `ProcessError`
  messages are TS's (`Claude Code process exited with code N. stderr: …`,
  `terminated by signal SIGTERM` with `exit_code: None`) with a redacted
  stderr tail, and `Display` is the message alone.
- **Breaking:** removed the Python-era `user` and `max_buffer_size` options.
- Stdout lines that do not parse as JSON are skipped instead of ending the
  stream; any JSON value is a frame; an unterminated last line is dropped.
- The CLI environment follows TS: `CLAUDECODE` and an inherited entrypoint pass
  through, no `PWD`, `NODE_OPTIONS` removed, `DEBUG` from
  `DEBUG_CLAUDE_AGENT_SDK`, `BUN_ENABLE_CRASH_REPORTING=0`, an empty
  entrypoint or version replaced, OTel fields injected without a span.
- `close()` gives the CLI 2 s to exit on EOF only after input was sent, then
  SIGTERM, then SIGKILL 5 s later. Writes after `close_input` are dropped.
  Spawn failures use TS's texts; a missing `cwd` is reported by the failed
  spawn.

## [0.5.1] - 2026-11-26

### Fixed

- Restored the supervised spawned-stream API from 0.4.1, which 0.5.0
  dropped: `ClaudeAgentClient::spawn_stream_message_supervised`,
  `ClaudeAgentClient::run_client_stream`, `SpawnedStream` and
  `SpawnedStreamCleanup` (`wait_for_cleanup`). It is rebuilt on the 0.5.0
  runtime. `spawn_stream_message` now delegates to it.
- A spawned stream now stops as soon as its receiver is dropped, even while
  the CLI is idle. Before, it noticed only when the next message arrived. It
  always disconnects, which ends and reaps the CLI child.
- An abandoned spawned stream (receiver dropped mid-turn) now ends the CLI
  at once: SIGTERM, then SIGKILL, without the 5 s stdin-EOF grace period of a
  graceful close. A turn that completes still closes gracefully.

### Added

- `Transport::abort`, with a default that calls `close`, so existing custom
  transports are unaffected. The subprocess transport overrides it to signal
  the CLI without waiting for it to exit on stdin EOF.
- `SdkMcpTool::validate_input(false)` skips the input-schema check before
  the handler runs. Use it for handlers that accept or repair arguments
  outside their advertised schema (the MCP Python server's
  `validate_input=False`). Validation stays on by default.

## [0.5.0] - 2026-11-26

Full upstream parity pass against the Python `claude-agent-sdk` **v0.2.189**
(`anthropics/claude-agent-sdk-python`, commit `6c1b03f`), up from v0.2.106.
Covers the whole public surface (the parity audit reports 0 missing
symbols) plus wire and behavior compatibility: CLI argv and env, the
initialize and control protocol, message parsing, sessions, and SDK MCP.
Verified against Claude Code CLI 2.1.332.

### Added

- **Runtime:** a background reader/router (`internal/runtime.rs`).
  - Control requests (`can_use_tool`, `hook_callback`, `mcp_message`) are
    answered concurrently, each in its own task.
  - Control responses no longer drop interleaved messages.
  - `control_cancel_request` aborts in-flight handlers.
  - stdin is written from a dedicated task, so a large prompt can't deadlock
    against a full stdout pipe.
- **Streaming receive:** `receive_messages()` / `receive_response()` return a
  `MessageStream`. New `collect_messages()` / `collect_response()` helpers, and
  `stream_query` / `QueryPrompt` for one-shot streaming queries.
- **stdin run-end semantics** match Python: stdin stays open while hooks,
  `can_use_tool`, SDK MCP servers or deferring background tasks need it, until
  the session reports `idle`.
- **Errors:** `ResultError` (`ClaudeSDKError::Result`) carries the real error
  result text and payload. It replaces the trailing `ProcessError` after an
  `is_error` result.
- **Messages:**
  - `ConversationResetMessage` (`conversation_reset`).
  - `MessageOrigin` / `MessageOriginKind` / `TaskNotificationOriginSubkind`
    on user and result messages.
  - `ResultMessage.terminal_reason`.
  - `user_message_uuid(s)` on assistant, result and stream-event messages.
  - Typed `ModelUsage`.
  - `SystemInitData` and related types (`SystemInitMcpServer`/`Plugin`/
    `PluginError`, `FastModeState`, `FastModeDisabledReason`).
  - Unknown content blocks are skipped instead of failing the message.
- **Hooks:**
  - All 21 typed `*HookSpecificOutput` structs, `HookJSONOutput`
    (Sync/Async), `HookEvent`, `HookEffort`, `BackgroundTaskSummary` and
    `SessionCronSummary`.
  - New hook input fields.
  - `HookMatcher::on_failure` (fail-closed hooks are validated on initialize).
- **Permissions:**
  - Typed `PermissionBehavior` / `PermissionUpdateDestination` /
    `PermissionUpdateType`.
  - Permission updates are sent in the shape the CLI accepts.
  - `CanUseToolShadowedWarning` (logged when `allowed_tools` or
    `bypassPermissions` shadow `can_use_tool`).
  - `can_use_tool` now works with string prompts.
- **Options:**
  - New: `client_app` (with a derived default app label), `verbatim_prompts`,
    `forward_subagent_text`, `resume_session_at`, `resume_drops_turn`,
    `SystemPromptCustom`, and `SystemPromptPreset.snapshot` (sent as
    `systemPromptSnapshot`).
  - `ThinkingDisplay` and `AgentEffort` are typed.
  - Sandbox `ignoreViolations` is now a command-pattern map.
  - Skill names are validated.
- **SDK MCP:**
  - Async tool handlers (`async_tool`, `SdkMcpToolResult`) and custom
    `SdkMcpServer` implementations (`sdk_mcp_custom_server`).
  - Arguments are validated against the input schema.
  - JSON-RPC handling and content conversion match Python (ping,
    notifications, protocol negotiation).
- **Sessions:**
  - Python-shaped `SDKSessionInfo` / `SessionMessage`.
  - `get_session_messages` returns every parallel tool call and result, and
    follows the conversation chain.
  - Subagent `parent_tool_use_id` is recovered.
  - The user's `settings.json` is seeded into the temp config dir on
    SessionStore resume.
  - Store capability probes (`supports_list_session_summaries`,
    `supports_list_subkeys`).
- `Transport`, `SubprocessCLITransport` and `TransportOptions` are exported at
  the crate root.
- The README examples are compiled as doctests.

### Changed (breaking)

- **Client API**
  - `receive_messages`/`receive_response` return streams, not `Vec`s.
  - `stream_message` returns as soon as the prompt is written.
  - Client methods take `&self`.
  - `get_server_info` returns `Result<Option<&Map>>`.
  - `connect_with_stream` requires `'static + Send` streams.
  - Client prompts use session id `"default"` and include
    `parent_tool_use_id: null`.
- **Queries**
  - One-shot queries read until stdout EOF, not just to the first result.
  - Streamed messages no longer get a `session_id` injected.
- **Messages**
  - Status and error enums are open (`Other(String)`).
  - New fields on several `Message` variants, and a new
    `Message::ConversationResetMsg` variant.
  - Result durations and turn counts are `i64`.
  - Task message keys are serialized in snake_case.
- **Errors**
  - `Display` shows the bare upstream wording with no category prefix.
  - `CLINotFoundError.cli_path` is `Option<String>`.
  - `CLIJSONDecodeError` keeps the full line.
  - `ProcessError` text is `Command failed with exit code N`.
- **Options**
  - `extra_args` is an ordered `Vec<(String, Option<String>)>`.
  - The system prompt setters are mutually exclusive (last one wins).
  - argv order and formatting follow Python (e.g. `--resume=<id>` and
    `--session-id=<id>` as single tokens).
  - The child env is rebuilt (`CLAUDECODE` filtered, OTEL scrubbed,
    `CLAUDE_CODE_SDK_READS_SESSION_STATE=1`).
  - stderr is piped only when a callback is set.
  - `options.user` is applied.
  - Settings that can't be loaded alongside a sandbox fail closed.
  - The `claude -v` pre-spawn check is replaced by a check on the version in
    the init message.
- **Process shutdown:** stdin EOF, then wait 5s, then SIGTERM, then SIGKILL.
- **Hooks and permissions**
  - `HookMatcher` and several hook input structs have new fields.
  - `PermissionUpdate` fields are typed enums.
- **SDK MCP**
  - Tool annotation hints are `Option<bool>`.
  - `SimpleMCPServer::call_tool` is async and returns `SdkMcpToolResult`.
  - The MCP content key is `mimeType`.
- **Sessions**
  - `list_sessions`/`get_session_info`/`get_session_messages` return the
    Python shapes; invalid ids give empty results instead of errors.
  - `rename_session` writes `custom-title`.
  - Tags are NFKC-sanitized.
  - `delete_session` errors when the session is missing.
  - Session ids must be hyphenated UUIDs.
- **Types**
  - `ThinkingConfig.display` is `Option<ThinkingDisplay>`.
  - `AgentDefinition.effort` is typed.
  - `SandboxIgnoreViolations` is a map.
- **Serialization:** `serde_json` `preserve_order` is enabled, so map key order
  matches Python dict order.

### Fixed

- Stdout decoding: multi-byte UTF-8 split across reads, NDJSON framing, and a
  truncated tail at EOF.
- A first-prompt summary truncation panic on multi-byte text.
- Local `get_subagent_messages` dropping real subagent messages.
- A flaky ETXTBSY in tests; spawn now retries briefly on "Text file busy".

## [0.4.0] - 2026-06-22

### Added

- Image (multimodal) prompt input. New public types in `types::messages`
  (re-exported at the crate root):
  - `UserMessageInput` — either `Text(String)` or `Blocks(Vec<InputContentBlock>)`.
  - `InputContentBlock` — `Text { text }` or `Image { source }`.
  - `ImageSource` — `Base64 { media_type, data }` or `Url { url }`, with
    `ImageSource::from_data_url` to parse `data:<mime>;base64,<payload>` URLs.
- A user message's `content` is now serialized as a JSON string for text-only
  prompts, or as a content-block array (text + images) for multimodal prompts.

### Changed

- **Breaking:** the streaming/query entrypoints (`spawn_stream_message`,
  `stream_message`, `query`, `query_with_session_id`, `connect_with_prompt`,
  `send_message`) now accept `impl Into<UserMessageInput>` instead of
  `impl Into<String>`. `String` and `&str` callers are unaffected; callers
  passing other `Into<String>` types must convert to `String`/`UserMessageInput`.

## [0.3.1] - 2026-06-22

### Added

- End-to-end test coverage (all `#[ignore]`d; require an authenticated `claude`
  CLI and incur API usage):
  - `tests/e2e_tool_use.rs` — in-process SDK MCP tool dispatch, built-in Bash
    tool execution, `get_mcp_status` control round-trip, and interactive
    multi-turn context retention.
  - `tests/e2e_web_tools.rs` — built-in `WebSearch` and `WebFetch` tool
    invocation with live result round-tripping.

### Notes

- No library/runtime changes; this release only adds opt-in e2e tests, so it is
  API-compatible with `0.3.0`.

## [0.3.0] - 2026-06-22

Upstream parity pass against the Python `claude-agent-sdk` **v0.2.106**
(`anthropics/claude-agent-sdk-python`).

### Added

- `EffortLevel` enum (`low` / `medium` / `high` / `xhigh` / `max`) mirroring the
  upstream `EffortLevel` literal, serialized to the bare CLI string for
  `--effort`.
- `ServerToolName` enum for server-side tool names (`advisor`, `web_search`,
  `web_fetch`, `code_execution`, `bash_code_execution`,
  `text_editor_code_execution`, `tool_search_tool_regex`,
  `tool_search_tool_bm25`). Deserializes forward-compatibly: unknown names are
  preserved in `ServerToolName::Other` instead of failing to parse.
- Typed hook input/output payloads matching the Python type surface:
  `HookInput` (discriminated on `hook_event_name`), `BaseHookInput`, and the
  per-event `PreToolUseHookInput`, `PostToolUseHookInput`,
  `PostToolUseFailureHookInput`, `UserPromptSubmitHookInput`, `StopHookInput`,
  `SubagentStopHookInput`, `PreCompactHookInput`, `NotificationHookInput`,
  `SubagentStartHookInput`, `PermissionRequestHookInput`; plus hook-specific
  outputs `PostToolUseFailureHookSpecificOutput`,
  `NotificationHookSpecificOutput`, `SubagentStartHookSpecificOutput`, and
  `PermissionRequestHookSpecificOutput`. The hook callback itself stays generic
  over `serde_json::Value`.
- `task_updated` lifecycle system message: `TaskUpdatedMessage`,
  `TaskUpdatedStatus`, `TERMINAL_TASK_STATUSES`, and `is_terminal_task_status`.
  The parser derives `status` from `patch.status` and parses defensively.
- `ClaudeAgentClient::spawn_stream_message` convenience for fire-and-forget
  single-prompt streaming.

### Changed

- **Breaking:** `ClaudeAgentOptions::effort` is now `Option<EffortLevel>` (was
  `Option<String>`); the builder `effort(..)` takes an `EffortLevel`.
- **Breaking:** `ContentBlock::ServerToolUse::name` is now `ServerToolName` (was
  `String`).

## [0.2.0] - 2026-06

- Published to crates.io as `claude-code-sdk-rust` (library import path
  `claude_agent_sdk`).

## [0.1.1] - 2026-06

- Maintenance release.

## [0.1.0] - 2026-06

- Initial crates.io release: async Rust SDK for the Claude Code CLI with typed
  options, message parsing, interactive sessions, control requests, SDK MCP
  servers, and local/session-store helpers.

[Unreleased]: https://github.com/seidotdev/claude-agent-sdk-rust/compare/v2.0.0...HEAD
[2.0.0]: https://github.com/seidotdev/claude-agent-sdk-rust/releases/tag/v2.0.0
[1.0.0]: https://github.com/seidotdev/claude-agent-sdk-rust/releases/tag/v1.0.0
[0.5.0]: https://github.com/PandelisZ/claude-agent-sdk-rust/releases/tag/v0.5.0
[0.4.0]: https://github.com/PandelisZ/claude-agent-sdk-rust/releases/tag/v0.4.0
[0.3.0]: https://github.com/PandelisZ/claude-agent-sdk-rust/releases/tag/v0.3.0
[0.2.0]: https://crates.io/crates/claude-code-sdk-rust/0.2.0
[0.1.1]: https://crates.io/crates/claude-code-sdk-rust/0.1.1
[0.1.0]: https://crates.io/crates/claude-code-sdk-rust/0.1.0
