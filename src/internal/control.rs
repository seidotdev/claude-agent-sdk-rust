//! Control protocol payloads and handlers.
//!
//! The SDK and the CLI exchange `control_request` / `control_response`
//! frames over stdin/stdout. This module builds the payloads, answers the
//! requests the CLI sends (`can_use_tool`, `hook_callback`, `mcp_message`) and
//! provides low-level helpers that drive a single control request over a bare
//! [`Transport`]. The client and the query entry points route control frames
//! through the background runtime in [`crate::internal::runtime`] instead.

use crate::error::{ClaudeSDKError, Result};
use crate::internal::sdk_mcp::{answer_mcp_control_request_in, McpRouting, SdkMcpTable};
use crate::internal::transport::Transport;
use crate::types::hooks::{hook_matcher_wire_config, hooks_block_on_failure};
use crate::types::{
    AbortSignal, CanUseToolCallback, ClaudeAgentOptions, ControlRequestOptions, ElicitationRequest,
    GetHostAuthTokenCallback, GetOAuthTokenCallback, HookCallback, HookContext,
    HostAuthTokenAnswer, HostAuthTokenRequest, OAuthTokenAnswer, OAuthTokenRequest,
    OnElicitationCallback, OnUserDialogCallback, PermissionResult, SkillsConfig, SystemPrompt,
    SystemPromptCustom, SystemPromptText, ToolPermissionContext, UserDialogRequest,
};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

/// Everything needed to build the initialize request and answer the control
/// requests the CLI sends.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct ControlCallbacks {
    pub can_use_tool: Option<CanUseToolCallback>,
    pub on_elicitation: Option<OnElicitationCallback>,
    pub on_user_dialog: Option<OnUserDialogCallback>,
    pub get_oauth_token: Option<GetOAuthTokenCallback>,
    pub get_host_auth_token: Option<GetHostAuthTokenCallback>,
    /// When set, a request whose subtype is not listed gets an error answer
    /// (TS `allowedControlRequests`).
    pub allowed_control_requests: Option<Vec<String>>,
    /// Shared (not cloned) by every concurrently running `mcp_message`
    /// handler, so `notifications/cancelled` sees one in-flight table per
    /// server. Replaced by `set_mcp_servers`.
    pub sdk_mcp_servers: SdkMcpTable,
    /// Where in-process server answers go (TS `pendingMcpResponses`).
    pub mcp_routing: Arc<McpRouting>,
    pub hook_callbacks: HashMap<String, HookCallback>,
    pub hooks_config: Option<serde_json::Value>,
    pub agents: Option<serde_json::Value>,
    pub exclude_dynamic_sections: Option<bool>,
    /// `systemPromptSnapshot` (preset or custom system prompt `snapshot`).
    pub system_prompt_snapshot: Option<bool>,
    pub skills: Option<Vec<String>>,
    /// Initialize `forwardSubagentText`, when set.
    pub forward_subagent_text: Option<bool>,
    /// Some hook matcher fails closed (`on_failure` other than `"continue"`),
    /// so the initialize response must confirm the CLI honors it.
    pub hooks_block_on_failure: bool,
    /// The CLI accepts an allow without `updatedInput` (2.1.207 or newer), so
    /// an allow with no `updated_input` leaves the key out, as TS does. Off:
    /// the original input is sent, which older or unknown CLIs need
    /// (DECISIONS Q17).
    pub allow_without_updated_input: bool,
    /// The other initialize keys, as sent: `title`, `planModeInstructions`,
    /// `toolAliases`, `promptSuggestions`, `agentProgressSummaries`,
    /// `perTaskStopAffordance`, `askWhenAutoModeCannotCheck`, `jsonSchema`,
    /// `systemPrompt` / `appendSystemPrompt`, the options TS reads without
    /// declaring them (`appendSubagentSystemPrompt`, `codeRunningMcpTools`,
    /// `webSearchIsolationExemptMcpServers`, `rapidFollowupPreempt`,
    /// `forwardNestedSubagentToolCalls`, `offersBypassSwitchBack`,
    /// `keepsBypassHeld`, `agentSdkVersion`, `workspaceTrust`), and the
    /// delivered `mcpServers`, `settings`, `plugins`, `managedSettings`,
    /// `disallowedTools` and `additionalDirectories`. `sdkMcpServers` and `sdkMcpServerConfigs`
    /// come from the live server table at each initialize.
    pub initialize_fields: serde_json::Map<String, serde_json::Value>,
}

