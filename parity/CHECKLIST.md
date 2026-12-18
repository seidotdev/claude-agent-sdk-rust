# Parity checklist: `sei-claude-agent-sdk` vs `@anthropic-ai/claude-agent-sdk` 0.3.352

Parity version: **0.3.352** (`TS_SDK_PARITY_VERSION`). Reference: [`sdk.d.ts`](sdk.d.ts), the exact
file from `npm pack @anthropic-ai/claude-agent-sdk@0.3.352`.

Status key:

- `done`: same behavior as TS.
- `partial`: exists, but differs or lacks fields (see notes).
- `missing`: no Rust equivalent yet.
- `skip-ts-only`: TS-only, not ported. Exactly three items: zod schemas, `abortController`
  (with the `AbortError` only it raises), `executable`/`executableArgs`.
- `skip-internal`: not in the public `sdk.d.ts` surface (CLI-internal control requests).

Columns: `TS name | sdk.d.ts line | Rust mapping | status | verified-by | notes`. Rust mappings are
paths relative to the crate root (`path::item`). `verified-by` names a test function, `live` (only a
live-CLI test covers it) or `-` (none).

How to regenerate: take the new `sdk.d.ts` with `npm pack` (never run package code), copy it over
`parity/sdk.d.ts`, `git diff` it, and add, remove or re-line rows for each changed member. Section
anchors in `sdk.d.ts`: `export declare interface Query`, `export declare type Options = {`,
`export declare const HOOK_EVENTS`, `export declare type SDKMessage =`, and the top-level
`export declare function|const|class` lines. Alpha exports count toward parity (DECISIONS Q8).

## 1. `Query` methods

Rust control handle: `client::ClaudeAgentClient`. The one-shot `query::query` / `query::stream_query`
have no handle.

| TS name | sdk.d.ts line | Rust mapping | status | verified-by | notes |
|---|---|---|---|---|---|
| `interrupt` | 3493 | `client::ClaudeAgentClient::interrupt` | done | interrupt_returns_the_receipt_or_none, real_claude_cli_answers_query_control_methods | Returns `Option<types::InterruptReceipt>` (`still_queued`, `cancelled`); `None` on CLIs without `interrupt_receipt_v1`. |
| `setPermissionMode` | 3505 | `client::ClaudeAgentClient::set_permission_mode` | done | set_permission_mode_returns_the_mode_in_effect, real_claude_cli_answers_query_control_methods | Returns `Option<PermissionMode>`; `"manual"` maps to `Default`, an unknown mode to `None`. |
| `setMcpPermissionModeOverride` | 3522 | `client::ClaudeAgentClient::set_mcp_permission_mode_override` | done | set_mcp_permission_mode_override_sends_mode_and_returns_warning, real_claude_cli_answers_query_control_methods | `Option<types::McpPermissionModeOverride>` (`None` sends `null`); returns the `warning`. |
| `setModel` | 3535 | `client::ClaudeAgentClient::set_model` | done | dynamic_control_methods_send_requests | Sends `"model":null` for `None`; TS leaves the key out. Harmless. |
| `setMaxThinkingTokens` | 3563 | `client::ClaudeAgentClient::set_max_thinking_tokens` | done | set_max_thinking_tokens_keeps_clears_or_sets_the_display, real_claude_cli_answers_query_control_methods | `thinking_display: Option<Option<types::ThinkingDisplayOverride>>`: omitted / `null` / value, as TS. |
| `applyFlagSettings` | 3597 | `client::ClaudeAgentClient::apply_flag_settings` | done | apply_flag_settings_sends_the_settings, real_claude_cli_answers_query_control_methods | Takes a JSON map. |
| `updateSettings` | 3612 | `client::ClaudeAgentClient::update_settings` | done | update_settings_sends_source_and_settings | `types::SettingsUpdateSource`. |
| `initializationResult` | 3621 | `client::ClaudeAgentClient::initialization_result` | done | init_accessors_decode_the_initialize_response_and_track_commands_changed | Typed `types::InitializationResult`; unmodeled keys (`hooks_applied`, ...) in `extra`. Kept from the first initialize, as TS. |
| `reinitialize` | 3647 | `client::ClaudeAgentClient::reinitialize` | done | reinitialize_replay_of_an_inflight_request_runs_the_callback_once, reinitialize_answers_replayed_user_dialog_requests, disconnect_with_a_replayed_request_in_flight_leaves_no_waiter, real_claude_cli_answers_query_control_methods | Answers replayed `pending_permission_requests` and `pending_user_dialog_requests`, as TS (TS ignores `pending_elicitation_requests`); in-flight request-id dedupe (DECISIONS Q9). Deviation: a duplicate gets the first delivery's response written again (TS writes it once). A failed hook/delivery check disconnects, as TS ends the session. Takes `&mut self`. |
| `supportedCommands` | 3654 | `client::ClaudeAgentClient::supported_commands` | done | init_accessors_decode_the_initialize_response_and_track_commands_changed, real_claude_cli_answers_query_control_methods | Latest `commands_changed` list, else the initialize `commands`. Sync (no await). |
| `supportedModels` | 3660 | `client::ClaudeAgentClient::supported_models` | done | init_accessors_decode_the_initialize_response_and_track_commands_changed, real_claude_cli_answers_query_control_methods | `Vec<types::ModelInfo>`. Sync. |
| `supportedAgents` | 3666 | `client::ClaudeAgentClient::supported_agents` | done | init_accessors_decode_the_initialize_response_and_track_commands_changed | `Vec<types::AgentInfo>`. Sync. |
| `mcpServerStatus` | 3672 | `client::ClaudeAgentClient::get_mcp_status` | done | live | Returns the `{mcpServers}` wrapper (`types::MCPStatusResponse`), not the bare list. |
| `getContextUsage` | 3683 | `client::ClaudeAgentClient::get_context_usage` | done | get_context_usage_sends_detail, real_claude_cli_answers_query_control_methods | `detail: Option<types::ContextUsageDetail>`. Category `id` is `Option<types::ContextUsageCategoryId>` (open enum: an unknown id is `Other`, which TS says to treat as absent). Pre-existing gap: `ContextUsageCategory` has no `kind` and requires `color`, which sdk.d.ts does not declare. |
| `usage_EXPERIMENTAL_MAY_CHANGE_DO_NOT_RELY_ON_THIS_API_YET` | 3703 | `client::ClaudeAgentClient::usage_experimental_may_change_do_not_rely_on_this_api_yet` | done | usage_experimental_sends_get_usage, real_claude_cli_answers_query_control_methods | Subtype `get_usage`; untyped JSON map. |
| `readFile` | 3730 | `client::ClaudeAgentClient::read_file` | done | read_file_decodes_the_answer_and_maps_errors_to_none, real_claude_cli_answers_query_control_methods | Returns `Option<types::ReadFileResponse>`; any failure gives `None` (TS `null`). |
| `reloadPlugins` | 3764 | `client::ClaudeAgentClient::reload_plugins` | done | reload_plugins_sends_options_and_surfaces_the_busy_code, real_claude_cli_answers_query_control_methods | `types::ReloadPluginsOptions`; busy gives `error_code() == Some("reload_plugins_busy")`. |
| `reloadSkills` | 3774 | `client::ClaudeAgentClient::reload_skills` | done | reload_skills_and_output_styles_decode, real_claude_cli_answers_query_control_methods | none |
| `reloadOutputStyles` | 3784 | `client::ClaudeAgentClient::reload_output_styles` | done | reload_skills_and_output_styles_decode, real_claude_cli_answers_query_control_methods | none |
| `accountInfo` | 3790 | `client::ClaudeAgentClient::account_info` | done | init_accessors_decode_the_initialize_response_and_track_commands_changed, real_claude_cli_answers_query_control_methods | `types::AccountInfo`. Sync. |
| `rewindFiles` | 3799 | `client::ClaudeAgentClient::rewind_files` | done | rewind_files_sends_dry_run_and_returns_the_result, real_claude_cli_answers_query_control_methods | `dry_run: bool` (`false` omits the key); returns `types::RewindFilesResult`. |
| `seedReadState` | 3812 | `client::ClaudeAgentClient::seed_read_state` | done | seed_read_state_sends_path_and_mtime, real_claude_cli_answers_query_control_methods | `mtime` in ms. |
| `reconnectMcpServer` | 3831 | `client::ClaudeAgentClient::reconnect_mcp_server` | done | - | Subtype `mcp_reconnect`. |
| `toggleMcpServer` | 3839 | `client::ClaudeAgentClient::toggle_mcp_server` | done | - | Subtype `mcp_toggle`. |
| `readMcpResource` | 3852 | `client::ClaudeAgentClient::read_mcp_resource` | done | read_mcp_resource_decodes_contents | alpha; `types::McpReadResourceResponse`. |
| `setMcpServers` | 3890 | `client::ClaudeAgentClient::set_mcp_servers` | done | set_mcp_servers_swaps_the_table_while_a_tool_call_is_in_flight, set_mcp_servers_failure_keeps_the_table_usable | Takes the external configs and the in-process servers as two maps; sends `{subtype:"mcp_set_servers",servers}` with each in-process entry as `{type:"sdk",name,timeout?}`; returns `types::McpSetServersResult`. `RwLock` table (DECISIONS Q9): readers clone the server `Arc` and drop the lock before awaiting. As TS, the table changes before the request and stays changed on failure; a name already registered keeps its server; a running call finishes on its old server. TS's unpublished `connectInBackground` is not ported. |
| `streamInput` | 3897 | `client::ClaudeAgentClient::query_stream` | done | client_query_stream_sends_prompt_frames_and_defaults_session_id | Writes `SDKUserMessage` lines. |
| `stopTask` | 3902 | `client::ClaudeAgentClient::stop_task` | done | control_error_response_fails_the_request_with_its_text | none |
| `backgroundTasks` | 3917 | `client::ClaudeAgentClient::background_tasks` | done | background_tasks_defaults_to_true, real_claude_cli_answers_query_control_methods | `backgrounded ?? true`. |
| `close` | 3930 | `client::ClaudeAgentClient::close` | done | client_disconnect_closes_transport_and_allows_reconnect | Also `disconnect` / `abort`. |

