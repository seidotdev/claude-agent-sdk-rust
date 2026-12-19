use crate::types::*;
use std::collections::HashMap;

/// Builder for ClaudeAgentOptions
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct ClaudeAgentOptionsBuilder {
    options: ClaudeAgentOptions,
}

impl ClaudeAgentOptionsBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Explicit tool list (`--tools a,b`). Replaces any preset set earlier
    /// (one `tools` option, as in TS: last assignment wins).
    pub fn tools(mut self, tools: Vec<String>) -> Self {
        self.options.tools = tools;
        self.options.tools_set = true;
        self.options.tools_preset = None;
        self
    }

    /// Tools preset (`--tools default`). Replaces any explicit list set
    /// earlier.
    pub fn tools_preset(mut self, preset: ToolsPreset) -> Self {
        self.options.tools_preset = Some(preset);
        self.options.tools_set = false;
        self.options.tools.clear();
        self
    }

    pub fn allowed_tools(mut self, tools: Vec<String>) -> Self {
        self.options.allowed_tools = tools;
        self
    }

    /// Plain-text system prompt (initialize `systemPrompt: [prompt]`). Replaces any
    /// preset, custom or file system prompt set earlier.
    pub fn system_prompt(mut self, prompt: impl Into<String>) -> Self {
        self.options
            .set_system_prompt(SystemPrompt::Text(prompt.into()));
        self
    }

    /// Preset system prompt. Replaces any other system prompt set earlier.
    pub fn system_prompt_preset(mut self, preset: SystemPromptPreset) -> Self {
        self.options.set_system_prompt(preset);
        self
    }

    /// System prompt read from a file (`--system-prompt-file <path>`).
    /// Replaces any other system prompt set earlier.
    pub fn system_prompt_file(mut self, file: SystemPromptFile) -> Self {
        self.options.set_system_prompt(file);
        self
    }

    /// Custom system prompt that can set `snapshot`. Replaces any other
    /// system prompt set earlier.
    pub fn system_prompt_custom(mut self, custom: SystemPromptCustom) -> Self {
        self.options.set_system_prompt(custom);
        self
    }

    /// Set the system prompt from any of its forms.
    pub fn system_prompt_config(mut self, prompt: impl Into<SystemPrompt>) -> Self {
        self.options.set_system_prompt(prompt);
        self
    }

    /// Add or replace one external MCP server. Like assigning a key in TS
    /// `mcpServers`, this replaces an SDK server of the same name.
    pub fn mcp_server(mut self, name: impl Into<String>, config: MCPServerConfig) -> Self {
        let name = name.into();
        if !matches!(config, MCPServerConfig::Sdk { .. }) {
            self.options.sdk_mcp_servers.remove(&name);
        }
        self.options.mcp_servers.insert(name, config);
        self
    }

    pub fn sdk_mcp_server(
        mut self,
        name: impl Into<String>,
        server: crate::mcp::SimpleMCPServer,
    ) -> Self {
        let name = name.into();
        self.options
            .mcp_servers
            .insert(name.clone(), MCPServerConfig::Sdk { name: name.clone() });
        self.options.sdk_mcp_servers.insert(name, server);
        self
    }

    /// Register a user-implemented in-process MCP server (TS passes an
    /// `McpServer` instance in `McpSdkServerConfigWithInstance.instance`). Every JSON-RPC
    /// message from the CLI is forwarded to `server`; the SDK still answers
    /// notifications, rejects duplicate in-flight ids and handles
    /// cancellation. Equivalent to
    /// `sdk_mcp_server(name, SimpleMCPServer::from_server(name, server))`.
    pub fn sdk_mcp_custom_server(
        self,
        name: impl Into<String>,
        server: std::sync::Arc<dyn crate::mcp::SdkMcpServer>,
    ) -> Self {
        let name = name.into();
        let wrapped = crate::mcp::SimpleMCPServer::from_server(name.clone(), server);
        self.sdk_mcp_server(name, wrapped)
    }

    /// Set the external MCP servers. In-process servers registered with
    /// [`sdk_mcp_server`](Self::sdk_mcp_server) (before or after) are kept
    /// and merged into the `--mcp-config` map, unless `servers` has an
    /// external entry with the same name, which replaces it.
    pub fn mcp_servers(mut self, servers: HashMap<String, MCPServerConfig>) -> Self {
        for (name, config) in &servers {
            if !matches!(config, MCPServerConfig::Sdk { .. }) {
                self.options.sdk_mcp_servers.remove(name);
            }
        }
        let sdk_entries: Vec<(String, MCPServerConfig)> = self
            .options
            .mcp_servers
            .drain()
            .filter(|(name, config)| {
                matches!(config, MCPServerConfig::Sdk { .. })
                    && self.options.sdk_mcp_servers.contains_key(name)
            })
            .collect();
        self.options.mcp_servers = servers;
        for (name, config) in sdk_entries {
            self.options.mcp_servers.entry(name).or_insert(config);
        }
        self.options.mcp_servers_config = None;
        self
    }

    /// Load external MCP servers from a JSON string or file path
    /// (`--mcp-config <config>`). Replaces servers set with
    /// [`mcp_servers`](Self::mcp_servers) / [`mcp_server`](Self::mcp_server);
    /// in-process servers registered with
    /// [`sdk_mcp_server`](Self::sdk_mcp_server) are kept and passed in an
    /// additional `--mcp-config` map.
    pub fn mcp_servers_config(mut self, config: impl Into<String>) -> Self {
        let sdk = &self.options.sdk_mcp_servers;
        self.options.mcp_servers.retain(|name, config| {
            matches!(config, MCPServerConfig::Sdk { .. }) && sdk.contains_key(name)
        });
        self.options.mcp_servers_config = Some(config.into());
        self
    }

    pub fn permission_mode(mut self, mode: PermissionMode) -> Self {
        self.options.permission_mode = Some(mode);
        self
    }

    pub fn continue_conversation(mut self, continue_conv: bool) -> Self {
        self.options.continue_conversation = continue_conv;
        self
    }

    pub fn resume(mut self, session_id: impl Into<String>) -> Self {
        self.options.resume = Some(session_id.into());
        self
    }

    pub fn session_id(mut self, session_id: impl Into<String>) -> Self {
        self.options.session_id = Some(session_id.into());
        self
    }

    pub fn fork_session(mut self, fork: bool) -> Self {
        self.options.fork_session = fork;
        self
    }

    /// Only load the resumed conversation up to and including this message
    /// UUID (`--resume-session-at=<uuid>`).
    pub fn resume_session_at(mut self, message_uuid: impl Into<String>) -> Self {
        self.options.resume_session_at = Some(message_uuid.into());
        self
    }

    /// UUID of the user prompt whose turn a truncating resume discards
    /// (`--resume-drops-turn=<uuid>`). See
    /// [`ClaudeAgentOptions::resume_drops_turn`].
    pub fn resume_drops_turn(mut self, prompt_uuid: impl Into<String>) -> Self {
        self.options.resume_drops_turn = Some(prompt_uuid.into());
        self
    }

    pub fn max_turns(mut self, turns: i32) -> Self {
        self.options.max_turns = Some(turns);
        self
    }

    pub fn max_budget_usd(mut self, budget: f64) -> Self {
        self.options.max_budget_usd = Some(budget);
        self
    }

    pub fn task_budget(mut self, budget: TaskBudget) -> Self {
        self.options.task_budget = Some(budget);
        self
    }

    pub fn task_budget_total(mut self, total: i32) -> Self {
        self.options.task_budget = Some(TaskBudget { total });
        self
    }

    pub fn disallowed_tools(mut self, tools: Vec<String>) -> Self {
        self.options.disallowed_tools = tools;
        self
    }

    pub fn model(mut self, model: impl Into<String>) -> Self {
        self.options.model = Some(model.into());
        self
    }

    pub fn fallback_model(mut self, model: impl Into<String>) -> Self {
        self.options.fallback_model = Some(model.into());
        self
    }

    pub fn betas(mut self, betas: Vec<SdkBeta>) -> Self {
        self.options.betas = betas;
        self
    }

    pub fn add_beta(mut self, beta: SdkBeta) -> Self {
        self.options.betas.push(beta);
        self
    }

    pub fn permission_prompt_tool_name(mut self, name: impl Into<String>) -> Self {
        self.options.permission_prompt_tool_name = Some(name.into());
        self
    }

    pub fn can_use_tool<F, Fut>(mut self, callback: F) -> Self
    where
        F: Fn(String, serde_json::Map<String, serde_json::Value>, ToolPermissionContext) -> Fut
            + Send
            + Sync
            + 'static,
        Fut: std::future::Future<Output = crate::error::Result<PermissionResult>> + Send + 'static,
    {
        self.options.can_use_tool = Some(CanUseToolCallback::new(callback));
        self
    }

    /// Answer MCP elicitation requests (TS `onElicitation`).
    pub fn on_elicitation<F, Fut>(mut self, callback: F) -> Self
    where
        F: Fn(ElicitationRequest, ControlRequestOptions) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = crate::error::Result<Option<ElicitationResult>>>
            + Send
            + 'static,
    {
        self.options.on_elicitation = Some(OnElicitationCallback::new(callback));
        self
    }

    /// Render blocking dialogs (TS `onUserDialog`). Declare the kinds with
    /// [`Self::supported_dialog_kinds`]; the CLI emits no other.
    pub fn on_user_dialog<F, Fut>(mut self, callback: F) -> Self
    where
        F: Fn(UserDialogRequest, ControlRequestOptions) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = crate::error::Result<Option<UserDialogResult>>>
            + Send
            + 'static,
    {
        self.options.on_user_dialog = Some(OnUserDialogCallback::new(callback));
        self
    }

    /// Dialog kinds `on_user_dialog` can render (TS `supportedDialogKinds`).
    pub fn supported_dialog_kinds(mut self, kinds: Vec<String>) -> Self {
        self.options.supported_dialog_kinds = Some(kinds);
        self
    }

    /// The control request subtypes this host answers (TS
    /// `allowedControlRequests`).
    pub fn allowed_control_requests(mut self, subtypes: Vec<String>) -> Self {
        self.options.allowed_control_requests = Some(subtypes);
        self
    }

    pub fn hook(mut self, event: impl Into<String>, matcher: HookMatcher) -> Self {
        self.options
            .hooks
            .entry(event.into())
            .or_default()
            .push(matcher);
        self
    }

    pub fn hooks(mut self, hooks: HookMap) -> Self {
        self.options.hooks = hooks;
        self
    }

    pub fn agent(mut self, name: impl Into<String>, agent: AgentDefinition) -> Self {
        self.options.agents.insert(name.into(), agent);
        self
    }

    pub fn agents(mut self, agents: HashMap<String, AgentDefinition>) -> Self {
        self.options.agents = agents;
        self
    }

    pub fn cwd(mut self, cwd: impl Into<String>) -> Self {
        self.options.cwd = Some(cwd.into());
        self
    }

    pub fn cli_path(mut self, path: impl Into<String>) -> Self {
        self.options.cli_path = Some(path.into());
        self
    }

    /// A settings file path or an inline JSON object string (`--settings`,
    /// or initialize; see `settings_delivery`).
    pub fn settings(mut self, settings: impl Into<String>) -> Self {
        self.options.settings = Some(settings.into());
        self
    }

    /// Inline settings as a JSON object (TS `settings: Settings`).
    pub fn settings_json(mut self, settings: serde_json::Value) -> Self {
        self.options.settings = Some(settings.to_string());
        self
    }

    pub fn add_dir(mut self, dir: impl Into<String>) -> Self {
        self.options.add_dirs.push(dir.into());
        self
    }

    pub fn add_dirs(mut self, dirs: Vec<String>) -> Self {
        self.options.add_dirs = dirs;
        self
    }

    /// Replace the CLI's whole environment with `env` (see
    /// [`ClaudeAgentOptions::env`]). Start from `std::env::vars()` to keep
    /// the inherited variables.
    pub fn env(mut self, env: HashMap<String, String>) -> Self {
        self.options.env = Some(env);
        self
    }

    /// Set one variable on top of the inherited environment: the first call
    /// copies this process's environment (at that moment) into `env`, so the
    /// CLI still gets `PATH`, `HOME` and the rest.
    pub fn env_var(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.options
            .env
            .get_or_insert_with(crate::internal::transport::process_env)
            .insert(key.into(), value.into());
        self
    }

    /// Add an extra CLI flag. Setting a flag again replaces its value in
    /// place, keeping its original position.
    pub fn extra_arg(mut self, key: impl Into<String>, value: Option<String>) -> Self {
        let key = key.into();
        if let Some(entry) = self
            .options
            .extra_args
            .iter_mut()
            .find(|(existing, _)| existing == &key)
        {
            entry.1 = value;
        } else {
            self.options.extra_args.push((key, value));
        }
        self
    }

    /// Replace every extra CLI flag, in the given order.
    pub fn extra_args(mut self, args: Vec<(String, Option<String>)>) -> Self {
        self.options.extra_args = Vec::new();
        for (key, value) in args {
            self = self.extra_arg(key, value);
        }
        self
    }

    pub fn include_partial_messages(mut self, include: bool) -> Self {
        self.options.include_partial_messages = include;
        self
    }

    pub fn include_hook_events(mut self, include: bool) -> Self {
        self.options.include_hook_events = include;
        self
    }

    /// Forward subagent text and thinking blocks into the message stream.
    pub fn forward_subagent_text(mut self, forward: bool) -> Self {
        self.options.forward_subagent_text = Some(forward);
        self
    }

    /// Mark every outgoing user message `client_composed` so Claude Code
    /// delivers it as written (no `@path` expansion, no slash commands).
    pub fn verbatim_prompts(mut self, verbatim: bool) -> Self {
        self.options.verbatim_prompts = verbatim;
        self
    }

    pub fn strict_mcp_config(mut self, strict: bool) -> Self {
        self.options.strict_mcp_config = strict;
        self
    }

    pub fn setting_sources(mut self, sources: Vec<SettingSource>) -> Self {
        self.options.setting_sources = Some(sources);
        self
    }

    pub fn add_setting_source(mut self, source: SettingSource) -> Self {
        self.options
            .setting_sources
            .get_or_insert_with(Vec::new)
            .push(source);
        self
    }

    pub fn skills_all(mut self) -> Self {
        self.options.skills = Some(SkillsConfig::All);
        self
    }

    pub fn skills(mut self, skills: Vec<String>) -> Self {
        self.options.skills = Some(SkillsConfig::Names(skills));
        self
    }

    pub fn sandbox(mut self, sandbox: SandboxSettings) -> Self {
        self.options.sandbox = Some(sandbox);
        self
    }

    pub fn plugin(mut self, plugin: SDKPluginConfig) -> Self {
        self.options.plugins.push(plugin);
        self
    }

    pub fn plugins(mut self, plugins: Vec<SDKPluginConfig>) -> Self {
        self.options.plugins = plugins;
        self
    }

    pub fn max_thinking_tokens(mut self, tokens: i32) -> Self {
        self.options.max_thinking_tokens = Some(tokens);
        self
    }

    pub fn thinking(mut self, thinking: ThinkingConfig) -> Self {
        self.options.thinking = Some(thinking);
        self
    }

    pub fn effort(mut self, effort: EffortLevel) -> Self {
        self.options.effort = Some(effort);
        self
    }

    pub fn output_format(mut self, format: serde_json::Map<String, serde_json::Value>) -> Self {
        self.options.output_format = Some(format);
        self
    }

    pub fn enable_file_checkpointing(mut self, enable: bool) -> Self {
        self.options.enable_file_checkpointing = enable;
        self
    }

    pub fn stderr<F>(mut self, callback: F) -> Self
    where
        F: Fn(String) + Send + Sync + 'static,
    {
        self.options.stderr = Some(StderrCallback::new(callback));
        self
    }

    pub fn session_store<S>(mut self, store: S) -> Self
    where
        S: crate::session_store::SessionStore + 'static,
    {
        self.options.session_store = Some(crate::session_store::SessionStoreHandle::new(store));
        self
    }

    pub fn session_store_handle(mut self, store: crate::session_store::SessionStoreHandle) -> Self {
        self.options.session_store = Some(store);
        self
    }

    pub fn session_store_flush(mut self, mode: SessionStoreFlushMode) -> Self {
        self.options.session_store_flush = mode;
        self
    }

    pub fn load_timeout_ms(mut self, timeout_ms: i32) -> Self {
        self.options.load_timeout_ms = timeout_ms;
        self
    }

    /// App/library identifier sent to the API via
    /// `CLAUDE_AGENT_SDK_CLIENT_APP`; pass `""` to send none. Must be valid in
    /// an HTTP header (no characters above U+00FF).
    pub fn client_app(mut self, client_app: impl Into<String>) -> Self {
        self.options.client_app = Some(client_app.into());
        self
    }

    /// The trusted checkout `cwd` is a worktree of
    /// (`--project-config-root`). Absolute path.
    pub fn project_config_root(mut self, root: impl Into<String>) -> Self {
        self.options.project_config_root = Some(root.into());
        self
    }

    /// Run the main thread as this agent (TS `agent`, `--agent <name>`).
    /// Define it with [`agent`](Self::agent) or in settings.
    pub fn main_agent(mut self, name: impl Into<String>) -> Self {
        self.options.agent = Some(name.into());
        self
    }

    /// Verbose debug logging (`--debug`).
    pub fn debug(mut self, debug: bool) -> Self {
        self.options.debug = debug;
        self
    }

    /// Write debug logs to `path` (`--debug-file`); implies debug.
    pub fn debug_file(mut self, path: impl Into<String>) -> Self {
        self.options.debug_file = Some(path.into());
        self
    }

    /// `false` keeps the session off disk (`--no-session-persistence`).
    pub fn persist_session(mut self, persist: bool) -> Self {
        self.options.persist_session = persist;
        self
    }

    /// Required for `PermissionMode::BypassPermissions`.
    pub fn allow_dangerously_skip_permissions(mut self, allow: bool) -> Self {
        self.options.allow_dangerously_skip_permissions = allow;
        self
    }

    /// Who answers permission prompts (`--permission-prompts`).
    pub fn permission_prompts(mut self, prompts: PermissionPrompts) -> Self {
        self.options.permission_prompts = Some(prompts);
        self
    }

    /// Policy-tier settings from the embedding app (`--managed-settings`).
    /// Must be a JSON object.
    pub fn managed_settings(mut self, settings: serde_json::Value) -> Self {
        self.options.managed_settings = Some(settings);
        self
    }

    /// Per-tool configuration for built-in tools.
    pub fn tool_config(mut self, config: ToolConfig) -> Self {
        self.options.tool_config = Some(config);
        self
    }

    /// How `mcp_servers` reach the CLI (see [`Delivery`]).
    pub fn mcp_servers_delivery(mut self, delivery: Delivery) -> Self {
        self.options.mcp_servers_delivery = delivery;
        self
    }

    /// How inline `settings` and `sandbox` reach the CLI (see [`Delivery`]).
    pub fn settings_delivery(mut self, delivery: Delivery) -> Self {
        self.options.settings_delivery = Some(delivery);
        self
    }

    /// How `plugins` reach the CLI (see [`Delivery`]).
    pub fn plugin_delivery(mut self, delivery: Delivery) -> Self {
        self.options.plugin_delivery = delivery;
        self
    }

    /// Title for a new session.
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.options.title = Some(title.into());
        self
    }

    /// Workflow body for the plan-mode reminder.
    pub fn plan_mode_instructions(mut self, instructions: impl Into<String>) -> Self {
        self.options.plan_mode_instructions = Some(instructions.into());
        self
    }

    /// Route model calls to `from` to the tool `to` (single hop).
    pub fn tool_alias(mut self, from: impl Into<String>, to: impl Into<String>) -> Self {
        self.options.tool_aliases.insert(from.into(), to.into());
        self
    }

    pub fn prompt_suggestions(mut self, enabled: bool) -> Self {
        self.options.prompt_suggestions = Some(enabled);
        self
    }

    pub fn agent_progress_summaries(mut self, enabled: bool) -> Self {
        self.options.agent_progress_summaries = Some(enabled);
        self
    }

    pub fn per_task_stop_affordance(mut self, enabled: bool) -> Self {
        self.options.per_task_stop_affordance = Some(enabled);
        self
    }

    pub fn ask_when_auto_mode_cannot_check(mut self, enabled: bool) -> Self {
        self.options.ask_when_auto_mode_cannot_check = Some(enabled);
        self
    }

    /// Text appended to every subagent's system prompt.
    pub fn append_subagent_system_prompt(mut self, text: impl Into<String>) -> Self {
        self.options.append_subagent_system_prompt = Some(text.into());
        self
    }

    /// Declare `tools` of MCP server `server` as running code (adds to any
    /// earlier declaration for the server).
    pub fn code_running_mcp_tools(mut self, server: impl Into<String>, tools: Vec<String>) -> Self {
        self.options
            .code_running_mcp_tools
            .get_or_insert_with(HashMap::new)
            .entry(server.into())
            .or_default()
            .extend(tools);
        self
    }

    pub fn web_search_isolation_exempt_mcp_servers(mut self, servers: Vec<String>) -> Self {
        self.options.web_search_isolation_exempt_mcp_servers = Some(servers);
        self
    }

    pub fn rapid_followup_preempt(mut self, enabled: bool) -> Self {
        self.options.rapid_followup_preempt = Some(enabled);
        self
    }

    pub fn forward_nested_subagent_tool_calls(mut self, enabled: bool) -> Self {
        self.options.forward_nested_subagent_tool_calls = Some(enabled);
        self
    }

    pub fn offers_bypass_switch_back(mut self, enabled: bool) -> Self {
        self.options.offers_bypass_switch_back = Some(enabled);
        self
    }

    pub fn keeps_bypass_held(mut self, enabled: bool) -> Self {
        self.options.keeps_bypass_held = Some(enabled);
        self
    }

    /// The host's workspace trust attestation (see
    /// [`ClaudeAgentOptions::workspace_trust`]).
    pub fn workspace_trust(mut self, trust: WorkspaceTrust) -> Self {
        self.options.workspace_trust = Some(trust);
        self
    }

    /// How `disallowed_tools` reach the CLI (see [`Delivery`]).
    pub fn disallowed_tools_delivery(mut self, delivery: Delivery) -> Self {
        self.options.disallowed_tools_delivery = delivery;
        self
    }

    /// How `add_dirs` reach the CLI (see [`Delivery`]).
    pub fn additional_directories_delivery(mut self, delivery: Delivery) -> Self {
        self.options.additional_directories_delivery = delivery;
        self
    }

    /// How `managed_settings` reach the CLI (see [`Delivery`]).
    pub fn managed_settings_delivery(mut self, delivery: Delivery) -> Self {
        self.options.managed_settings_delivery = delivery;
        self
    }

    /// `--workload <tag>`.
    pub fn workload(mut self, workload: impl Into<String>) -> Self {
        self.options.workload = Some(workload.into());
        self
    }

    /// Pass the CLI flags in `CLAUDE_CODE_ARGS_FROM_ENV`.
    pub fn args_in_environment(mut self, enabled: bool) -> Self {
        self.options.args_in_environment = enabled;
        self
    }

    /// Spawn the CLI from the prepared command (TS `hostSpawn`).
    pub fn host_spawn<F>(mut self, spawn: F) -> Self
    where
        F: Fn(&mut tokio::process::Command) -> std::io::Result<tokio::process::Child>
            + Send
            + Sync
            + 'static,
    {
        self.options.host_spawn = Some(HostSpawnCallback::new(spawn));
        self
    }

    /// Called with the CLI's process id once it is spawned.
    pub fn on_process_spawned<F>(mut self, callback: F) -> Self
    where
        F: Fn(u32, ProcessSpawnInfo) + Send + Sync + 'static,
    {
        self.options.on_process_spawned = Some(ProcessSpawnedCallback::new(callback));
        self
    }

    /// Called with the CLI's exit code once it exits.
    pub fn on_process_exit<F>(mut self, callback: F) -> Self
    where
        F: Fn(Option<i32>) + Send + Sync + 'static,
    {
        self.options.on_process_exit = Some(ProcessExitCallback::new(callback));
        self
    }

    /// Supply OAuth access tokens when the CLI asks (TS `getOAuthToken`).
    pub fn get_oauth_token<F, Fut>(mut self, callback: F) -> Self
    where
        F: Fn(OAuthTokenRequest) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = crate::error::Result<OAuthTokenAnswer>> + Send + 'static,
    {
        self.options.get_oauth_token = Some(GetOAuthTokenCallback::new(callback));
        self
    }

    /// Supply host auth tokens when the CLI asks (TS `getHostAuthToken`).
    pub fn get_host_auth_token<F, Fut>(mut self, callback: F) -> Self
    where
        F: Fn(HostAuthTokenRequest) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = crate::error::Result<HostAuthTokenAnswer>>
            + Send
            + 'static,
    {
        self.options.get_host_auth_token = Some(GetHostAuthTokenCallback::new(callback));
        self
    }

    pub fn build(self) -> ClaudeAgentOptions {
        self.options
    }
}