impl ControlCallbacks {
    pub fn from_options(options: &ClaudeAgentOptions) -> Self {
        let (hooks_config, hook_callbacks) = build_hooks_config(options);
        Self {
            can_use_tool: options.can_use_tool.clone(),
            on_elicitation: options.on_elicitation.clone(),
            on_user_dialog: options.on_user_dialog.clone(),
            get_oauth_token: options.get_oauth_token.clone(),
            get_host_auth_token: options.get_host_auth_token.clone(),
            allowed_control_requests: options.allowed_control_requests.clone(),
            sdk_mcp_servers: Arc::new(std::sync::RwLock::new(
                options
                    .sdk_mcp_servers
                    .iter()
                    .map(|(name, server)| (name.clone(), Arc::new(server.clone())))
                    .collect(),
            )),
            mcp_routing: Arc::default(),
            hook_callbacks,
            hooks_config,
            agents: agents_config(options),
            exclude_dynamic_sections: options.exclude_dynamic_sections(),
            system_prompt_snapshot: options.system_prompt_snapshot(),
            skills: match &options.skills {
                Some(SkillsConfig::Names(skills)) => Some(skills.clone()),
                Some(SkillsConfig::All) | None => None,
            },
            forward_subagent_text: options.forward_subagent_text,
            hooks_block_on_failure: hooks_block_on_failure(&options.hooks),
            // Set from the probed CLI version by the runtime config.
            allow_without_updated_input: false,
            initialize_fields: initialize_fields(options),
        }
    }
}

fn initialize_fields(options: &ClaudeAgentOptions) -> serde_json::Map<String, serde_json::Value> {
    use serde_json::{json, Value};
    let mut fields = serde_json::Map::new();
    let mut put = |key: &str, value: Value| {
        fields.insert(key.to_string(), value);
    };
    if let Some(title) = &options.title {
        put("title", json!(title));
    }
    if let Some(instructions) = &options.plan_mode_instructions {
        put("planModeInstructions", json!(instructions));
    }
    if !options.tool_aliases.is_empty() {
        let aliases: std::collections::BTreeMap<_, _> = options.tool_aliases.iter().collect();
        put("toolAliases", json!(aliases));
    }
    // TS passes these flags through: unset stays out, `false` is sent.
    for (key, flag) in [
        ("promptSuggestions", options.prompt_suggestions),
        ("agentProgressSummaries", options.agent_progress_summaries),
        ("perTaskStopAffordance", options.per_task_stop_affordance),
        (
            "askWhenAutoModeCannotCheck",
            options.ask_when_auto_mode_cannot_check,
        ),
    ] {
        if let Some(flag) = flag {
            put(key, Value::Bool(flag));
        }
    }
    if let Some(kinds) = &options.supported_dialog_kinds {
        put("supportedDialogKinds", json!(kinds));
    }
    if let Some(text) = &options.append_subagent_system_prompt {
        put("appendSubagentSystemPrompt", json!(text));
    }
    if let Some(tools) = &options.code_running_mcp_tools {
        let tools: std::collections::BTreeMap<_, _> = tools.iter().collect();
        put("codeRunningMcpTools", json!(tools));
    }
    if let Some(servers) = &options.web_search_isolation_exempt_mcp_servers {
        put("webSearchIsolationExemptMcpServers", json!(servers));
    }
    for (key, flag) in [
        ("rapidFollowupPreempt", options.rapid_followup_preempt),
        (
            "forwardNestedSubagentToolCalls",
            options.forward_nested_subagent_tool_calls,
        ),
        ("offersBypassSwitchBack", options.offers_bypass_switch_back),
        ("keepsBypassHeld", options.keeps_bypass_held),
    ] {
        if let Some(flag) = flag {
            put(key, Value::Bool(flag));
        }
    }
    if let Some(version) = desktop_sdk_version(options) {
        put("agentSdkVersion", json!(version));
    }
    if let Some(trust) = crate::types::WorkspaceTrust::checked(options.workspace_trust.as_ref()) {
        put("workspaceTrust", json!(trust));
    }
    if let Some(schema) = options
        .output_format
        .as_ref()
        .filter(|format| format.get("type").and_then(Value::as_str) == Some("json_schema"))
        .and_then(|format| format.get("schema"))
    {
        put("jsonSchema", schema.clone());
    }
    // TS `vU` / `buildInitializeRequest`: a string goes as `[string]`, no
    // prompt as `[""]`, a preset as its `appendSystemPrompt`. The file form
    // is a Rust extension sent as `--system-prompt-file`.
    match options.active_system_prompt() {
        None => put("systemPrompt", json!([""])),
        Some(SystemPrompt::Text(text)) => put("systemPrompt", json!([text])),
        Some(SystemPrompt::Blocks(blocks)) => put("systemPrompt", json!(blocks)),
        Some(SystemPrompt::Custom(SystemPromptCustom { prompt, .. })) => match prompt {
            SystemPromptText::Text(text) => put("systemPrompt", json!([text])),
            SystemPromptText::Blocks(blocks) => put("systemPrompt", json!(blocks)),
        },
        Some(SystemPrompt::Preset(preset)) => {
            if let Some(append) = preset.append {
                put("appendSystemPrompt", json!(append));
            }
        }
        Some(SystemPrompt::File(_)) => {}
    }
    let delivered = crate::internal::delivery::init_deliveries(
        &crate::internal::transport::TransportOptions::from(options),
    );
    if let Some(servers) = delivered.mcp_servers {
        put("mcpServers", Value::Object(servers));
    }
    if let Some(settings) = delivered.settings {
        put("settings", Value::Object(settings));
    }
    if let Some(plugins) = delivered.plugins {
        put("plugins", json!(plugins));
    }
    if let Some(managed) = delivered.managed_settings {
        put("managedSettings", managed);
    }
    if let Some(tools) = delivered.disallowed_tools {
        put("disallowedTools", json!(tools));
    }
    if let Some(dirs) = delivered.additional_directories {
        put("additionalDirectories", json!(dirs));
    }
    fields
}