## 2. `Options` fields

Rust: `types::agent_options::ClaudeAgentOptions` (builder `options::ClaudeAgentOptionsBuilder`), argv in
`internal::cli_args`, env in `internal::transport`, initialize payload in `internal::control`.

| TS name | sdk.d.ts line | Rust mapping | status | verified-by | notes |
|---|---|---|---|---|---|
| `abortController` | 1734 | `client::ClaudeAgentClient::abort` | skip-ts-only | - | Rust cancellation: drop the client or stream, `disconnect()`, or `abort()`. No `AbortController` in Rust. |
| `additionalDirectories` | 1739 | `types::agent_options::ClaudeAgentOptions::add_dirs` | done | argv_order_is_stable | `--add-dir` per entry. |
| `projectConfigRoot` | 1749 | `types::agent_options::ClaudeAgentOptions::project_config_root` | done | cli_flag_options_use_the_ts_flags | `--project-config-root=<path>`. |
| `agent` | 1768 | `types::agent_options::ClaudeAgentOptions::agent` | done | cli_flag_options_use_the_ts_flags | Builder `main_agent` (`agent` adds a definition). `--agent=<name>`. |
| `agents` | 1784 | `types::agent_options::ClaudeAgentOptions::agents` | done | initialize_request_includes_agents_dynamic_prompt_and_skill_filter, agent_definition_serializes_with_cli_camelcase_keys | `types::config::AgentDefinition` has every TS field. |
| `allowedTools` | 1792 | `types::agent_options::ClaudeAgentOptions::allowed_tools` | done | argv_order_is_stable | none |
| `canUseTool` | 1797 | `types::agent_options::ClaudeAgentOptions::can_use_tool` | done | can_use_tool_control_request_can_allow | Rejects `permission_prompt_tool_name` like TS (can_use_tool_rejects_explicit_permission_prompt_tool_name). Context and result: see section 4 `can_use_tool`. |
| `continue` | 1802 | `types::agent_options::ClaudeAgentOptions::continue_conversation` | done | argv_order_is_stable | none |
| `cwd` | 1806 | `types::agent_options::ClaudeAgentOptions::cwd` | done | - | Spawn cwd. |
| `disallowedTools` | 1812 | `types::agent_options::ClaudeAgentOptions::disallowed_tools` | done | argv_order_is_stable | argv only. |
| `toolAliases` | 1842 | `types::agent_options::ClaudeAgentOptions::tool_aliases` | done | initialize_request_carries_initialize_only_options | Initialize `toolAliases`; builder `tool_alias`. |
| `tools` | 1853 | `types::agent_options::ClaudeAgentOptions::tools` | done | tools_and_tools_preset_are_last_write_wins | Three fields (`tools`, `tools_set`, `tools_preset`). |
| `env` | 1873 | `types::agent_options::ClaudeAgentOptions::env` | done | explicit_env_replaces_the_inherited_environment, process_env_subprocess_defaults | `Option`: `None` inherits, `Some` replaces (DECISIONS Q6); `env_var` seeds from the current env. Rust keeps removing `CLAUDECODE` and setting `PWD` from `cwd`; TS-only runtime vars (`NODE_OPTIONS`, `BUN_*`, `DEBUG`) are not touched. |
| `executable` | 1880 | - | skip-ts-only | - | JS runtime choice (`bun`/`deno`/`node`); Rust spawns the native `claude` binary. |
| `executableArgs` | 1884 | - | skip-ts-only | - | Same reason as `executable`. |
| `extraArgs` | 1890 | `types::agent_options::ClaudeAgentOptions::extra_args` | done | extra_args_keep_insertion_order_position_and_equals_for_dash_values | none |
| `fallbackModel` | 1897 | `types::agent_options::ClaudeAgentOptions::fallback_model` | done | options_guards_match_ts | Equal to `model` fails before spawn, as TS. |
| `enableFileCheckpointing` | 1908 | `types::agent_options::ClaudeAgentOptions::enable_file_checkpointing` | done | session_store_rejects_file_checkpointing_combo | Env `CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING`. |
| `toolConfig` | 1919 | `types::agent_options::ClaudeAgentOptions::tool_config` | done | tool_config_preview_format_goes_in_env | `types::ToolConfig`; `previewFormat` sets `CLAUDE_CODE_QUESTION_PREVIEW_FORMAT`. |
| `forkSession` | 1924 | `types::agent_options::ClaudeAgentOptions::fork_session` | done | argv_order_is_stable | none |
| `betas` | 1931 | `types::agent_options::ClaudeAgentOptions::betas` | done | serializes_permission_mode_and_betas_as_cli_wire_values | none |
| `hooks` | 1945 | `types::agent_options::ClaudeAgentOptions::hooks` | done | hook_callback_request_invokes_registered_callback | Wire works for every event; typed gaps in section 3. |
| `onElicitation` | 1966 | `types::agent_options::ClaudeAgentOptions::on_elicitation` (`types::OnElicitationCallback`) | done | elicitation_request_decodes_and_returns_the_callback_result, elicitation_without_a_callback_declines_as_ts | See section 4 `elicitation`. |
| `onUserDialog` | 1980 | `types::agent_options::ClaudeAgentOptions::on_user_dialog` (`types::OnUserDialogCallback`) | done | request_user_dialog_answers_with_the_callback_or_stays_silent | See section 4 `request_user_dialog`. |
| `supportedDialogKinds` | 2002 | `types::agent_options::ClaudeAgentOptions::supported_dialog_kinds` | done | initialize_request_sends_supported_dialog_kinds, supported_dialog_kinds_require_on_user_dialog | Sent as initialize `supportedDialogKinds` when set. A non-empty list without `on_user_dialog` fails at option intake, as TS. |
| `perTaskStopAffordance` | 2022 | `types::agent_options::ClaudeAgentOptions::per_task_stop_affordance` | done | initialize_request_carries_initialize_only_options | Initialize key, sent when `true` (absence fails closed, like `false`). |
| `askWhenAutoModeCannotCheck` | 2030 | `types::agent_options::ClaudeAgentOptions::ask_when_auto_mode_cannot_check` | done | initialize_request_carries_initialize_only_options | Initialize key, sent when `true`. |
| `persistSession` | 2040 | `types::agent_options::ClaudeAgentOptions::persist_session` | done | cli_flag_options_use_the_ts_flags, options_guards_match_ts | `false` sends `--no-session-persistence`; with `session_store` fails before spawn. |
| `sessionStore` | 2052 | `types::agent_options::ClaudeAgentOptions::session_store` | done | session_store_enables_session_mirror_flag | none |
| `sessionStoreFlush` | 2060 | `types::agent_options::ClaudeAgentOptions::session_store_flush` | done | eager_enqueue_hands_off_without_waiting_and_keeps_append_order | none |
| `loadTimeoutMs` | 2070 | `types::agent_options::ClaudeAgentOptions::load_timeout_ms` | done | - | none |
| `includeHookEvents` | 2080 | `types::agent_options::ClaudeAgentOptions::include_hook_events` | done | serializes_session_and_control_flags | none |
| `includePartialMessages` | 2085 | `types::agent_options::ClaudeAgentOptions::include_partial_messages` | done | argv_order_is_stable | none |
| `forwardSubagentText` | 2092 | `types::agent_options::ClaudeAgentOptions::forward_subagent_text` | done | initialize_request_sends_snapshot_forward_subagent_text_and_on_failure | none |
| `verbatimPrompts` | 2119 | `types::agent_options::ClaudeAgentOptions::verbatim_prompts` | done | verbatim_prompts_stamps_every_outgoing_user_message | none |
| `thinking` | 2132 | `types::agent_options::ClaudeAgentOptions::thinking` | done | serializes_thinking_and_json_schema, thinking_edge_cases_match_ts | `enabled` without a budget sends `--thinking adaptive`, as TS. |
| `effort` | 2139 | `types::agent_options::ClaudeAgentOptions::effort` | done | serializes_effort_level_as_cli_wire_value | none |
| `maxThinkingTokens` | 2148 | `types::agent_options::ClaudeAgentOptions::max_thinking_tokens` | done | thinking_edge_cases_match_ts | `0` sends `--thinking disabled`, as TS. |
| `maxTurns` | 2153 | `types::agent_options::ClaudeAgentOptions::max_turns` | done | empty_values_are_not_sent | none |
| `maxBudgetUsd` | 2158 | `types::agent_options::ClaudeAgentOptions::max_budget_usd` | done | argv_order_is_stable | JS number formatting (`1`, not `1.0`). |
| `taskBudget` | 2166 | `types::agent_options::ClaudeAgentOptions::task_budget` | done | serializes_session_and_control_flags | none |
| `mcpServers` | 2185 | `types::agent_options::ClaudeAgentOptions::mcp_servers` | done | serializes_mcp_servers_raw_config, auto_uses_initialize_on_a_new_enough_cli, auto_falls_back_per_feature_on_an_older_or_unknown_cli, real_claude_cli_reads_initialize_deliveries, real_claude_cli_connects_in_process_server_with_argv_delivery | External servers in initialize `mcpServers` (with `--await-initialize`) or `--mcp-config`, per `mcp_servers_delivery`; in-process server names always in initialize `sdkMcpServers`, never on argv, as TS. Also `sdk_mcp_servers`, `mcp_servers_config` (raw string, always argv). |
| `mcpServersDelivery` | 2215 | `types::agent_options::ClaudeAgentOptions::mcp_servers_delivery` | done | gate_cutoffs_and_unknown_versions, auto_falls_back_per_feature_on_an_older_or_unknown_cli, explicit_modes_win_and_unsupported_initialize_fails_before_spawn | `types::Delivery` `Auto` (default) / `Argv` / `Initialize`; `Auto` = initialize on CLI >= 2.1.326 (DECISIONS Q7). TS default is `initialize`. `sdkMcpServers` does not depend on it (always initialize, as TS). |
| `model` | 2220 | `types::agent_options::ClaudeAgentOptions::model` | done | empty_values_are_not_sent | none |
| `outputFormat` | 2233 | `types::agent_options::ClaudeAgentOptions::output_format` | done | serializes_thinking_and_json_schema, initialize_request_carries_initialize_only_options | `--json-schema` and initialize `jsonSchema`, as TS. Untyped map (TS `OutputFormat` has one variant). |
| `pathToClaudeCodeExecutable` | 2237 | `types::agent_options::ClaudeAgentOptions::cli_path` | done | fallback_locations_order | none |
| `permissionMode` | 2252 | `types::agent_options::ClaudeAgentOptions::permission_mode` | done | serializes_permission_mode_and_betas_as_cli_wire_values | none |
| `planModeInstructions` | 2259 | `types::agent_options::ClaudeAgentOptions::plan_mode_instructions` | done | initialize_request_carries_initialize_only_options | Initialize `planModeInstructions`. |
| `allowDangerouslySkipPermissions` | 2264 | `types::agent_options::ClaudeAgentOptions::allow_dangerously_skip_permissions` | done | cli_flag_options_use_the_ts_flags | none |
| `permissionPromptToolName` | 2269 | `types::agent_options::ClaudeAgentOptions::permission_prompt_tool_name` | done | empty_values_are_not_sent | none |
| `permissionPrompts` | 2278 | `types::agent_options::ClaudeAgentOptions::permission_prompts` | done | cli_flag_options_use_the_ts_flags | `types::PermissionPrompts`; `--permission-prompts=host\|none`. |
| `plugins` | 2293 | `types::agent_options::ClaudeAgentOptions::plugins` | done | any_tools_preset_maps_to_default_and_empty_plugin_path_is_forwarded, cli_flag_options_use_the_ts_flags | `skip_mcp_discovery` sends `--plugin-dir-no-mcp=<path>`. |
| `pluginDelivery` | 2308 | `types::agent_options::ClaudeAgentOptions::plugin_delivery` | done | auto_falls_back_per_feature_on_an_older_or_unknown_cli | Default `Argv`, as TS. `Auto` = initialize on CLI >= 2.1.261. |
| `promptSuggestions` | 2334 | `types::agent_options::ClaudeAgentOptions::prompt_suggestions` | done | initialize_request_carries_initialize_only_options | Initialize key, sent when `true` (absent and `false` mean the same to the CLI). |
| `agentProgressSummaries` | 2352 | `types::agent_options::ClaudeAgentOptions::agent_progress_summaries` | done | initialize_request_carries_initialize_only_options | Initialize key, sent when `true`. |
| `resume` | 2357 | `types::agent_options::ClaudeAgentOptions::resume` | done | resume_and_session_id_use_single_equals_token_and_skip_empty | none |
| `sessionId` | 2363 | `types::agent_options::ClaudeAgentOptions::session_id` | done | resume_and_session_id_use_single_equals_token_and_skip_empty | none |
| `resumeSessionAt` | 2371 | `types::agent_options::ClaudeAgentOptions::resume_session_at` | done | resume_session_at_and_drops_turn_flags | none |
| `resumeDropsTurn` | 2422 | `types::agent_options::ClaudeAgentOptions::resume_drops_turn` | done | resume_session_at_and_drops_turn_flags | none |
| `sandbox` | 2492 | `types::agent_options::ClaudeAgentOptions::sandbox` (`types::config::SandboxSettings`) | done | sandbox_settings_are_merged_into_settings_json, sandbox_settings_round_trip_the_full_ts_shape, sandbox_request_rules_and_defaults_use_the_ts_keys | Merged into `--settings`. Every key of TS `SandboxSettings` (`PublishedSandboxSettingsSchema`), with `SandboxNetworkConfig` (`strictAllowlist`, `tlsTerminate`), `SandboxFilesystemConfig` and `SandboxCredentialsConfig` typed; the top level is loose in TS, so unmodeled keys stay in `extra`. 0.3.352 keys: top-level and `filesystem` `default`, and in `network` `default`, `appliesTo`, `trustGitOverSsh`, `allowLocalPorts` and the request rules (`allowRead`/`allowWrite`/`askRead`/`askWrite`/`denyRead`/`denyWrite`, JSON values), and `tlsTerminate` `excludeDomains`/`onlyWhereNeeded`/`extraCaCertPaths`. Nested objects are strict in TS and drop unknown keys here too. |
| `settings` | 2510 | `types::agent_options::ClaudeAgentOptions::settings` | done | empty_values_are_not_sent, auto_uses_initialize_on_a_new_enough_cli | Path or JSON string; builder `settings_json` takes an object. Inline settings (merged with `sandbox`) follow `settings_delivery`; a path stays on argv. |
| `managedSettings` | 2551 | `types::agent_options::ClaudeAgentOptions::managed_settings` | done | cli_flag_options_use_the_ts_flags, options_guards_match_ts | `serde_json::Value` object; `--managed-settings <json>` (TS hides `managedSettingsDelivery`). |
| `settingsDelivery` | 2581 | `types::agent_options::ClaudeAgentOptions::settings_delivery` | done | explicit_modes_win_and_unsupported_initialize_fails_before_spawn, initialize_response_must_confirm_delivered_fields | Default `Argv`, as TS. `Auto` = initialize (`--initialize-fields=settings`) on CLI >= 2.1.327. Unconfirmed `settings_applied` ends the session, as TS. |
| `settingSources` | 2599 | `types::agent_options::ClaudeAgentOptions::setting_sources` | done | serializes_session_and_control_flags, skills_config_adds_skill_tool_without_setting_sources | Sent only when set, as TS (`skills` no longer implies it). |
| `skills` | 2622 | `types::agent_options::ClaudeAgentOptions::skills` | done | skills_all_deduplicates_skill_tool_and_respects_explicit_setting_sources | none |
| `debug` | 2630 | `types::agent_options::ClaudeAgentOptions::debug` | done | cli_flag_options_use_the_ts_flags | none |
| `debugFile` | 2635 | `types::agent_options::ClaudeAgentOptions::debug_file` | done | cli_flag_options_use_the_ts_flags | `--debug-file=<path>`; wins over `debug`. |
| `stderr` | 2640 | `types::agent_options::ClaudeAgentOptions::stderr` | done | subprocess_stderr_callback_receives_lines | none |
| `strictMcpConfig` | 2648 | `types::agent_options::ClaudeAgentOptions::strict_mcp_config` | done | serializes_session_and_control_flags | none |
| `systemPrompt` | 2750 | `types::agent_options::ClaudeAgentOptions::system_prompt` | done | custom_system_prompt_uses_system_prompt_flag_and_setters_are_exclusive, block_list_system_prompt_has_no_argv_flag, initialize_request_carries_initialize_only_options | Strings on argv (`--system-prompt`, `--append-system-prompt`), as before; the `string[]` form (`SystemPrompt::Blocks`, `SystemPromptText::Blocks`) goes in initialize `systemPrompt`. TS sends every form in initialize. Also `system_prompt_file` (Rust extension, argv only). |
| `title` | 2769 | `types::agent_options::ClaudeAgentOptions::title` | done | initialize_request_carries_initialize_only_options, real_claude_cli_reads_initialize_deliveries | Initialize `title`. |
| `spawnClaudeCodeProcess` | 2791 | `client::ClaudeAgentClient::with_transport` | done | custom_transport_runs_can_use_tool_validation | Rust equivalent: the `Transport` trait; also `query::stream_query_with_transport`. |

