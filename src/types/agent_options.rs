use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::*;

#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ClaudeAgentOptions {
    pub tools: Vec<String>,
    pub tools_set: bool,
    pub tools_preset: Option<ToolsPreset>,
    pub allowed_tools: Vec<String>,
    pub system_prompt: Option<String>,
    pub system_prompt_preset: Option<SystemPromptPreset>,
    pub system_prompt_file: Option<SystemPromptFile>,
    /// A custom system prompt that can also set `snapshot`. Sent in the initialize request's `systemPrompt`.
    pub system_prompt_custom: Option<SystemPromptCustom>,
    pub mcp_servers: HashMap<String, MCPServerConfig>,
    pub mcp_servers_config: Option<String>,
    pub permission_mode: Option<PermissionMode>,
    pub continue_conversation: bool,
    pub resume: Option<String>,
    pub session_id: Option<String>,
    pub fork_session: bool,
    /// When resuming, only load the conversation up to and including the
    /// message with this UUID. Use with `resume` (and usually `fork_session`)
    /// to branch from an earlier point in the conversation.
    pub resume_session_at: Option<String>,
    /// With `resume_session_at`: the UUID of the user prompt whose turn this
    /// truncating resume intends to discard.
    ///
    /// The CLI validates at load time that every transcript entry after the
    /// `resume_session_at` point is attributable to that turn and refuses the
    /// resume otherwise. A refusal surfaces as an error (currently a
    /// [`crate::ProcessError`]) whose message contains
    /// `Resume rejected by --resume-drops-turn:`. Treat it as deterministic:
    /// clear the pending fork target and resume plainly rather than retrying
    /// the same request. `Some("")` is forwarded as-is so the CLI rejects it.
    pub resume_drops_turn: Option<String>,
    pub max_turns: Option<i32>,
    pub max_budget_usd: Option<f64>,
    pub task_budget: Option<TaskBudget>,
    pub disallowed_tools: Vec<String>,
    pub model: Option<String>,
    pub fallback_model: Option<String>,
    pub betas: Vec<SdkBeta>,
    pub permission_prompt_tool_name: Option<String>,
    pub cwd: Option<String>,
    pub cli_path: Option<String>,
    pub settings: Option<String>,
    pub add_dirs: Vec<String>,
    /// Environment of the Claude Code process, as TS `env`.
    ///
    /// `None` (the default) inherits this process's environment. `Some(map)`
    /// REPLACES it entirely: the CLI gets only `map` plus what the SDK sets
    /// as TS does (`CLAUDE_CODE_ENTRYPOINT` and `CLAUDE_AGENT_SDK_VERSION`
    /// when absent or empty, `client_app`, `enable_file_checkpointing`,
    /// `tool_config`, the session-state flag, `DEBUG` from
    /// `DEBUG_CLAUDE_AGENT_SDK`, `BUN_ENABLE_CRASH_REPORTING=0`) and minus
    /// `NODE_OPTIONS`. To keep `PATH`, `HOME`, credentials and the rest, start
    /// from the current environment:
    ///
    /// ```
    /// # use std::collections::HashMap;
    /// let mut env: HashMap<String, String> = std::env::vars().collect();
    /// env.insert("CLAUDE_AGENT_SDK_CLIENT_APP".into(), "my-app/1.0.0".into());
    /// let options = sei_claude_agent_sdk::ClaudeAgentOptions::builder().env(env).build();
    /// ```
    ///
    /// The builder's `env_var` does this for you: on the first call it copies
    /// the current environment (minus `CLAUDE_AGENT_SDK_VERSION` and the
    /// variables for options TS hides, which an omitted `env` does not pass
    /// on either), then adds the variable. The `claude` executable (also
    /// a bare `cli_path` name) is located with this process's `PATH` before
    /// the child's environment is applied, so an empty or custom map still
    /// finds it.
    pub env: Option<HashMap<String, String>>,
    /// Arbitrary extra CLI flags, emitted in insertion order as `--flag`
    /// (value `None`), `--flag=value` (value starting with `-`), or
    /// `--flag value`.
    pub extra_args: Vec<(String, Option<String>)>,
    pub include_partial_messages: bool,
    pub include_hook_events: bool,
    /// Forward subagent text and thinking blocks as messages in the stream
    /// (initialize `forwardSubagentText`). Like every `Option<bool>`
    /// initialize flag here, `None` leaves the key out and `Some(false)`
    /// sends `false`, as TS.
    pub forward_subagent_text: Option<bool>,
    /// Deliver every prompt to Claude as written: every outgoing user message
    /// is marked `client_composed: true`, so Claude Code does no `@path`
    /// expansion or slash-command dispatch. Requires Claude Code 2.1.248+.
    pub verbatim_prompts: bool,
    pub strict_mcp_config: bool,
    pub setting_sources: Option<Vec<SettingSource>>,
    pub skills: Option<SkillsConfig>,
    pub sandbox: Option<SandboxSettings>,
    pub plugins: Vec<SDKPluginConfig>,
    pub max_thinking_tokens: Option<i32>,
    pub thinking: Option<ThinkingConfig>,
    pub effort: Option<EffortLevel>,
    pub output_format: Option<serde_json::Map<String, serde_json::Value>>,
    pub enable_file_checkpointing: bool,
    /// Receives the CLI's stderr as it arrives, in chunks (not lines), as TS
    /// `stderr`. With or without it, the CLI's stderr never reaches this
    /// process's own.
    pub stderr: Option<StderrCallback>,
    pub can_use_tool: Option<CanUseToolCallback>,
    /// Answers MCP elicitation requests (TS `onElicitation`). Without it,
    /// every elicitation is declined, as TS.
    pub on_elicitation: Option<OnElicitationCallback>,
    /// Renders blocking dialogs (TS `onUserDialog`). Without it, dialog
    /// requests get no answer, as TS: another client may be the renderer,
    /// and the CLI's deadline settles them.
    pub on_user_dialog: Option<OnUserDialogCallback>,
    /// Dialog kinds `on_user_dialog` can render, sent on initialize (TS
    /// `supportedDialogKinds`). The CLI emits only declared kinds. A
    /// non-empty list requires `on_user_dialog`.
    pub supported_dialog_kinds: Option<Vec<String>>,
    /// The control request subtypes this host answers (TS
    /// `allowedControlRequests`, read at runtime, not declared in
    /// `sdk.d.ts`). Any other gets the error `Control request not allowed by
    /// this host`; an empty list refuses every request. Not sent to the CLI.
    pub allowed_control_requests: Option<Vec<String>>,
    pub sdk_mcp_servers: HashMap<String, crate::mcp::SimpleMCPServer>,
    pub hooks: HookMap,
    pub agents: HashMap<String, AgentDefinition>,
    pub session_store: Option<crate::session_store::SessionStoreHandle>,
    pub session_store_flush: SessionStoreFlushMode,
    pub load_timeout_ms: i32,
    /// Your app/library identifier (e.g. `"my-app/1.0.0"`), sent on requests
    /// to the API via `CLAUDE_AGENT_SDK_CLIENT_APP`. The value must be valid
    /// in an HTTP header: a character above U+00FF stops every request.
    /// `Some("")` sends no identifier (opt-out) and wins over `env`.
    pub client_app: Option<String>,
    /// The trusted checkout `cwd` is a worktree of (`--project-config-root`).
    /// Project settings, `.mcp.json` and the `.claude` config trees come from
    /// here instead of `cwd`. Absolute path.
    pub project_config_root: Option<String>,
    /// Agent for the main thread (`--agent <name>`). The agent must be
    /// defined in `agents` or in settings.
    pub agent: Option<String>,
    /// Verbose debug logging (`--debug`). Ignored when `debug_file` is set.
    pub debug: bool,
    /// Write debug logs to this file (`--debug-file <path>`); implies debug.
    pub debug_file: Option<String>,
    /// `false` keeps the session off disk (`--no-session-persistence`): it
    /// cannot be resumed later. Cannot be combined with `session_store`.
    /// Default `true`.
    pub persist_session: bool,
    /// Must be `true` to use `PermissionMode::BypassPermissions`
    /// (`--allow-dangerously-skip-permissions`).
    pub allow_dangerously_skip_permissions: bool,
    /// Who answers permission prompts (`--permission-prompts`).
    pub permission_prompts: Option<PermissionPrompts>,
    /// Policy-tier settings from the embedding app (`--managed-settings
    /// <json>`). A JSON object in the settings schema.
    pub managed_settings: Option<serde_json::Value>,
    /// Per-tool configuration for built-in tools (sent as environment
    /// variables).
    pub tool_config: Option<ToolConfig>,
    /// How stdio/SSE/HTTP `mcp_servers` and the names of in-process
    /// `sdk_mcp_servers` reach the CLI. `Initialize` keeps server `env` and
    /// `headers` off the command line; it needs Claude Code 2.1.326+.
    /// Default `Auto`: `Initialize` on 2.1.326+, else `Argv`. A raw
    /// `mcp_servers_config` always goes on argv. See [`Delivery`].
    pub mcp_servers_delivery: Delivery,
    /// How inline `settings` (a JSON object string, merged with `sandbox`)
    /// reach the CLI; a settings file path always goes on argv.
    /// `Initialize` needs Claude Code 2.1.327+. `None` behaves as `Argv`, as
    /// in TS, but with inline settings and an explicit `cli_path` or a
    /// custom transport it logs TS's deprecation warning once per process.
    /// See [`Delivery`].
    pub settings_delivery: Option<Delivery>,
    /// How `plugins` reach the CLI. `Initialize` keeps the command line short
    /// whatever the plugin count; it needs Claude Code 2.1.261+. Defaults to
    /// `Argv`, as in TS. See [`Delivery`].
    pub plugin_delivery: Delivery,
    /// Title for a new session (initialize `title`); a resumed session keeps
    /// its own.
    pub title: Option<String>,
    /// Replaces the default workflow body of the plan-mode reminder
    /// (initialize `planModeInstructions`).
    pub plan_mode_instructions: Option<String>,
    /// Tool-name aliases applied before name resolution, such as
    /// `Bash -> mcp__workspace__bash` (initialize `toolAliases`). Single hop.
    pub tool_aliases: HashMap<String, String>,
    /// Emit a `prompt_suggestion` message after each turn (initialize
    /// `promptSuggestions`).
    pub prompt_suggestions: Option<bool>,
    /// AI-generated progress summaries for running subagents on
    /// `task_progress` (initialize `agentProgressSummaries`).
    pub agent_progress_summaries: Option<bool>,
    /// This consumer renders a per-task stop control (`stop_task`), so an
    /// interrupt spares background tasks (initialize `perTaskStopAffordance`).
    pub per_task_stop_affordance: Option<bool>,
    /// Where auto mode's safety check is unavailable, ask `can_use_tool`
    /// (with `autoModeUnchecked`) instead of refusing. Set it only if a
    /// person answers (initialize `askWhenAutoModeCannotCheck`).
    pub ask_when_auto_mode_cannot_check: Option<bool>,
    // The options below are read by TS at runtime but not declared in
    // `sdk.d.ts`; each follows TS 0.3.352 `vU`/`nU`/`ph`.
    /// Text appended to every subagent's system prompt (initialize
    /// `appendSubagentSystemPrompt`).
    pub append_subagent_system_prompt: Option<String>,
    /// MCP tools that run code, by server name, e.g. `{"workspace":
    /// ["bash"]}` (initialize `codeRunningMcpTools`). Read from the first
    /// initialize only.
    pub code_running_mcp_tools: Option<HashMap<String, Vec<String>>>,
    /// MCP servers exempt from web-search isolation (initialize
    /// `webSearchIsolationExemptMcpServers`).
    pub web_search_isolation_exempt_mcp_servers: Option<Vec<String>>,
    /// This consumer handles a rapid follow-up stopping the running turn
    /// (initialize `rapidFollowupPreempt`).
    pub rapid_followup_preempt: Option<bool>,
    /// Forward the tool calls of nested subagents (initialize
    /// `forwardNestedSubagentToolCalls`).
    pub forward_nested_subagent_tool_calls: Option<bool>,
    /// This host offers auto mode when a session launched in
    /// `bypassPermissions` is switched back (initialize
    /// `offersBypassSwitchBack`).
    pub offers_bypass_switch_back: Option<bool>,
    /// This host keeps `bypassPermissions` held until the user answers
    /// (initialize `keepsBypassHeld`).
    pub keeps_bypass_held: Option<bool>,
    /// The host's attestation that the user accepted the workspace trust
    /// dialog (initialize `workspaceTrust`). With `accepted: true` it needs
    /// an absolute `directory` (POSIX or Windows); otherwise it is dropped
    /// with a warning, as TS. `prewarm` drops it too: pass it to
    /// `ClaimOptions` instead.
    pub workspace_trust: Option<WorkspaceTrust>,
    /// How `disallowed_tools` reach the CLI. `Initialize` sends them in the
    /// initialize request (`--initialize-fields=disallowedTools`) and ends
    /// the session unless the answer confirms `disallowed_tools_applied`;
    /// it needs Claude Code 2.1.327+. Default `Argv`, as TS.
    pub disallowed_tools_delivery: Delivery,
    /// How `add_dirs` reach the CLI, as `disallowed_tools_delivery`
    /// (`additional_directories_applied`); it needs Claude Code 2.1.336+.
    /// Default `Argv`, as TS.
    pub additional_directories_delivery: Delivery,
    /// How `managed_settings` reach the CLI. `Initialize` sends
    /// `--managed-settings-in-initialize` and the settings in initialize,
    /// and ends the session unless the answer confirms
    /// `managed_settings_applied`; it needs Claude Code 2.1.323+. Default
    /// `Argv`, as TS.
    pub managed_settings_delivery: Delivery,
    /// A workload tag, sent as `--workload <tag>` after `extra_args`.
    pub workload: Option<String>,
    /// Pass the CLI flags in `CLAUDE_CODE_ARGS_FROM_ENV` (a JSON list) with
    /// `--args-from-env`, unless the JSON is over 120000 bytes or a flag
    /// holds a NUL character.
    pub args_in_environment: bool,
    /// Spawns the CLI from the prepared command (TS `hostSpawn`, which
    /// replaces `child_process.spawn`). Default: `Command::spawn`.
    pub host_spawn: Option<HostSpawnCallback>,
    /// Called with the CLI's process id right after it is spawned.
    pub on_process_spawned: Option<ProcessSpawnedCallback>,
    /// Called once with the CLI's exit code (`None` when a signal ended
    /// it) when the transport sees it exit.
    pub on_process_exit: Option<ProcessExitCallback>,
    /// Supplies an OAuth access token when the CLI asks
    /// (`oauth_token_refresh`); sets `CLAUDE_CODE_SDK_HAS_OAUTH_REFRESH=1`.
    pub get_oauth_token: Option<GetOAuthTokenCallback>,
    /// Supplies a host auth token when the CLI asks
    /// (`host_auth_token_refresh`); sets
    /// `CLAUDE_CODE_SDK_HAS_HOST_AUTH_REFRESH=1`.
    pub get_host_auth_token: Option<GetHostAuthTokenCallback>,
}