/// TS `vU`'s `agentSdkVersion`: the CLI's `CLAUDE_AGENT_SDK_VERSION` when
/// its `CLAUDE_CODE_ENTRYPOINT` (default `sdk-ts`) names Claude Desktop.
fn desktop_sdk_version(options: &ClaudeAgentOptions) -> Option<String> {
    let env = options
        .env
        .clone()
        .unwrap_or_else(crate::internal::transport::process_env);
    let set = |key: &str| env.get(key).filter(|value| !value.is_empty());
    set("CLAUDE_CODE_ENTRYPOINT")
        .is_some_and(|entry| entry.starts_with("claude-desktop"))
        .then(|| {
            set("CLAUDE_AGENT_SDK_VERSION")
                .cloned()
                .unwrap_or_else(|| crate::TS_SDK_PARITY_VERSION.to_string())
        })
}

/// The `initialize` control request body.
pub fn initialize_request(callbacks: &ControlCallbacks) -> serde_json::Value {
    let mut request = serde_json::Map::new();
    request.insert(
        "subtype".to_string(),
        serde_json::Value::String("initialize".to_string()),
    );
    if let Some(hooks) = &callbacks.hooks_config {
        request.insert("hooks".to_string(), hooks.clone());
    }
    if let Some(agents) = &callbacks.agents {
        request.insert("agents".to_string(), agents.clone());
    }
    if let Some(exclude_dynamic_sections) = callbacks.exclude_dynamic_sections {
        request.insert(
            "excludeDynamicSections".to_string(),
            serde_json::Value::Bool(exclude_dynamic_sections),
        );
    }
    if let Some(snapshot) = callbacks.system_prompt_snapshot {
        request.insert(
            "systemPromptSnapshot".to_string(),
            serde_json::Value::Bool(snapshot),
        );
    }
    if let Some(skills) = &callbacks.skills {
        request.insert("skills".to_string(), serde_json::json!(skills));
    }
    if let Some(forward) = callbacks.forward_subagent_text {
        request.insert(
            "forwardSubagentText".to_string(),
            serde_json::Value::Bool(forward),
        );
    }
    request.extend(callbacks.initialize_fields.clone());
    let servers = callbacks
        .sdk_mcp_servers
        .read()
        .unwrap_or_else(|e| e.into_inner());
    let mut names: Vec<&String> = servers.keys().collect();
    names.sort();
    if !names.is_empty() {
        request.insert("sdkMcpServers".to_string(), serde_json::json!(names));
    }
    let configs: serde_json::Map<_, _> = names
        .iter()
        .filter_map(|name| {
            // TS `aU`: a server's non-empty settings (`timeout`, `tools`).
            let settings = servers[*name].wire_settings();
            (!settings.is_empty()).then(|| (name.to_string(), serde_json::Value::Object(settings)))
        })
        .collect();
    if !configs.is_empty() {
        request.insert(
            "sdkMcpServerConfigs".to_string(),
            serde_json::Value::Object(configs),
        );
    }

    serde_json::Value::Object(request)
}

fn agents_config(options: &ClaudeAgentOptions) -> Option<serde_json::Value> {
    if options.agents.is_empty() {
        return None;
    }

    let mut agents = serde_json::Map::new();
    let mut names: Vec<_> = options.agents.keys().cloned().collect();
    names.sort();
    for name in names {
        let Some(agent) = options.agents.get(&name) else {
            continue;
        };
        agents.insert(name, serde_json::to_value(agent).ok()?);
    }
    Some(serde_json::Value::Object(agents))
}

pub fn control_request_payload(request_id: &str, request: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "type": "control_request",
        "request_id": request_id,
        "request": request,
    })
}