/// Extension trait for ClaudeAgentOptions to add builder method
impl ClaudeAgentOptions {
    pub fn builder() -> ClaudeAgentOptionsBuilder {
        ClaudeAgentOptionsBuilder::new()
    }
}

/// Options for listing sessions
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct ListSessionsOptions {
    pub directory: Option<String>,
    pub limit: Option<usize>,
    pub include_worktrees: Option<bool>,
}

impl ListSessionsOptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn directory(mut self, dir: impl Into<String>) -> Self {
        self.directory = Some(dir.into());
        self
    }

    pub fn limit(mut self, limit: usize) -> Self {
        self.limit = Some(limit);
        self
    }

    pub fn include_worktrees(mut self, include: bool) -> Self {
        self.include_worktrees = Some(include);
        self
    }
}

/// Options for querying session data
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct SessionQueryOptions {
    pub directory: Option<String>,
    pub limit: Option<usize>,
    pub offset: Option<usize>,
}

impl SessionQueryOptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn directory(mut self, dir: impl Into<String>) -> Self {
        self.directory = Some(dir.into());
        self
    }

    pub fn limit(mut self, limit: usize) -> Self {
        self.limit = Some(limit);
        self
    }

    pub fn offset(mut self, offset: usize) -> Self {
        self.offset = Some(offset);
        self
    }
}

/// Options for session mutations
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct SessionMutationOptions {
    pub directory: Option<String>,
}

impl SessionMutationOptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn directory(mut self, dir: impl Into<String>) -> Self {
        self.directory = Some(dir.into());
        self
    }
}