/// The host's workspace trust attestation (TS `workspaceTrust`, read at
/// runtime, not declared in `sdk.d.ts`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct WorkspaceTrust {
    /// The user accepted the trust dialog for `directory`.
    pub accepted: bool,
    /// The trusted folder, as it exists where Claude Code runs. Must be
    /// absolute when `accepted`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory: Option<String>,
}

impl WorkspaceTrust {
    /// TS `xie`: an accepted attestation without an absolute (POSIX or
    /// Windows) directory is dropped with a warning.
    pub(crate) fn checked(trust: Option<&Self>) -> Option<&Self> {
        let absolute =
            |dir: &str| dir.starts_with('/') || crate::alpha::netpath::win32::is_absolute(dir);
        let trust = trust?;
        if trust.accepted && !trust.directory.as_deref().is_some_and(absolute) {
            tracing::warn!(
                "workspaceTrust ignored: accepted requires an absolute directory, as it exists where Claude Code runs"
            );
            return None;
        }
        Some(trust)
    }
}

/// How an option reaches the CLI: on its command line or in the
/// `initialize` request over stdin (TS `*Delivery`).
///
/// `Auto` (the default for `mcp_servers_delivery`) uses `Initialize` when
/// `claude --version` reports a version that reads the option from
/// initialize, and `Argv` when it is older, cannot be read, or
/// `CLAUDE_AGENT_SDK_SKIP_VERSION_CHECK` is set. The other options
/// (`plugin_delivery`, `managed_settings_delivery`,
/// `disallowed_tools_delivery`, `additional_directories_delivery`) default
/// to `Argv`, as TS; `settings_delivery` is unset (`None`), which behaves as
/// `Argv`. An explicit `Initialize` fails before spawn when the CLI is known
/// to be too old. With a custom transport no version is known: `Auto` means
/// `Argv`. On every CLI new enough for TS's defaults this is TS behavior
/// (DECISIONS Q7, Q13).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Delivery {
    #[default]
    Auto,
    Argv,
    Initialize,
}