/// The `control_response` error frame for a request whose `request_id` is
/// `request_id` as sent (`None` when absent: TS's `JSON.stringify` drops it).
pub fn control_error_response_payload(
    request_id: Option<&serde_json::Value>,
    error: &str,
) -> serde_json::Value {
    control_response_payload(request_id, "error", "error", error.into())
}

/// The `control_response` success frame; `request_id` as in
/// [`control_error_response_payload`].
pub fn control_success_response_payload(
    request_id: Option<&serde_json::Value>,
    response: serde_json::Value,
) -> serde_json::Value {
    control_response_payload(request_id, "success", "response", response)
}

fn control_response_payload(
    request_id: Option<&serde_json::Value>,
    subtype: &str,
    key: &str,
    value: serde_json::Value,
) -> serde_json::Value {
    let mut response = serde_json::Map::new();
    response.insert("subtype".to_string(), subtype.into());
    if let Some(id) = request_id {
        response.insert("request_id".to_string(), id.clone());
    }
    response.insert(key.to_string(), value);
    serde_json::json!({"type": "control_response", "response": response})
}

/// Drive one control request over a bare transport, answering any control
/// request the CLI sends meanwhile. Other frames read while waiting are
/// discarded; sessions use the background runtime instead.
pub async fn send_control_request(
    transport: &mut dyn Transport,
    request: serde_json::Value,
) -> Result<serde_json::Map<String, serde_json::Value>> {
    send_control_request_with_callbacks(transport, request, &ControlCallbacks::default()).await
}

/// [`send_control_request`] with callbacks for the CLI's own requests.
pub async fn send_control_request_with_callbacks(
    transport: &mut dyn Transport,
    request: serde_json::Value,
    callbacks: &ControlCallbacks,
) -> Result<serde_json::Map<String, serde_json::Value>> {
    send_control_request_with_callbacks_and_timeout(
        transport,
        request,
        callbacks,
        Duration::from_secs(60),
    )
    .await
}

pub(crate) async fn send_control_request_with_callbacks_and_timeout(
    transport: &mut dyn Transport,
    request: serde_json::Value,
    callbacks: &ControlCallbacks,
    timeout_duration: Duration,
) -> Result<serde_json::Map<String, serde_json::Value>> {
    let request_id = new_request_id();
    let subtype = request_subtype(&request);
    match tokio::time::timeout(
        timeout_duration,
        send_control_request_with_id(transport, &request_id, request, callbacks),
    )
    .await
    {
        Ok(result) => result,
        Err(_) => Err(control_timeout_error(&subtype)),
    }
}

/// TS `Query.request`'s id, `Math.random().toString(36).substring(2, 15)`:
/// up to 13 random base-36 digits.
pub(crate) fn new_request_id() -> String {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut random = uuid::Uuid::new_v4().as_u128();
    (0..13)
        .map(|_| {
            let digit = DIGITS[(random % 36) as usize] as char;
            random /= 36;
            digit
        })
        .collect()
}

pub(crate) fn request_subtype(request: &serde_json::Value) -> String {
    request
        .get("subtype")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .to_string()
}

pub(crate) fn control_timeout_error(subtype: &str) -> ClaudeSDKError {
    ClaudeSDKError::Other(format!("Control request timeout: {subtype}"))
}

/// Whether the prompt waits for the initialize answer (TS `promptHold`:
/// `hasHookSetToBlock() || sendsLaunchFields()`). Otherwise it follows the
/// initialize request at once. `fields`: [`ControlCallbacks::initialize_fields`].
pub(crate) fn initialize_holds_prompt(
    options: &ClaudeAgentOptions,
    fields: &serde_json::Map<String, serde_json::Value>,
) -> bool {
    hooks_block_on_failure(&options.hooks)
        || crate::internal::delivery::Delivered::of(fields).launch_fields()
}

/// How long `query` waits for the initialize answer, and the error it ends
/// with, as the TS `Query` constructor: `dh + _se` (660 s) when a hook is set
/// to block on failure or launch fields other than MCP servers go in
/// initialize, which hold the prompt; otherwise no limit. `fields`:
/// [`ControlCallbacks::initialize_fields`].
pub(crate) fn initialize_deadline(
    options: &ClaudeAgentOptions,
    fields: &serde_json::Map<String, serde_json::Value>,
) -> Option<(Duration, &'static str)> {
    let message = if hooks_block_on_failure(&options.hooks) {
        "Claude Code did not answer initialize, so a hook set to onFailure: \"block\" could \
         not be confirmed and the prompt was not sent. Check the connection and start a new \
         session."
    } else if fields.contains_key("managedSettings") {
        "Claude Code did not answer initialize, so the managed settings could not be confirmed \
         and the prompt was not sent. Start a new session."
    } else if ["settings", "disallowedTools", "additionalDirectories"]
        .iter()
        .any(|key| fields.contains_key(*key))
    {
        "Claude Code did not answer initialize, so the values sent in it could not be confirmed \
         and the prompt was not sent. Start a new session."
    } else {
        return None;
    };
    Some((Duration::from_millis(660_000), message))
}