## 3. Hook events (`HOOK_EVENTS`, sdk.d.ts 1068)

Wire: every event works, because `types::hooks::HookMap` uses string keys and callbacks get raw JSON.
Typed API: `types::hooks::HookEvent` (one variant per event, `Other(String)` fallback),
`types::hooks::HOOK_EVENTS`, `HookInput` (one `*HookInput` struct per event, `Unknown(Value)` for an
unknown event; each struct flattens `BaseHookInput` and keeps unmodeled keys in `extra`),
`HookSpecificOutput`, `SyncHookJSONOutput` (with `terminal_sequence`), `AsyncHookJSONOutput`. TS
string unions are `String`. The line is the TS `*HookInput` declaration. Unknown events: callbacks are
found by id, so an event this crate does not know still gets its answer (hook_input_unknown_event_falls_back_to_raw_json).

| TS name | sdk.d.ts line | Rust mapping | status | verified-by | notes |
|---|---|---|---|---|---|
| `PreToolUse` | 3132 | `types::hooks::HookEvent::PreToolUse`, `HookInput::PreToolUse`, `HookSpecificOutput::PreToolUse` | done | hook_input_decodes_typed_events_and_keeps_unknown_keys, hook_input_deserializes_wire_shapes | none |
| `PostToolUse` | 3009 | `types::hooks::HookEvent::PostToolUse`, `HookInput::PostToolUse`, `HookSpecificOutput::PostToolUse` | done | hook_specific_output_serializes_hook_event_name, hook_input_deserializes_wire_shapes | none |
| `PostToolUseFailure` | 2990 | `types::hooks::HookEvent::PostToolUseFailure`, `HookInput::PostToolUseFailure`, `HookSpecificOutput::PostToolUseFailure` | done | hook_event_names | none |
| `PostToolBatch` | 2973 | `types::hooks::HookEvent::PostToolBatch`, `HookInput::PostToolBatch`, `HookSpecificOutput::PostToolBatch` | done | hook_event_names | none |
| `Notification` | 1671 | `types::hooks::HookEvent::Notification`, `HookInput::Notification`, `HookSpecificOutput::Notification` | done | hook_event_names | none |
| `UserPromptSubmit` | 11997 | `types::hooks::HookEvent::UserPromptSubmit`, `HookInput::UserPromptSubmit`, `HookSpecificOutput::UserPromptSubmit` | done | base_hook_input_carries_prompt_id_and_effort | none |
| `UserPromptExpansion` | 11979 | `types::hooks::HookEvent::UserPromptExpansion`, `HookInput::UserPromptExpansion`, `HookSpecificOutput::UserPromptExpansion` | done | hook_event_names | none |
| `SessionStart` | 8089 | `types::hooks::HookEvent::SessionStart`, `HookInput::SessionStart`, `HookSpecificOutput::SessionStart` | done | hook_event_names | `agent_type`/`model` are in `base`. |
| `SessionEnd` | 8028 | `types::hooks::HookEvent::SessionEnd`, `HookInput::SessionEnd` | done | hook_input_decodes_typed_events_and_keeps_unknown_keys | none |
| `Stop` | 11647 | `types::hooks::HookEvent::Stop`, `HookInput::Stop`, `HookSpecificOutput::Stop` | done | stop_inputs_carry_background_tasks_and_session_crons | none |
| `StopFailure` | 11640 | `types::hooks::HookEvent::StopFailure`, `HookInput::StopFailure` | done | hook_event_names | none |
| `Interrupt` | 1203 | `types::hooks::HookEvent::Interrupt`, `HookInput::Interrupt` | done | hook_event_names | none |
| `SubagentStart` | 11674 | `types::hooks::HookEvent::SubagentStart`, `HookInput::SubagentStart`, `HookSpecificOutput::SubagentStart` | done | hook_event_names | Event `agent_id`/`agent_type` are own fields; `base` copies stay `None`. |
| `SubagentStop` | 11685 | `types::hooks::HookEvent::SubagentStop`, `HookInput::SubagentStop`, `HookSpecificOutput::SubagentStop` | done | stop_inputs_carry_background_tasks_and_session_crons | Event `agent_id`/`agent_type` are own fields; `base` copies stay `None`. |
| `PreCompact` | 3039 | `types::hooks::HookEvent::PreCompact`, `HookInput::PreCompact` | done | hook_event_names | TS has no specific output. |
| `PostCompact` | 2915 | `types::hooks::HookEvent::PostCompact`, `HookInput::PostCompact` | done | hook_event_names | none |
| `PreModelSwitch` | 3045 | `types::hooks::HookEvent::PreModelSwitch`, `HookInput::PreModelSwitch`, `HookSpecificOutput::PreModelSwitch` | done | hook_event_names | none |
| `PostModelSwitch` | 2924 | `types::hooks::HookEvent::PostModelSwitch`, `HookInput::PostModelSwitch`, `HookSpecificOutput::PostModelSwitch` | done | hook_event_names | none |
| `PermissionRequest` | 2833 | `types::hooks::HookEvent::PermissionRequest`, `HookInput::PermissionRequest`, `HookSpecificOutput::PermissionRequest` | done | hook_specific_output_serializes_hook_event_name | none |
| `PermissionDenied` | 2814 | `types::hooks::HookEvent::PermissionDenied`, `HookInput::PermissionDenied`, `HookSpecificOutput::PermissionDenied` | done | hook_event_names | none |
| `Setup` | 11385 | `types::hooks::HookEvent::Setup`, `HookInput::Setup`, `HookSpecificOutput::Setup` | done | hook_event_names | none |
| `TeammateIdle` | 11774 | `types::hooks::HookEvent::TeammateIdle`, `HookInput::TeammateIdle` | done | hook_event_names | none |
| `TaskCreated` | 11762 | `types::hooks::HookEvent::TaskCreated`, `HookInput::TaskCreated` | done | hook_event_names | none |
| `TaskCompleted` | 11750 | `types::hooks::HookEvent::TaskCompleted`, `HookInput::TaskCompleted` | done | hook_event_names | none |
| `Elicitation` | 801 | `types::hooks::HookEvent::Elicitation`, `HookInput::Elicitation`, `HookSpecificOutput::Elicitation` | done | hook_event_names | none |
| `ElicitationResult` | 853 | `types::hooks::HookEvent::ElicitationResult`, `HookInput::ElicitationResult`, `HookSpecificOutput::ElicitationResult` | done | hook_event_names | none |
| `ConfigChange` | 440 | `types::hooks::HookEvent::ConfigChange`, `HookInput::ConfigChange` | done | hook_event_names | none |
| `WorktreeCreate` | 12047 | `types::hooks::HookEvent::WorktreeCreate`, `HookInput::WorktreeCreate`, `HookSpecificOutput::WorktreeCreate` | done | hook_event_names | none |
| `WorktreeRemove` | 12060 | `types::hooks::HookEvent::WorktreeRemove`, `HookInput::WorktreeRemove` | done | hook_event_names | none |
| `InstructionsLoaded` | 1190 | `types::hooks::HookEvent::InstructionsLoaded`, `HookInput::InstructionsLoaded` | done | hook_event_names | none |
| `CwdChanged` | 736 | `types::hooks::HookEvent::CwdChanged`, `HookInput::CwdChanged`, `HookSpecificOutput::CwdChanged` | done | hook_event_names | none |
| `FileChanged` | 885 | `types::hooks::HookEvent::FileChanged`, `HookInput::FileChanged`, `HookSpecificOutput::FileChanged` | done | hook_event_names | none |
| `DirectoryAdded` | 779 | `types::hooks::HookEvent::DirectoryAdded`, `HookInput::DirectoryAdded` | done | hook_event_names | none |
| `MessageDisplay` | 1551 | `types::hooks::HookEvent::MessageDisplay`, `HookInput::MessageDisplay`, `HookSpecificOutput::MessageDisplay` | done | hook_input_decodes_typed_events_and_keeps_unknown_keys | none |
| `PreSkillShellCommand` | 3092 | `types::hooks::HookEvent::PreSkillShellCommand`, `HookInput::PreSkillShellCommand`, `HookSpecificOutput::PreSkillShellCommand` | done | hook_input_decodes_typed_events_and_keeps_unknown_keys | none |