impl Default for ClaudeAgentOptions {
    fn default() -> Self {
        Self {
            tools: Vec::new(),
            tools_set: false,
            tools_preset: None,
            allowed_tools: Vec::new(),
            system_prompt: None,
            system_prompt_preset: None,
            system_prompt_file: None,
            system_prompt_custom: None,
            mcp_servers: HashMap::new(),
            mcp_servers_config: None,
            permission_mode: None,
            continue_conversation: false,
            resume: None,
            session_id: None,
            fork_session: false,
            resume_session_at: None,
            resume_drops_turn: None,
            max_turns: None,
            max_budget_usd: None,
            task_budget: None,
            disallowed_tools: Vec::new(),
            model: None,
            fallback_model: None,
            betas: Vec::new(),
            permission_prompt_tool_name: None,
            cwd: None,
            cli_path: None,
            settings: None,
            add_dirs: Vec::new(),
            env: None,
            extra_args: Vec::new(),
            include_partial_messages: false,
            include_hook_events: false,
            forward_subagent_text: None,
            verbatim_prompts: false,
            strict_mcp_config: false,
            setting_sources: None,
            skills: None,
            sandbox: None,
            plugins: Vec::new(),
            max_thinking_tokens: None,
            thinking: None,
            effort: None,
            output_format: None,
            enable_file_checkpointing: false,
            stderr: None,
            can_use_tool: None,
            on_elicitation: None,
            on_user_dialog: None,
            supported_dialog_kinds: None,
            allowed_control_requests: None,
            sdk_mcp_servers: HashMap::new(),
            hooks: HashMap::new(),
            agents: HashMap::new(),
            session_store: None,
            session_store_flush: SessionStoreFlushMode::Batched,
            load_timeout_ms: 60_000,
            client_app: None,
            project_config_root: None,
            agent: None,
            debug: false,
            debug_file: None,
            persist_session: true,
            allow_dangerously_skip_permissions: false,
            permission_prompts: None,
            managed_settings: None,
            tool_config: None,
            mcp_servers_delivery: Delivery::Auto,
            settings_delivery: None,
            plugin_delivery: Delivery::Argv,
            title: None,
            plan_mode_instructions: None,
            tool_aliases: HashMap::new(),
            prompt_suggestions: None,
            agent_progress_summaries: None,
            per_task_stop_affordance: None,
            ask_when_auto_mode_cannot_check: None,
            append_subagent_system_prompt: None,
            code_running_mcp_tools: None,
            web_search_isolation_exempt_mcp_servers: None,
            rapid_followup_preempt: None,
            forward_nested_subagent_tool_calls: None,
            offers_bypass_switch_back: None,
            keeps_bypass_held: None,
            workspace_trust: None,
            disallowed_tools_delivery: Delivery::Argv,
            additional_directories_delivery: Delivery::Argv,
            managed_settings_delivery: Delivery::Argv,
            workload: None,
            args_in_environment: false,
            host_spawn: None,
            on_process_spawned: None,
            on_process_exit: None,
            get_oauth_token: None,
            get_host_auth_token: None,
        }
    }
}