async fn send_control_request_with_id(
    transport: &mut dyn Transport,
    request_id: &str,
    request: serde_json::Value,
    callbacks: &ControlCallbacks,
) -> Result<serde_json::Map<String, serde_json::Value>> {
    let subtype = request_subtype(&request);
    let payload = control_request_payload(request_id, request);
    let mut encoded = serde_json::to_vec(&payload)?;
    encoded.push(b'\n');
    transport.write(&encoded).await?;

    while let Some(data) = transport.read().await? {
        let value: serde_json::Value = serde_json::from_slice(&data)?;
        match value.get("type").and_then(|v| v.as_str()) {
            Some("control_response") => {
                if let Some(response) = matching_control_response(&value, request_id) {
                    return parse_control_response(response, &subtype);
                }
            }
            Some("control_request") => {
                respond_to_control_request(transport, &value, callbacks).await?;
            }
            _ => {}
        }
    }

    Err(crate::internal::runtime::query_closed_error())
}

fn matching_control_response<'a>(
    value: &'a serde_json::Value,
    request_id: &str,
) -> Option<&'a serde_json::Map<String, serde_json::Value>> {
    let response = value.get("response")?.as_object()?;
    let response_id = response.get("request_id")?.as_str()?;
    (response_id == request_id).then_some(response)
}

/// Turn a `control_response.response` object into the request's result:
/// a `subtype` other than `"success"` fails as TS `Query.request` does
/// (message `Error(h.error)`, `errorCode` and `refusalCause` through `cU`,
/// and its `_n` `telemetryMessage` and `errorClass`);
/// `"success"` succeeds with the inner `response` object (`{}` when absent
/// or not an object).
pub(crate) fn parse_control_response(
    response: &serde_json::Map<String, serde_json::Value>,
    subtype: &str,
) -> Result<serde_json::Map<String, serde_json::Value>> {
    if response.get("subtype").and_then(|v| v.as_str()) != Some("success") {
        return Err(ClaudeSDKError::ControlRequest {
            subtype: subtype.to_string(),
            // JS `Error(x)`: no message for `undefined`, else `String(x)`.
            message: response
                .get("error")
                .map(|error| crate::sessions::js::to_string(Some(error)))
                .unwrap_or_default(),
            error_code: crate::error::cli_code(response.get("error_code")),
            refusal_cause: crate::error::cli_code(response.get("refusal_cause")),
            metadata: crate::error::ErrorMetadata::new(
                format!("Claude Code control request failed ({subtype})"),
                "control_request_failed",
            )
            .boxed(),
        });
    }
    Ok(response
        .get("response")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default())
}

/// Answer a control request inline on `transport`.
pub(crate) async fn respond_to_control_request(
    transport: &mut dyn Transport,
    value: &serde_json::Value,
    callbacks: &ControlCallbacks,
) -> Result<()> {
    let Some(response) = control_request_response(callbacks, value, AbortSignal::default()).await
    else {
        return Ok(());
    };
    let mut encoded = serde_json::to_vec(&response)?;
    encoded.push(b'\n');
    transport.write(&encoded).await
}