## 4. Incoming control requests (CLI to SDK)

Rust dispatch: `internal::control::control_request_response`; an unknown subtype gets TS's error
response (`Unsupported control request subtype: <x>`, `error_code: "unsupported_request"`), so the CLI
never hangs. Callbacks get an `AbortSignal` (TS `signal`). TS: `processControlRequest` in `sdk.mjs`.
The line is the matching `Options` callback where one exists.

| TS name | sdk.d.ts line | Rust mapping | status | verified-by | notes |
|---|---|---|---|---|---|
| `can_use_tool` | 1797 | `internal::control::control_request_response` (`types::CanUseToolCallback`, `ToolPermissionContext`, `PermissionResult`, `AbortSignal`) | done | can_use_tool_control_request_can_allow, allow_omits_updated_input_from_cli_2_1_207, can_use_tool_control_request_can_deny, can_use_tool_no_response_writes_nothing, control_cancel_request_aborts_the_handler_without_a_response | Context has every public TS field: `signal` (`AbortSignal`, fired by `control_cancel_request` or close), `suggestions`, `blocked_path`, `mcp_server`, `decision_reason`, `title`, `display_name`, `description`, `default_to_no`, `auto_mode_unchecked`, `suppress_always_allow_rule`, `tool_use_id`, `agent_id`, `request_id`, `matched_ask_rule`. Result: `decision_classification` on allow and deny; `PermissionResult::NoResponse` is TS `null` (nothing written). The response gets the request's `toolUseID`, as TS; a result `toolUseID` is not modeled because TS overwrites it. An allow without `updated_input` leaves `updatedInput` out, as TS, on CLI 2.1.207 or newer; on older or unknown versions (version check skipped, custom transport, unparsable `--version`) it sends the original input. The version comes from `claude --version`, probed before spawn when `can_use_tool` is set (`internal::delivery::ALLOW_WITHOUT_UPDATED_INPUT_MIN`). Evidence: CLI 2.1.206's `can_use_tool` answer schema has `updatedInput: record(unknown())` (required; a parse failure becomes a deny), 2.1.207's has `.optional()` and runs the tool with the original input when the key is absent or empty; both read from the npm `@anthropic-ai/claude-code` darwin-arm64 binaries. TS CHANGELOG 0.3.207: "Fixed `canUseTool` returning `{behavior: 'allow'}` without `updatedInput` being rejected as a deny". Error without a callback: `canUseTool callback is not provided.`, as TS. |
| `hook_callback` | 1945 | `internal::control::control_request_response` (`types::HookContext`) | done | hook_callback_request_invokes_registered_callback | `HookContext.signal` is TS `options.signal`. |
| `mcp_message` | 2185 | `internal::sdk_mcp` | done | sdk_mcp_control_request_answers_tools_list | none |
| `elicitation` | 1966 | `internal::control::control_request_response` (`types::ElicitationRequest`, `ElicitationResult`, `ControlRequestOptions`) | done | elicitation_request_decodes_and_returns_the_callback_result, elicitation_without_a_callback_declines_as_ts | Without a callback: `{"action":"decline"}`, as TS. A `None` result (TS `null`) writes nothing. |
| `request_user_dialog` | 1980 | `internal::control::control_request_response` (`types::UserDialogRequest`, `UserDialogResult`) | done | request_user_dialog_answers_with_the_callback_or_stays_silent, reinitialize_answers_replayed_user_dialog_requests | Without a callback, or for a `None` result, nothing is written, as TS. |
| `control_cancel_request` | - | `internal::runtime` (aborts the handler task) | done | control_cancel_request_aborts_the_handler_without_a_response | Envelope frame. Also clears the request from the in-flight dedupe table (DECISIONS Q9). |
| `keep_alive` | - | `internal::runtime` (dropped) | done | receive_response_streams_messages_as_they_arrive | Consumed by the router, as TS; never reaches the stream. TS also records an internal `startup_mark`, not ported. |
| `oauth_token_refresh` | - | `internal::control::control_request_response` | skip-internal | other_incoming_subtypes_get_the_ts_answer | Not in public sdk.d.ts surface. Answered with TS's error without the callback: `getOAuthToken callback is not provided.` |
| `host_auth_token_refresh` | - | `internal::control::control_request_response` | skip-internal | other_incoming_subtypes_get_the_ts_answer | Not in public sdk.d.ts surface. Answered with TS's error without the callback: `getHostAuthToken callback is not provided.` |
| `remote_control_work_secret` | - | `internal::control::control_request_response` | skip-internal | other_incoming_subtypes_get_the_ts_answer | Not in public sdk.d.ts surface. Answered with TS's error without the callback: `refreshWorkSecret callback is not provided.` |
| `ui_copy` | - | - | skip-internal | other_incoming_subtypes_get_the_ts_answer | Not in public sdk.d.ts surface (internal `uiHost`). Unsupported error with `error_code: "unsupported_request"`, as TS without a `uiHost`. |
| `ui_view` | - | - | skip-internal | other_incoming_subtypes_get_the_ts_answer | Not in public sdk.d.ts surface (internal `uiHost`). Unsupported error with `error_code: "unsupported_request"`, as TS without a `uiHost`. |
| `ui_prompt_read` | - | - | skip-internal | other_incoming_subtypes_get_the_ts_answer | Not in public sdk.d.ts surface (internal `uiHost`). Unsupported error with `error_code: "unsupported_request"`, as TS without a `uiHost`. |
| `ui_prompt_fill` | - | - | skip-internal | other_incoming_subtypes_get_the_ts_answer | Not in public sdk.d.ts surface (internal `uiHost`). Unsupported error with `error_code: "unsupported_request"`, as TS without a `uiHost`. |
| `ui_prompt_paint` | - | - | skip-internal | other_incoming_subtypes_get_the_ts_answer | Not in public sdk.d.ts surface (internal `uiHost`). Unsupported error with `error_code: "unsupported_request"`, as TS without a `uiHost`. |
| `ui_prompt_suggest` | - | - | skip-internal | other_incoming_subtypes_get_the_ts_answer | Not in public sdk.d.ts surface (internal `uiHost`). Unsupported error with `error_code: "unsupported_request"`, as TS without a `uiHost`. |
| `ui_read_selection` | - | - | skip-internal | other_incoming_subtypes_get_the_ts_answer | Not in public sdk.d.ts surface (internal `uiHost`). Unsupported error with `error_code: "unsupported_request"`, as TS without a `uiHost`. |
| `remote_tool_call` | - | `internal::control::control_request_response` | skip-internal | other_incoming_subtypes_get_the_ts_answer | Not in public sdk.d.ts surface. Left unanswered, as TS (for the machine serving the tools). |
| `remote_plumbing_call` | - | `internal::control::control_request_response` | skip-internal | other_incoming_subtypes_get_the_ts_answer | Not in public sdk.d.ts surface. Left unanswered, as TS (for the machine serving the tools). |
| `remote_tools_probe` | - | `internal::control::control_request_response` | skip-internal | other_incoming_subtypes_get_the_ts_answer | Not in public sdk.d.ts surface. Left unanswered, as TS (for the machine serving the tools). |
| `remote_tools_reannounce` | - | `internal::control::control_request_response` | skip-internal | other_incoming_subtypes_get_the_ts_answer | Not in public sdk.d.ts surface. Left unanswered, as TS (for the machine serving the tools). |