/// Who answers permission prompts (TS `permissionPrompts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum PermissionPrompts {
    /// This process answers, through `can_use_tool` or
    /// `permission_prompt_tool_name` (the CLI default).
    Host,
    /// Nobody answers: anything that would prompt is denied at once, and
    /// `can_use_tool` is never called.
    None,
}

impl PermissionPrompts {
    pub(crate) fn as_cli(self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::None => "none",
        }
    }
}

/// Per-tool configuration for built-in tools (TS `ToolConfig`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct ToolConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask_user_question: Option<AskUserQuestionConfig>,
}

/// `ToolConfig.askUserQuestion`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct AskUserQuestionConfig {
    /// Content format for the `preview` field on question options
    /// (`CLAUDE_CODE_QUESTION_PREVIEW_FORMAT`). The CLI default is markdown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_format: Option<QuestionPreviewFormat>,
    /// `Some(true)` sets `CLAUDE_CODE_QUESTION_EXTENDED=1` (read by TS at
    /// runtime, not declared in `sdk.d.ts`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extended_questions: Option<bool>,
    /// `Some(true)` sets `CLAUDE_CODE_QUESTION_OPTIONAL_DESCRIPTIONS=1`
    /// (read by TS at runtime, not declared in `sdk.d.ts`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optional_descriptions: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum QuestionPreviewFormat {
    Markdown,
    Html,
}