/// Build the `control_response` frame for one incoming `control_request`
/// (TS `processControlRequest` and the answer `handleControlRequest`
/// writes): `None` when TS sends no answer either (a callback answered
/// out-of-band). The answer carries the frame's `request_id` as sent, as TS.
/// `signal` reaches the callback as TS `options.signal`.
pub async fn control_request_response(
    callbacks: &ControlCallbacks,
    value: &serde_json::Value,
    signal: AbortSignal,
) -> Option<serde_json::Value> {
    let id = value.get("request_id");
    // The callbacks' `request_id`: a non-string id (the CLI sends none) as
    // its JSON text, an absent one as "".
    let request_id = match id {
        Some(serde_json::Value::String(id)) => id.clone(),
        Some(other) => other.to_string(),
        None => String::new(),
    };
    let request = match value.get("request") {
        // TS reads `e.request.subtype` first, which throws.
        None | Some(serde_json::Value::Null) => {
            return Some(control_error_response_payload(
                id,
                &format!(
                    "Cannot read properties of {} (reading 'subtype')",
                    crate::sessions::js::to_string(value.get("request"))
                ),
            ));
        }
        Some(request) => request.as_object().cloned().unwrap_or_default(),
    };
    let request_id = request_id.as_str();
    let subtype = request
        .get("subtype")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");
    if let Some(allowed) = &callbacks.allowed_control_requests {
        let subtype = request.get("subtype").and_then(|v| v.as_str());
        if !allowed.iter().any(|name| Some(name.as_str()) == subtype) {
            return Some(control_error_response_payload(
                id,
                "Control request not allowed by this host",
            ));
        }
    }

    let result: std::result::Result<Option<serde_json::Value>, String> = match subtype {
        "can_use_tool" => answer_can_use_tool(request_id, &request, callbacks, signal)
            .await
            .map_err(|error| error.to_string()),
        "hook_callback" => answer_hook_callback(&request, callbacks, signal)
            .await
            .map(Some)
            .map_err(|error| error.to_string()),
        "mcp_message" => {
            answer_mcp_control_request_in(
                &callbacks.sdk_mcp_servers,
                &request,
                &callbacks.mcp_routing,
            )
            .await
        }
        "elicitation" => {
            let options = ControlRequestOptions {
                signal,
                request_id: request_id.to_string(),
            };
            answer_elicitation(&request, callbacks.on_elicitation.as_ref(), options)
                .await
                .map_err(|error| error.to_string())
        }
        "request_user_dialog" => match &callbacks.on_user_dialog {
            Some(callback) => {
                let options = ControlRequestOptions {
                    signal,
                    request_id: request_id.to_string(),
                };
                answer_user_dialog(&request, callback, options)
                    .await
                    .map_err(|error| error.to_string())
            }
            // TS stays silent: another attached client may render the
            // dialog, and the CLI's deadline settles it otherwise.
            None => Ok(None),
        },
        // TS `wse`: left to the machine serving the session's tools.
        "remote_tool_call"
        | "remote_plumbing_call"
        | "remote_tools_probe"
        | "remote_tools_reannounce" => Ok(None),
        "oauth_token_refresh" => match &callbacks.get_oauth_token {
            Some(callback) => answer_oauth_token(&request, callback, signal)
                .await
                .map(Some)
                .map_err(|error| error.to_string()),
            None => Err("getOAuthToken callback is not provided.".to_string()),
        },
        "host_auth_token_refresh" => match &callbacks.get_host_auth_token {
            Some(callback) => answer_host_auth_token(&request, callback, signal)
                .await
                .map(Some)
                .map_err(|error| error.to_string()),
            None => Err("getHostAuthToken callback is not provided.".to_string()),
        },
        // TS `refreshWorkSecret` (remote control); the error text is TS's.
        "remote_control_work_secret" => {
            Err("refreshWorkSecret callback is not provided.".to_string())
        }
        _ => {
            let mut response = control_error_response_payload(
                id,
                &format!(
                    "Unsupported control request subtype: {}",
                    crate::sessions::js::to_string(request.get("subtype"))
                ),
            );
            response["response"]["error_code"] = "unsupported_request".into();
            return Some(response);
        }
    };
    match result {
        Ok(None) => None,
        Ok(Some(response)) => Some(control_success_response_payload(id, response)),
        Err(error) => Some(control_error_response_payload(id, &error)),
    }
}

/// Answer `oauth_token_refresh` as TS: the request's known fields go to
/// the callback, its answer comes back as `{accessToken}` (plus `reason`
/// when declined).
async fn answer_oauth_token(
    request: &serde_json::Map<String, serde_json::Value>,
    callback: &GetOAuthTokenCallback,
    signal: AbortSignal,
) -> Result<serde_json::Value> {
    use serde_json::{json, Value};
    let text = |key: &str| request.get(key).and_then(Value::as_str);
    let token_state = text("token_state").filter(|s| matches!(*s, "refused" | "not_refused"));
    let refused_call = text("refused_call").filter(|call| {
        token_state == Some("refused") && matches!(*call, "model" | "connector" | "other")
    });
    let answer = callback
        .call(OAuthTokenRequest {
            signal,
            kind: request.get("kind").cloned(),
            token_state: token_state.map(str::to_string),
            refused_call: refused_call.map(str::to_string),
            refused_bearer_sha256: request
                .get("refused_bearer_sha256")
                .and_then(Value::as_array)
                .cloned(),
        })
        .await?;
    Ok(match answer {
        OAuthTokenAnswer::Token(token) => json!({"accessToken": token}),
        OAuthTokenAnswer::NoToken => json!({"accessToken": null}),
        OAuthTokenAnswer::Declined(reason) => json!({"accessToken": null, "reason": reason}),
    })
}