## 5. Top-level exports

| TS name | sdk.d.ts line | Rust mapping | status | verified-by | notes |
|---|---|---|---|---|---|
| `AbortError` | 19 | - | skip-ts-only | - | Only `abortController` raises it; Rust cancels by dropping the future or stream, or with `ClaudeAgentClient::disconnect` / `abort`. |
| `archiveSession` | 153 | `sessions::archive_session` | done | archive_programmatic_filter_and_system_messages, a_later_human_prompt_unarchives, prompt_text_matches_ts_at_the_boundaries | A missing session gives `error_code() == Some("SESSION_NOT_FOUND")` (TS `code`). Writes `{"archived":true,"at","by":"sdk"}` to `<project>/<session>/archived.json` (0600, folder 0700) beside every copy of the transcript; the transcript is untouched. No store form: TS throws with `sessionStore`. |
| `BUILTIN_TOOL_NAMES` | 247 | `types::constants::BUILTIN_TOOL_NAMES` | done | - | `&[&str]`, values from the 0.3.350 bundle. |
| `createSdkMcpServer` | 704 | `mcp::create_sdk_mcp_server` | done | initialize_reports_server_info_capabilities_and_negotiates_version, tool_meta_server_instructions_and_always_load_reach_the_wire, initialize_names_sdk_servers_and_sends_their_timeout | `instructions`, `alwaysLoad` and `timeout` are `SimpleMCPServer::with_instructions` / `with_always_load` / `with_timeout`; the timeout goes in initialize `sdkMcpServerConfigs`, as TS. |
| `deleteSession` | 765 | `sessions::delete_session` | done | delete_removes_transcript_and_errors_when_missing | A missing session gives `error_code() == Some("SESSION_NOT_FOUND")`. Store form: `sessions::delete_session_via_store`. |
| `EXIT_REASONS` | 871 | `types::constants::EXIT_REASONS` | done | - | `&[&str]`. |
| `filterEscalatingDefaultMode` | 904 | `alpha::filter_escalating_default_mode` | done | resolves_project_and_local_with_provenance | alpha (DECISIONS Q8); exact port of the bundle (`auto`/`bypassPermissions` also dropped from `local`). |
| `foldSessionSummary` | 925 | `session_summary::fold_session_summary` | done | folds_first_prompt_and_last_wins_fields, summaries_folded_with_the_old_keys_still_list_and_fold, prompt_text_matches_ts_at_the_boundaries | As TS `yE`: `data` uses TS keys (`firstPrompt`, `createdAt`, `summaryHint`, ...), so a summary folded here reads the same in the TS SDK; summaries with the snake_case keys earlier versions wrote still list and fold. First prompt through TS `Vs` (pasted blocks unwrapped, 200 UTF-16 units). |
| `forkSession` | 943 | `sessions::fork_session` | done | fork_builds_fork_lines, prompt_text_matches_ts_at_the_boundaries | `SessionMutationOptions.session_id` is redundant with the argument. Default title as TS `sYe` / `iYe`: the tail's last custom title, the `custom-title.json` sidecar, the head's, an AI title, then the first prompt as shown. |
| `getSessionInfo` | 983 | `sessions::get_session_info` | done | get_session_info_returns_none_for_invalid_missing_sidechain_and_empty, archive_programmatic_filter_and_system_messages, title_sidecar_and_relocated_cwd, field_readers_match_ts, prompt_text_matches_ts_at_the_boundaries | Carries `archived`, as TS. Store form: `sessions::get_session_info_from_store` (`archived` always `None`, as TS). Fields as TS `Bl`: titles from typed entries only, the `custom-title.json` sidecar, `relocated` cwd, JS `Date.parse` for `createdAt`; store form takes `cwd` from the entries only, as TS `fft`. |
| `getSessionMessages` | 1013 | `sessions::get_session_messages` | partial | messages_follow_parent_chain_and_return_raw_api_message, archive_programmatic_filter_and_system_messages | `SessionQueryOptions.include_system_messages` (TS `includeSystemMessages`) keeps `system` entries of the chain (`type: "system"`). Store form: `sessions::get_session_messages_from_store`. The chain is the earlier `parentUuid` walk with orphaned parallel tool results put back, not TS `U2` / `P2`: no compact-boundary preserved-message handling, delivered or host rows, `includeFiredPrompts` / `includeCommandRows`, or skip to the last compact boundary for files over 5 MiB. |
| `getSubagentMessages` | 1050 | `sessions::get_subagent_messages` | partial | subagent_messages_keep_sidechain_lines_and_read_meta_sidecar | Same chain caveat as `getSessionMessages`. |
| `HOOK_EVENTS` | 1070 | `types::hooks::HOOK_EVENTS` | done | hook_event_names | `&[&str]` of all 35 names in TS order; `HookEvent` has a variant for each. |
| `importSessionToStore` | 1127 | `sessions::import_session_to_store` | done | imports_main_transcript, imports_subagents_and_meta_sidecars, directory_none_keys_from_the_current_directory, import_spreads_the_sidecar_over_the_discriminator_and_skips_bad_lines | As TS `Vgn`: keyed by `directory` (else the current directory), not the folder the transcript was found in; unparseable lines and unreadable sidecars are skipped; the sidecar is spread over `{type: "agent_metadata"}`, so its own `type` wins. |
| `InMemorySessionStore` | 1164 | `session_store::InMemorySessionStore` | done | in_memory_store_lists_loads_and_cascades_delete | none |
| `LEGACY_TOOL_NAME_ALIASES` | 1231 | `types::constants::LEGACY_TOOL_NAME_ALIASES` | done | - | `&[(former, current)]` pairs in bundle order. |
| `listSessions` | 1252 | `sessions::list_sessions` | partial | list_sessions_sorts_pages_and_skips_non_uuid_files, archive_programmatic_filter_and_system_messages, programmatic_sessions_are_recognized, store_listing_pages_before_reading_rows, title_sidecar_and_relocated_cwd, field_readers_match_ts, prompt_text_matches_ts_at_the_boundaries | `include_programmatic` (default `true`) drops SDK-entrypoint, nested and daemon sessions as TS `Zz`; ignored by the store form, as TS. `SDKSessionInfo.archived` from the archive mark, `Some(false)` after a later human prompt (TS `QVe`, prompt text through TS `Vs`). Rows as TS `Bl`; ties ordered by descending session id; the store form pages before it reads rows (TS `qft` / `Zft`). Not ported: TS `Hr` / `A2e` project-folder lookup (a folder name cut at 200 characters is matched by its transcripts' `cwd`, `CLAUDE_CODE_PROJECT_DIR_NAME`, the Linux hashed short name) and the drop of rows whose recorded `cwd` is another worktree; every local session function shares that lookup. |
| `listSubagents` | 1308 | `sessions::list_subagents` | done | subagent_messages_keep_sidechain_lines_and_read_meta_sidecar | none |
| `matchDeniedModels` | 1338 | `alpha::match_denied_models` | done | matches_families_versions_and_literals_like_the_cli, a_non_list_blocks_nothing | alpha (DECISIONS Q8); port of the CLI matcher with the same warning text. Sync; takes `deniedModels` as a JSON value. |
| `ORG_POLICY_LIMIT_PREFIXES` | 2801 | `types::constants::ORG_POLICY_LIMIT_PREFIXES` | done | - | `&[&str]`. |
| `prewarm` | 3228 | `alpha::prewarm`, `alpha::SpareProcess` (`claim`, `claimed`, `exited`, `close`), `alpha::ClaimError` | done | claim_writes_overlay_claim_and_options_in_ts_order_then_the_prompt, refused_claim_answers_the_prompt_with_not_claimed, refused_claim_with_an_overlay_never_sends_the_prompt, refused_overlay_closes_the_claimed_process_without_the_prompt, unclaimed_spare_that_exits_rejects_claimed_and_claim, closing_an_unclaimed_spare_rejects_claimed, refused_claim_lets_the_cli_process_exit, dropped_spare_leaves_no_process_or_parking_directory, streamed_claim_writes_messages_until_the_stream_ends, real_claude_cli_prewarm_and_claim, real_claude_cli_streamed_claim, real_claude_cli_refused_claim_gets_not_claimed | alpha (DECISIONS Q8); `--await-claim`, parked in `<config>/spares/spare-XXXXXX`. `claim` writes the overlay, `claim_session`, `set_model`, `set_max_thinking_tokens`, the following overlay keys and the prompt in TS order and returns the session without waiting; with an overlay the prompt waits for the claim and overlay answers. A refused claim gets the CLI's `not_claimed` error result, stdin is closed and the process exits. `claimed` rejects with a `ClaimError` (`message` with the TS reason prefix, `claim` as TS `.claim`): CLI refusals, `spare_exited`, `spare_closed`, `settings_not_applied`, `option_not_applied`. The prompt is a `QueryPrompt`: a string is a single user turn; a `QueryPrompt::messages` stream keeps stdin open while it yields and closes it once it has ended and the run is over (TS `AsyncIterable`). `initialize_timeout_ms` (default 60000) counts throughout, as TS. Rust's sync `initialization_result()` cannot wait for the claim: it describes the claimed session once `claimed` has settled. |
| `query` | 3934 | `query::query`, `query::stream_query`, `client::ClaudeAgentClient` | done | stream_query_yields_messages_as_they_arrive | TS `Query` is an async generator with control methods; Rust splits it: `stream_query` for the message stream, `ClaudeAgentClient::connect_with_prompt` / `connect_with_stream` + `receive_messages` for the controllable handle (every `Query` method). |
| `renameSession` | 3945 | `sessions::rename_session` | done | rename_appends_custom_title_line_and_skips_empty_stubs | A missing session gives `error_code() == Some("SESSION_NOT_FOUND")` (TS `code`). |
| `resolveSettings` | 4048 | `alpha::resolve_settings` | done | file_tiers_follow_precedence_and_per_source_filtering, a_file_that_is_not_a_json_object_is_skipped, a_file_that_fails_the_settings_schema_does_not_load, a_type_error_outside_a_catch_stops_the_file, a_catch_field_that_fails_is_dropped_or_substituted, transforms_and_preprocessors_apply, unknown_keys_pass_at_the_top_and_strip_where_zod_strips, values_nested_too_deep_are_cut, sanitizers_drop_invalid_entries_before_the_schema, hook_sanitizing_drops_bad_entries_but_stops_on_guard_hooks, schema_regexes_and_urls_follow_js, credential_mask_patterns_compile_as_js, js_capture_groups_matches_node, every_builtin_the_schema_names_is_known, a_remembered_checkout_root_adds_only_its_local_restrictions, checkout_marker_is_the_sha256_hex_of_the_folder, managed_documents_read_with_the_policy_tolerant_schema, a_document_of_substitutes_only_binds_beside_the_next_source, managed_files_drop_ins_and_first_wins, managed_sources_merge_when_the_top_source_says_so, host_managed_settings_yield_to_an_admin_unless_it_merges, an_override_replaces_the_machine_policy, a_managed_profile_is_read_with_plutil, a_profile_found_gone_is_dropped_once_a_second_read_agrees, wsl_inherits_windows_policy_only_when_an_admin_opts_in, held_writable_managed_file_keeps_only_restrictive_keys, managed_file_this_account_cannot_change_is_taken_whole, outside_a_cloud_session_managed_files_are_taken_whole, held_only_file_lets_the_host_and_a_weak_server_tier_bind, host_managed_settings_keep_only_restrictive_keys, an_allow_list_only_a_held_file_sets_gives_way_to_the_host, every_admin_tier_locks_the_host_and_remote_control_needs_a_machine_yes, override_drops_ignored_and_refused_keys, env_union_takes_each_key_from_the_highest_tier, registry_text_and_per_user_documents, merge_follows_the_cli_rule, a_git_url_wildcard_is_read_as_ts_does, mdm_documents_are_named_by_the_source_read, a_profile_plutil_rejects_ends_the_walk_unless_it_lints, mode_bits_decide_who_could_write_a_managed_file, a_link_into_a_share_or_with_climbing_text_is_judged_as_ts_ah, network_paths_are_told_by_spelling_and_by_links | alpha (DECISIONS Q8); port of the CLI engine as TS `n5` runs it on a host (bundle `core-htp8sts0.mjs`, 0.3.352): user/project/local with managed-only keys dropped (`$O`), the CLI settings schema (`Qi`: depth cut, `Fs` sanitizers, zod `Ui`; schema statically extracted by `parity/extract_settings_schema.mjs` into `src/alpha/settings_schema.json`, a file that fails does not load) and the `defaultMode` move; the deny side of a remembered checkout root's `settings.local.json`; policy server-managed > MDM (macOS plist via `plutil`; Windows HKLM via `reg.exe` or `readRegistryPolicy`; WSL via `/mnt/c` reg.exe and the Windows folder under `wslInheritsWindowsSettings`) > `managed-settings.json` + drop-ins, first-wins or `managedSourcesBehavior: "merge"` (`ea`), env union, `managedSettings` gated by `parentSettingsBehavior`, HKCU last; MDM process-wide cache as TS `LR` (30 min / 6 h / retry and loss rules); cloud cowork session holds writable managed files to their restrictive part (`Jl`/`ky`); `managedSettingsOverride` report; `machinePolicy.didNotLoad`. As TS: `policyHelper` never runs, `~/.claude/remote-settings.json` is not read; the host-provider branch (`hostManagedProvider`, `Jk`) is unreachable from `n5`, which never sets it. Managed documents (files, MDM, server-managed, `managedSettings`, the override) go through the policy-tolerant schema (`_k`: `Fs` in policy mode, then `lu`, hand-ported in `src/alpha/managed.rs` over the extracted schema and restrictive table, since `lu` is closures and not schema data): failed fields drop, locks read restrictive, lists keep valid entries, unreadable AWS pairs are repaired (`Pn`), a document of substitutes only ranks as one without policy (`sa`/`cp`), and a later file's substituted `defaultMode` does not displace an inert one (`pk` floors). Cloud session: `heldAllowLists` gives a held allow-list's place to the host (`Wp`) and yields to a tier above it (`$p`); host locks come from every admin tier (`ni`); under WSL an MDM reading that did not load reads no managed file, and an unreadable opt-in reads the Windows folder (`hO`). No-ops in TS's SDK host, so not ported: `lostSignInPins` (never read), WSL `heldDocuments` (`HO` exempts WSL's `reg.exe`, so `sd` never holds the registry), `dd`'s binding of non-losing lower tiers (only an MDM document without policy content can be one). Credential-mask `extract` and marketplace `hostPattern`/`pathPattern` patterns are checked as TS's flagless `new RegExp(p)` (`H_`, `g_`) with `regress` plus the non-Unicode-mode rules it skips (UTF-16 code units, no `\u{…}` or `\uLead\uTrail` pair, no quantified `\b`/`\B`); differential fuzz `parity/regexp_fuzz.mjs` (ignored test `js_capture_groups_matches_node`) found 0 mismatches in 1.7M patterns against node v26.15.0; merged tiers re-pair `awsPairs` (`eR` / `VO`). A cloud session decides which managed files are account-writable by TS `Xl` (mode bits `xu`, link check `ah`, `access`, the folder walk `uh`); `ah` places the document and its folder with `wu` (`src/alpha/netpath.rs`): a network spelling (`po`: UNC `B`/`qo`, automount `zo` with `yl` folding, macOS `/Network` `ir` and `Ne`, minus `Ee`'s `//wsl$`), then the walk `fn`/`Hu` with `ah`'s options `ih` (network paths surface raw via `Mu`/`ss`/`Fu`, an unreadable name is `Ce` by `Iu`, link text with `..` is opaque `_t` by `nf`), then `realpath`; TS uses no `statfs` here. `Xl` never runs on Windows, so only the POSIX side is ported; the UNC and `\??\` rules apply to link text. Compared with the copied TS functions in node v26.15.0: 0 mismatches on 300k generated paths for each lexical rule (darwin and linux `process.platform`), and every fixture link but one fd-dependent `/dev/fd/3` row. Managed documents: `fN` always completes its walk and its fatal report is ignored, so `lu` drops `hooks` only when what is left fails the schema; `ru` checks a git URL's wildcard with `E_` and its URL helpers (WHATWG URLs via `url::quirks`); MDM documents carry `sd`'s names (the plist label, or `Registry: HKLM|HKCU\SOFTWARE\Policies\ClaudeCode\Settings`), which seed repaired AWS pair names; the plist walk follows `bl` (a plist `plutil` rejects is linted: one that lints goes unanswered and the walk goes on, one that does not ends the walk unloaded). |
| `startup` | 11622 | `alpha::startup`, `alpha::WarmQuery` | done | startup_initializes_before_the_prompt_then_runs_one_turn, startup_query_streams_messages_until_the_stream_ends, startup_does_not_count_startup_hook_time, startup_counts_a_stall_an_explicit_timeout_and_hooks_past_ten_minutes | alpha (DECISIONS Q8); `WarmQuery::query` takes a `QueryPrompt` (a string is a single user turn; a `QueryPrompt::messages` stream keeps stdin open until it ends, as TS) and returns the connected `ClaudeAgentClient`. Timeout as TS `oU`: `initialize_timeout_ms` (default 60000) is counted time; without a value, time with a SessionStart or Setup hook reported running (`hook_started` until `hook_response`) is not counted, for at most 10 minutes, and the error says how much was not counted. Sign-in time counts, as in TS: TS stops for `auth_status` only with an option `sdk.d.ts` does not declare (`onStartupAuthStatus`). |
| `SYSTEM_PROMPT_DYNAMIC_BOUNDARY` | 11740 | `types::agent_options::SYSTEM_PROMPT_DYNAMIC_BOUNDARY` | done | initialize_request_carries_initialize_only_options | none |
| `tagSession` | 11748 | `sessions::tag_session` | done | tag_lines_start_with_type_and_are_visible_to_lite_parse | A missing session gives `error_code() == Some("SESSION_NOT_FOUND")` (same path as `rename_session`). |
| `tool` | 11817 | `mcp::tool`, `mcp::async_tool` | done | sdk_mcp_tool_helper_registers_and_calls_tool, tool_meta_server_instructions_and_always_load_reach_the_wire | `searchHint`/`alwaysLoad` are `SdkMcpTool::search_hint` / `always_load`, sent as `_meta["anthropic/searchHint"]` / `["anthropic/alwaysLoad"]`. |
| `zod input schemas (tool inputSchema)` | 11817 | `mcp::SdkMcpTool` (JSON Schema `Value`) | skip-ts-only | input_schemas_are_normalized | Zod is a TS library; Rust takes a JSON Schema. |
| `unarchiveSession` | 11917 | `sessions::unarchive_session` | done | archive_programmatic_filter_and_system_messages | Same sidecar, `archived:false`. |
| `USAGE_LIMIT_ERROR_PREFIXES` | 11926 | `types::constants::USAGE_LIMIT_ERROR_PREFIXES` | done | - | `&[&str]`. |
| `USAGE_TRANSITION_PREFIXES` | 11934 | `types::constants::USAGE_TRANSITION_PREFIXES` | done | - | `&[&str]`. |
| `USAGE_WARNING_PREFIXES` | 11944 | `types::constants::USAGE_WARNING_PREFIXES` | done | - | `&[&str]`. |

## 6. `SDKMessage` members (sdk.d.ts 6336)

Rust: `types::messages::Message::Output(claude_codes::ClaudeOutput)` (claude-codes 2.1.351). System
messages are `ClaudeOutput::System` with `SystemSubtype` and a typed view through
`SystemMessage::as_known_system_event` (`KnownSystemEvent`). A top-level `type` that claude-codes
does not know is `Message::Unknown`. A `user` message is `Message::User(SdkUserMessage)`, which
keeps its `session_id` as any string.

| TS name | sdk.d.ts line | Rust mapping | status | verified-by | notes |
|---|---|---|---|---|---|
| `SDKAssistantMessage` | 4398 | `claude_codes::ClaudeOutput::Assistant` | done | deserializes_assistant_message_with_nested_metadata_and_server_tools | none |
| `SDKUserMessage` | 7759 | `types::messages::Message::User` (`types::messages::SdkUserMessage`) | done | deserializes_user_message_from_cli_wire_shape, user_session_id_is_kept_as_received_and_round_trips, user_null_session_id_is_absent_and_a_non_string_one_is_corrupt | TS `session_id?: string`; `claude_codes::io::UserMessage` holds only a UUID, so `SdkUserMessage` wraps it (`payload`, its `session_id` always `None`) and keeps `session_id: Option<String>` as received (DECISIONS Q11). Absent or `null` is `None`; `""` and any string survive parsing and serialization. `sessionId` is read as an alias and written back as `session_id`. |
| `SDKUserMessageReplay` | 7886 | `types::messages::Message::User` (`payload.is_replay`) | done | user_session_id_is_kept_as_received_and_round_trips | TS `session_id: string` (any string); kept as received, as for `SDKUserMessage`. |
| `SDKResultMessage` | 7077 | `claude_codes::ClaudeOutput::Result` | done | deserializes_result_message_current_fields | Success and error subtypes. |
| `SDKSystemMessage` | 7346 | `claude_codes::KnownSystemEvent::Init` | done | system_init_typed_view | Subtype `init`. |
| `SDKPartialAssistantMessage` | 6762 | `claude_codes::ClaudeOutput::StreamEvent` | done | stream_event_carries_user_message_uuids | Type `stream_event`. |
| `SDKCompactBoundaryMessage` | 4568 | `claude_codes::KnownSystemEvent::CompactBoundary` | done | system_message_round_trips_its_raw_payload | none |
| `SDKStatusMessage` | 7326 | `claude_codes::KnownSystemEvent::Status` | done | - | none |
| `SDKAPIRetryMessage` | 4367 | `claude_codes::KnownSystemEvent::ApiRetry` | done | - | none |
| `SDKControlRequestProgressMessage` | 6189 | `claude_codes::KnownSystemEvent::ControlRequestProgress` | done | - | none |
| `SDKModelRefusalFallbackMessage` | 6687 | `claude_codes::KnownSystemEvent::ModelRefusalFallback` | done | - | none |
| `SDKModelRefusalNoFallbackMessage` | 6727 | `claude_codes::KnownSystemEvent::ModelRefusalNoFallback` | done | - | none |
| `SDKLocalCommandOutputMessage` | 6526 | `claude_codes::KnownSystemEvent::LocalCommandOutput` | done | - | none |
| `SDKHookStartedMessage` | 6464 | `claude_codes::KnownSystemEvent::HookStarted` | done | system_messages_with_partial_payloads_still_reach_the_caller | none |
| `SDKHookProgressMessage` | 6433 | `claude_codes::KnownSystemEvent::HookProgress` | done | - | none |
| `SDKHookResponseMessage` | 6448 | `claude_codes::KnownSystemEvent::HookResponse` | done | parser_returns_typed_hook_system_messages | none |
| `SDKPluginInstallMessage` | 6901 | `claude_codes::KnownSystemEvent::PluginInstall` | done | - | none |
| `SDKToolProgressMessage` | 7650 | `claude_codes::ClaudeOutput::ToolProgress` | done | - | none |
| `SDKAuthStatusMessage` | 4497 | `claude_codes::ClaudeOutput::AuthStatus` | done | - | none |
| `SDKTaskNotificationMessage` | 7462 | `claude_codes::KnownSystemEvent::TaskNotification` | done | - | none |
| `SDKTaskStartedMessage` | 7553 | `claude_codes::KnownSystemEvent::TaskStarted` | done | system_messages_with_partial_payloads_still_reach_the_caller | none |
| `SDKTaskUpdatedMessage` | 7607 | `claude_codes::KnownSystemEvent::TaskUpdated` | done | parser_returns_typed_task_updated_message_with_status_from_patch | none |
| `SDKTaskProgressMessage` | 7519 | `claude_codes::KnownSystemEvent::TaskProgress` | done | parser_returns_typed_task_system_messages | none |
| `SDKBackgroundTasksChangedMessage` | 4511 | `claude_codes::KnownSystemEvent::BackgroundTasksChanged` | done | - | none |
| `SDKThinkingTokensMessage` | 7637 | `claude_codes::KnownSystemEvent::ThinkingTokens` | done | - | none |
| `SDKSessionStateChangedMessage` | 7269 | `claude_codes::KnownSystemEvent::SessionStateChanged` | done | sdk_host_only_session_state_frames_are_not_yielded | none |
| `SDKWorkerShuttingDownMessage` | 7996 | `claude_codes::KnownSystemEvent::WorkerShuttingDown` | done | - | none |
| `SDKCommandsChangedMessage` | 4559 | `claude_codes::KnownSystemEvent::CommandsChanged` | done | - | none |
| `SDKNotificationMessage` | 6744 | `claude_codes::KnownSystemEvent::Notification` | done | - | none |
| `SDKFilesPersistedEvent` | 6383 | `claude_codes::KnownSystemEvent::FilesPersisted` | done | - | none |
| `SDKToolUseSummaryMessage` | 7674 | `claude_codes::ClaudeOutput::ToolUseSummary` | done | - | none |
| `SDKMemoryRecallMessage` | 6562 | `claude_codes::KnownSystemEvent::MemoryRecall` | done | - | none |
| `SDKRateLimitEvent` | 6926 | `claude_codes::ClaudeOutput::RateLimitEvent` | done | parser_accepts_rate_limit_wire_values | none |
| `SDKElicitationCompleteMessage` | 6373 | `claude_codes::KnownSystemEvent::ElicitationComplete` | done | - | none |
| `SDKPermissionDeniedMessage` | 6805 | `claude_codes::KnownSystemEvent::PermissionDenied` | done | - | none |
| `SDKPromptSuggestionMessage` | 6915 | `claude_codes::ClaudeOutput::PromptSuggestion` | done | - | none |
| `SDKMirrorErrorMessage` | 6670 | `claude_codes::KnownSystemEvent::MirrorError` | done | mirror_error_exposes_typed_session_key | none |
| `SDKInformationalMessage` | 6481 | `claude_codes::KnownSystemEvent::Informational` | done | - | none |
| `SDKConversationResetMessage` | 6343 | `claude_codes::ClaudeOutput::ConversationReset` | done | conversation_reset_message_parses_and_requires_fields | none |
| `SDKSessionWritesLostMessage` | 7281 | `claude_codes::KnownSystemEvent::SessionWritesLost` | done | - | none |

## 7. Python-isms

Behavior and names left over from the Python port that TS does not have.

| item | status | notes |
|---|---|---|
| `ClaudeSDKClient` alias | done | Removed; use `ClaudeAgentClient`. |
| `py_repr` (cli_args, sdk_mcp) | done | Rust/JSON rendering in error text and schema-validation messages. |
| `py_isspace`, `py_strip`, `py_rstrip` | done | `str::trim` / `trim_end` (Unicode White_Space, close to JS `trim()`). |
| `python_float_str` | done | `--max-budget-usd` uses JS number formatting. |
| `py_json` module | done | New writes use `serde_json`; readers accept old `\uXXXX`-escaped and new UTF-8 transcripts (DECISIONS Q10). Verified by `lite_reads_escaped_and_raw_utf8_split_at_window_edges`. |
| skills -> setting-sources default | done | `--setting-sources` only when set, as TS. |
| `get_server_info` -> `initialization_result` | done | TS `initializationResult()`. |
| `DEFAULT_SESSION_ID` `"default"` -> `""` | done | TS writes `session_id: ""` on prompts. |
| Python comment and doc sweep | done | Comments, docs and error text refer to the TS SDK. |
| `convert_hook_output_for_cli` `async_`/`continue_` rename | done | Removed; hook output is sent as returned (only the object check stays). |
| `SystemPromptPreset` / `ThinkingConfig` snake_case keys vs TS camelCase | done | camelCase (`excludeDynamicSections`, `budgetTokens`); snake_case accepted on input. |