impl QuestionPreviewFormat {
    pub(crate) fn as_env(self) -> &'static str {
        match self {
            Self::Markdown => "markdown",
            Self::Html => "html",
        }
    }
}

/// A custom system prompt, in the form that can also set `snapshot`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SystemPromptCustom {
    /// Always `"custom"`.
    pub r#type: String,
    pub prompt: SystemPromptText,
    /// Same as `SystemPromptPreset.snapshot`, applied to `prompt`: whether the
    /// session keeps the system prompt it recorded on its first request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<bool>,
}

impl SystemPromptCustom {
    pub fn new(prompt: impl Into<SystemPromptText>) -> Self {
        Self {
            r#type: "custom".to_string(),
            prompt: prompt.into(),
            snapshot: None,
        }
    }

    pub fn with_snapshot(mut self, snapshot: bool) -> Self {
        self.snapshot = Some(snapshot);
        self
    }
}

/// Marks the split between the static (cacheable across sessions) and the
/// dynamic part of a block-list system prompt: put it as its own element.
pub const SYSTEM_PROMPT_DYNAMIC_BOUNDARY: &str = "__SYSTEM_PROMPT_DYNAMIC_BOUNDARY__";

/// A custom system prompt's text: one string or a list of blocks (sent in
/// the initialize request's `systemPrompt`, a string as one block), which
/// may contain [`SYSTEM_PROMPT_DYNAMIC_BOUNDARY`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
#[non_exhaustive]
pub enum SystemPromptText {
    Text(String),
    Blocks(Vec<String>),
}