/// Answer `host_auth_token_refresh` as TS: a token (or none) as
/// `{authToken}`, an object as the whole answer.
async fn answer_host_auth_token(
    request: &serde_json::Map<String, serde_json::Value>,
    callback: &GetHostAuthTokenCallback,
    signal: AbortSignal,
) -> Result<serde_json::Value> {
    use serde_json::{json, Value};
    let answer = callback
        .call(HostAuthTokenRequest {
            signal,
            status: request.get("status").cloned(),
            token_state: request
                .get("token_state")
                .and_then(Value::as_str)
                .filter(|state| *state == "not_refused")
                .map(str::to_string),
            // TS: any value but `undefined` and `false`, `null` included.
            has_waited: request
                .get("has_waited")
                .is_some_and(|waited| *waited != Value::Bool(false)),
        })
        .await?;
    Ok(match answer {
        HostAuthTokenAnswer::Token(token) => json!({"authToken": token}),
        HostAuthTokenAnswer::NoToken => json!({"authToken": null}),
        HostAuthTokenAnswer::Response(response) => Value::Object(response),
    })
}

/// Answer `elicitation`: the callback's result, or `{action: "decline"}`
/// without a callback, as TS.
async fn answer_elicitation(
    request: &serde_json::Map<String, serde_json::Value>,
    callback: Option<&OnElicitationCallback>,
    options: ControlRequestOptions,
) -> Result<Option<serde_json::Value>> {
    let Some(callback) = callback else {
        return Ok(Some(serde_json::json!({"action": "decline"})));
    };
    let result = callback
        .call(ElicitationRequest::from(request.clone()), options)
        .await?;
    Ok(result.map(serde_json::to_value).transpose()?)
}

async fn answer_user_dialog(
    request: &serde_json::Map<String, serde_json::Value>,
    callback: &OnUserDialogCallback,
    options: ControlRequestOptions,
) -> Result<Option<serde_json::Value>> {
    let result = callback
        .call(UserDialogRequest::from(request.clone()), options)
        .await?;
    Ok(result.map(serde_json::to_value).transpose()?)
}

/// Build the initialize `hooks` config (TS `buildInitializeRequest`): one
/// entry per event with at least one matcher, `None` without hooks.
fn build_hooks_config(
    options: &ClaudeAgentOptions,
) -> (Option<serde_json::Value>, HashMap<String, HookCallback>) {
    let mut callback_index = 0usize;
    let mut hook_callbacks = HashMap::new();
    let mut config = serde_json::Map::new();
    let mut events: Vec<_> = options.hooks.keys().cloned().collect();
    events.sort();

    for event in events {
        let Some(matchers) = options.hooks.get(&event) else {
            continue;
        };
        if matchers.is_empty() {
            continue;
        }
        let mut matcher_values = Vec::new();
        for matcher in matchers {
            let mut callback_ids = Vec::new();
            for callback in &matcher.hooks {
                let callback_id = format!("hook_{callback_index}");
                callback_index += 1;
                hook_callbacks.insert(callback_id.clone(), callback.clone());
                callback_ids.push(callback_id);
            }
            matcher_values.push(hook_matcher_wire_config(matcher, callback_ids));
        }
        config.insert(event, serde_json::Value::Array(matcher_values));
    }

    // TS sends `hooks` whenever the option is set, `{}` if every list is empty.
    let config = (!options.hooks.is_empty()).then_some(serde_json::Value::Object(config));
    (config, hook_callbacks)
}

async fn answer_hook_callback(
    request: &serde_json::Map<String, serde_json::Value>,
    callbacks: &ControlCallbacks,
    signal: AbortSignal,
) -> Result<serde_json::Value> {
    // TS `handleHookCallbacks`: `${yse}: ${callback_id}`, `undefined` included.
    let callback = string_field(request, "callback_id")
        .and_then(|callback_id| callbacks.hook_callbacks.get(&callback_id))
        .ok_or_else(|| {
            ClaudeSDKError::Other(format!(
                "No hook callback found for ID: {}",
                crate::sessions::js::to_string(request.get("callback_id"))
            ))
        })?;
    let input = request
        .get("input")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let tool_use_id = string_field(request, "tool_use_id");
    // TS `handleHookCallbacks` answers with whatever the callback returned.
    let context = HookContext {
        signal,
        request: request.clone(),
    };
    callback.call(input, tool_use_id, context).await
}