impl From<String> for SystemPromptText {
    fn from(value: String) -> Self {
        Self::Text(value)
    }
}

impl From<&str> for SystemPromptText {
    fn from(value: &str) -> Self {
        Self::Text(value.to_string())
    }
}

impl From<Vec<String>> for SystemPromptText {
    fn from(value: Vec<String>) -> Self {
        Self::Blocks(value)
    }
}

/// The system prompt forms: text, [`SystemPromptPreset`],
/// [`SystemPromptCustom`] or [`SystemPromptFile`] (a Rust extension).
///
/// `ClaudeAgentOptions` stores each form in its own field; the builder setters
/// keep them mutually exclusive (the last one set wins). When several fields are set directly, the precedence is
/// file > custom > preset > text.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
#[non_exhaustive]
pub enum SystemPrompt {
    Text(String),
    /// TS `string[]`: stored as a [`SystemPromptCustom`] with block text.
    Blocks(Vec<String>),
    Preset(SystemPromptPreset),
    Custom(SystemPromptCustom),
    File(SystemPromptFile),
}

impl From<String> for SystemPrompt {
    fn from(value: String) -> Self {
        Self::Text(value)
    }
}

impl From<&str> for SystemPrompt {
    fn from(value: &str) -> Self {
        Self::Text(value.to_string())
    }
}