async fn answer_can_use_tool(
    request_id: &str,
    request: &serde_json::Map<String, serde_json::Value>,
    callbacks: &ControlCallbacks,
    signal: AbortSignal,
) -> Result<Option<serde_json::Value>> {
    let callback = callbacks
        .can_use_tool
        .as_ref()
        .ok_or_else(|| ClaudeSDKError::Other("canUseTool callback is not provided.".to_string()))?;
    // TS passes `tool_name` and `input` as they come; another type is only
    // in `context.request`.
    let tool_name = string_field(request, "tool_name").unwrap_or_default();
    let input = request
        .get("input")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    let flag = |key: &str| request.get(key) == Some(&serde_json::Value::Bool(true));
    let bool_field = |key: &str| request.get(key).and_then(|v| v.as_bool());
    let context = ToolPermissionContext {
        signal,
        suggestions: request.get("permission_suggestions").cloned(),
        tool_use_id: string_field(request, "tool_use_id"),
        agent_id: string_field(request, "agent_id"),
        blocked_path: string_field(request, "blocked_path"),
        mcp_server: typed_field(request, "mcp_server"),
        decision_reason: string_field(request, "decision_reason"),
        title: string_field(request, "title"),
        display_name: string_field(request, "display_name"),
        description: string_field(request, "description"),
        default_to_no: bool_field("default_to_no"),
        auto_mode_unchecked: flag("auto_mode_unchecked"),
        suppress_always_allow_rule: bool_field("suppress_always_allow_rule"),
        request_id: request_id.to_string(),
        matched_ask_rule: typed_field(request, "matched_ask_rule"),
        decision_reason_type: string_field(request, "decision_reason_type"),
        decision_reason_code: string_field(request, "decision_reason_code"),
        server_policy_ask_only: bool_field("server_policy_ask_only"),
        plan_floor_ask_only: bool_field("plan_floor_ask_only"),
        checked_call_ask_only: bool_field("checked_call_ask_only"),
        ask_only_false_cause: string_field(request, "ask_only_false_cause"),
        turn_in_own_words: flag("server_policy_ask_only") && flag("turn_in_own_words"),
        non_blocking: flag("non_blocking"),
        prompt_question: string_field(request, "prompt_question"),
        prompt_detail: string_field(request, "prompt_detail"),
        managed_rules_only: flag("managed_rules_only"),
        no_sandbox: flag("no_sandbox"),
        protected_file: string_field(request, "protected_file"),
        link_outside: typed_field(request, "link_outside"),
        command_reason: string_field(request, "command_reason"),
        ask_rule_source: string_field(request, "ask_rule_source"),
        tool_warning: string_field(request, "tool_warning"),
        plugin: string_field(request, "plugin"),
        requires_user_interaction: bool_field("requires_user_interaction"),
        server_prompt: string_field(request, "server_prompt"),
        computer_folder: typed_field(request, "computer_folder"),
        request: request.clone(),
    };
    let result = callback.call(tool_name, input.clone(), context).await?;
    // TS sends the callback's result as is; a CLI older than 2.1.207 (or of
    // unknown version) needs `updatedInput`, so it gets the original input.
    let Some(mut response) = permission_result_response(
        result,
        (!callbacks.allow_without_updated_input).then_some(input),
    ) else {
        return Ok(None);
    };
    // TS answers `{...result, toolUseID: request.tool_use_id}`.
    if let Some(id) = request.get("tool_use_id") {
        response.insert("toolUseID".to_string(), id.clone());
    }
    Ok(Some(serde_json::Value::Object(response)))
}

/// A field decoded into `T`; `None` when absent or of another shape.
fn typed_field<T: serde::de::DeserializeOwned>(
    request: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Option<T> {
    T::deserialize(request.get(key)?).ok()
}

fn string_field(request: &serde_json::Map<String, serde_json::Value>, key: &str) -> Option<String> {
    request.get(key).and_then(|v| v.as_str()).map(String::from)
}

fn permission_result_response(
    result: PermissionResult,
    original_input: Option<serde_json::Map<String, serde_json::Value>>,
) -> Option<serde_json::Map<String, serde_json::Value>> {
    let (mut response, classification) = match result {
        PermissionResult::NoResponse => return None,
        PermissionResult::Allow {
            updated_input,
            updated_permissions,
            decision_classification,
        } => {
            let mut response = serde_json::Map::new();
            response.insert(
                "behavior".to_string(),
                serde_json::Value::String("allow".to_string()),
            );
            if let Some(input) = updated_input.or(original_input) {
                response.insert("updatedInput".to_string(), serde_json::Value::Object(input));
            }
            // Sent as given, as TS spreads the callback's result.
            if let Some(updates) = updated_permissions {
                response.insert("updatedPermissions".to_string(), updates);
            }
            (response, decision_classification)
        }
        PermissionResult::Deny {
            message,
            interrupt,
            decision_classification,
        } => {
            let mut response = serde_json::Map::new();
            response.insert(
                "behavior".to_string(),
                serde_json::Value::String("deny".to_string()),
            );
            response.insert("message".to_string(), serde_json::Value::String(message));
            if interrupt {
                response.insert("interrupt".to_string(), serde_json::Value::Bool(true));
            }
            (response, decision_classification)
        }
    };
    if let Some(classification) = classification {
        response.insert(
            "decisionClassification".to_string(),
            String::from(classification).into(),
        );
    }
    Some(response)
}