impl From<Vec<String>> for SystemPrompt {
    fn from(value: Vec<String>) -> Self {
        Self::Blocks(value)
    }
}

impl From<SystemPromptPreset> for SystemPrompt {
    fn from(value: SystemPromptPreset) -> Self {
        Self::Preset(value)
    }
}

impl From<SystemPromptCustom> for SystemPrompt {
    fn from(value: SystemPromptCustom) -> Self {
        Self::Custom(value)
    }
}

impl From<SystemPromptFile> for SystemPrompt {
    fn from(value: SystemPromptFile) -> Self {
        Self::File(value)
    }
}

impl ClaudeAgentOptions {
    /// Replace the system prompt with `prompt`, clearing every other form.
    pub fn set_system_prompt(&mut self, prompt: impl Into<SystemPrompt>) {
        self.system_prompt = None;
        self.system_prompt_preset = None;
        self.system_prompt_custom = None;
        self.system_prompt_file = None;
        match prompt.into() {
            SystemPrompt::Text(text) => self.system_prompt = Some(text),
            SystemPrompt::Blocks(blocks) => {
                self.system_prompt_custom = Some(SystemPromptCustom::new(blocks))
            }
            SystemPrompt::Preset(preset) => self.system_prompt_preset = Some(preset),
            SystemPrompt::Custom(custom) => self.system_prompt_custom = Some(custom),
            SystemPrompt::File(file) => self.system_prompt_file = Some(file),
        }
    }

    /// The system prompt in effect (file > custom > preset > text), or `None`
    /// when no system prompt is configured (initialize then sends
    /// `systemPrompt: [""]`, as TS).
    pub fn active_system_prompt(&self) -> Option<SystemPrompt> {
        if let Some(file) = &self.system_prompt_file {
            return Some(SystemPrompt::File(file.clone()));
        }
        if let Some(custom) = &self.system_prompt_custom {
            return Some(SystemPrompt::Custom(custom.clone()));
        }
        if let Some(preset) = &self.system_prompt_preset {
            return Some(SystemPrompt::Preset(preset.clone()));
        }
        self.system_prompt.clone().map(SystemPrompt::Text)
    }

    /// The initialize request's `excludeDynamicSections`: only sent when the
    /// active system prompt is a preset that sets it.
    pub fn exclude_dynamic_sections(&self) -> Option<bool> {
        match self.active_system_prompt()? {
            SystemPrompt::Preset(preset) => preset.exclude_dynamic_sections,
            _ => None,
        }
    }

    /// The initialize request's `systemPromptSnapshot`: only sent when the
    /// active system prompt is a preset or custom prompt that sets
    /// `snapshot`.
    pub fn system_prompt_snapshot(&self) -> Option<bool> {
        match self.active_system_prompt()? {
            SystemPrompt::Custom(custom) => custom.snapshot,
            SystemPrompt::Preset(preset) => preset.snapshot,
            _ => None,
        }
    }

    /// Apply `verbatim_prompts` to an outgoing user message: unchanged when the option is off, otherwise
    /// `client_composed` is set to `true`, overwriting any caller value.
    pub fn stamp_user_message(&self, mut message: serde_json::Value) -> serde_json::Value {
        if self.verbatim_prompts {
            if let serde_json::Value::Object(map) = &mut message {
                map.insert("client_composed".to_string(), serde_json::Value::Bool(true));
            }
        }
        message
    }
}
