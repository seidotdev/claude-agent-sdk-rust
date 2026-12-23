use crate::error::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// Defines a forward-compatible string enum: known wire values map to unit
/// variants, anything else is preserved in `Other(String)`. Serializes to the
/// bare wire string (`#[serde(from = "String", into = "String")]`).
macro_rules! open_string_enum {
    (
        $(#[$meta:meta])*
        pub enum $name:ident {
            $(
                $(#[$vmeta:meta])*
                $variant:ident => $wire:literal $(| $alias:literal)*
            ),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
        #[serde(from = "String", into = "String")]
        pub enum $name {
            $(
                $(#[$vmeta])*
                $variant,
            )+
            /// A value not known at build time (forward-compatible).
            Other(String),
        }

        impl $name {
            /// The wire string for this value.
            pub fn as_str(&self) -> &str {
                match self {
                    $( $name::$variant => $wire, )+
                    $name::Other(value) => value.as_str(),
                }
            }
        }

        impl From<String> for $name {
            fn from(value: String) -> Self {
                match value.as_str() {
                    $( $wire $(| $alias)* => $name::$variant, )+
                    _ => $name::Other(value),
                }
            }
        }

        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                $name::from(value.to_string())
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                match value {
                    $name::Other(value) => value,
                    other => other.as_str().to_string(),
                }
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

pub mod messages;
pub use messages::*;
pub mod hooks;
pub use hooks::*;
pub mod config;
pub use config::*;
pub mod agent_options;
pub use agent_options::*;
pub mod control;
pub use control::*;
pub mod constants;
pub use constants::*;

// Enums and String Constants

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub enum PermissionMode {
    Default,
    AcceptEdits,
    Plan,
    BypassPermissions,
    DontAsk,
    Auto,
}

impl PermissionMode {
    /// The wire string for this mode (`"default"`, `"acceptEdits"`, ...).
    pub fn as_str(&self) -> &'static str {
        match self {
            PermissionMode::Default => "default",
            PermissionMode::AcceptEdits => "acceptEdits",
            PermissionMode::Plan => "plan",
            PermissionMode::BypassPermissions => "bypassPermissions",
            PermissionMode::DontAsk => "dontAsk",
            PermissionMode::Auto => "auto",
        }
    }

    /// Parse a wire string; `None` for a mode this SDK version does not know.
    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "default" => PermissionMode::Default,
            "acceptEdits" => PermissionMode::AcceptEdits,
            "plan" => PermissionMode::Plan,
            "bypassPermissions" => PermissionMode::BypassPermissions,
            "dontAsk" => PermissionMode::DontAsk,
            "auto" => PermissionMode::Auto,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum SdkBeta {
    #[serde(rename = "context-1m-2025-08-07")]
    Context1M20250807,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub enum SettingSource {
    User,
    Project,
    Local,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub enum ThinkingConfigType {
    Adaptive,
    Enabled,
    Disabled,
}

/// How thinking content is returned (TS `ThinkingConfig.display`,
/// `'summarized' | 'omitted'`). Sent as `--thinking-display`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum ThinkingDisplay {
    Summarized,
    Omitted,
}

impl ThinkingDisplay {
    /// The bare string passed to `--thinking-display`.
    pub fn as_str(&self) -> &'static str {
        match self {
            ThinkingDisplay::Summarized => "summarized",
            ThinkingDisplay::Omitted => "omitted",
        }
    }
}

/// Controls how much effort Claude puts into its response.
///
/// TS `EffortLevel` (`'low' | 'medium' | 'high' | 'xhigh' | 'max'`). Serializes to the bare
/// lowercase string the CLI expects for `--effort`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum EffortLevel {
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl EffortLevel {
    /// The bare string value passed to the `--effort` CLI flag.
    pub fn as_cli(&self) -> &'static str {
        match self {
            EffortLevel::Low => "low",
            EffortLevel::Medium => "medium",
            EffortLevel::High => "high",
            EffortLevel::Xhigh => "xhigh",
            EffortLevel::Max => "max",
        }
    }
}

/// `AgentDefinition.effort` (TS `EffortLevel | number`): a named effort
/// level or an explicit token count. Serializes to the bare string or number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
#[non_exhaustive]
pub enum AgentEffort {
    Level(EffortLevel),
    Tokens(i64),
}

impl From<EffortLevel> for AgentEffort {
    fn from(value: EffortLevel) -> Self {
        AgentEffort::Level(value)
    }
}

impl From<i64> for AgentEffort {
    fn from(value: i64) -> Self {
        AgentEffort::Tokens(value)
    }
}

impl From<i32> for AgentEffort {
    fn from(value: i32) -> Self {
        AgentEffort::Tokens(value.into())
    }
}

/// Task statuses that mean the task has finished and should be cleared from any
/// "active task" tracking. Spans both lifecycle vocabularies: `task_notification`
/// reports `stopped` (the CLI's mapped form of a killed task) while `task_updated`
/// reports the raw `killed`. Consumers should treat the status of a
/// `TaskNotificationMessage` and a `TaskUpdatedMessage` the same way.
pub const TERMINAL_TASK_STATUSES: [&str; 4] = ["completed", "failed", "stopped", "killed"];

/// Returns `true` when `status` is a terminal task status (see
/// [`TERMINAL_TASK_STATUSES`]).
pub fn is_terminal_task_status(status: &str) -> bool {
    TERMINAL_TASK_STATUSES.contains(&status)
}

open_string_enum! {
    /// Connection status of an MCP server in a `get_mcp_status` response.
    /// Unknown values are preserved in [`MCPServerConnectionStatus::Other`]
    /// (so a new CLI status never fails the whole call).
    #[non_exhaustive]
    pub enum MCPServerConnectionStatus {
        Connected => "connected",
        Failed => "failed",
        NeedsAuth => "needs-auth",
        Pending => "pending",
        Disabled => "disabled",
    }
}

// MCP Server Config Types (tagged enum pattern)

/// An external MCP server (TS `McpServerConfig` minus the in-process
/// `sdk` instance, which lives in `ClaudeAgentOptions::sdk_mcp_servers`).
///
/// As in TS `McpStdioServerConfig`, `type` is optional for stdio
/// servers on input: `{"command": "..."}` deserializes as [`Self::Stdio`].
/// Serialization always writes `type`.
///
/// `timeout` (per-call tool timeout in ms; the CLI ignores values below
/// 1000), `always_load` and `tools` (per-tool permission policy) are sent as
/// given, as TS passes the config through.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(remote = "Self", tag = "type", rename_all = "camelCase")]
#[non_exhaustive]
pub enum MCPServerConfig {
    /// TS `McpStdioServerConfig`.
    #[serde(rename = "stdio", rename_all = "camelCase")]
    #[non_exhaustive]
    Stdio {
        command: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        args: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        env: Option<HashMap<String, String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        always_load: Option<bool>,
    },
    /// TS `McpSSEServerConfig`.
    #[serde(rename_all = "camelCase")]
    #[non_exhaustive]
    Sse {
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        headers: Option<HashMap<String, String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tools: Option<Vec<McpServerToolPolicy>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        always_load: Option<bool>,
    },
    /// TS `McpHttpServerConfig`.
    #[serde(rename_all = "camelCase")]
    #[non_exhaustive]
    Http {
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        headers: Option<HashMap<String, String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tools: Option<Vec<McpServerToolPolicy>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        always_load: Option<bool>,
    },
    #[serde(rename = "sdk")]
    #[non_exhaustive]
    Sdk { name: String },
}

impl MCPServerConfig {
    pub fn stdio(command: impl Into<String>) -> Self {
        Self::Stdio {
            command: command.into(),
            args: None,
            env: None,
            timeout: None,
            always_load: None,
        }
    }

    pub fn sse(url: impl Into<String>) -> Self {
        Self::Sse {
            url: url.into(),
            headers: None,
            tools: None,
            timeout: None,
            always_load: None,
        }
    }

    pub fn http(url: impl Into<String>) -> Self {
        Self::Http {
            url: url.into(),
            headers: None,
            tools: None,
            timeout: None,
            always_load: None,
        }
    }

    pub fn sdk(name: impl Into<String>) -> Self {
        Self::Sdk { name: name.into() }
    }
}

open_string_enum! {
    /// TS `McpServerToolPolicy.permission_policy`.
    #[non_exhaustive]
    pub enum McpToolPermissionPolicy {
        AlwaysAllow => "always_allow",
        AlwaysAsk => "always_ask",
        AlwaysDeny => "always_deny",
    }
}

open_string_enum! {
    /// TS `McpServerToolPolicy.org_max_permission`.
    #[non_exhaustive]
    pub enum McpToolOrgMaxPermission {
        Allow => "allow",
        Ask => "ask",
        Blocked => "blocked",
    }
}

/// Per-tool permission policy for an MCP server (TS `McpServerToolPolicy`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct McpServerToolPolicy {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_policy: Option<McpToolPermissionPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub org_max_permission: Option<McpToolOrgMaxPermission>,
}

impl McpServerToolPolicy {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            permission_policy: None,
            org_max_permission: None,
        }
    }
}

impl Serialize for MCPServerConfig {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        MCPServerConfig::serialize(self, serializer)
    }
}

impl<'de> Deserialize<'de> for MCPServerConfig {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let mut value = serde_json::Value::deserialize(deserializer)?;
        if let serde_json::Value::Object(map) = &mut value {
            if !map.contains_key("type") {
                map.insert("type".to_string(), serde_json::json!("stdio"));
            }
        }
        MCPServerConfig::deserialize(value).map_err(serde::de::Error::custom)
    }
}

// Simple Struct Types

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct ToolsPreset {
    pub r#type: String,
    pub preset: String,
}

impl ToolsPreset {
    pub fn new(preset: impl Into<String>) -> Self {
        Self {
            r#type: "preset".to_string(),
            preset: preset.into(),
        }
    }
}

/// System prompt preset configuration (TS `systemPrompt: {type: 'preset'}`).
///
/// Serde keys are camelCase as in TS (`excludeDynamicSections`); the snake
/// case `exclude_dynamic_sections` is also accepted on input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SystemPromptPreset {
    /// Always `"preset"`.
    pub r#type: String,
    /// Always `"claude_code"`.
    pub preset: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub append: Option<String>,
    /// Strip per-user dynamic sections (working directory, auto-memory, git
    /// status) so the prompt stays cacheable across users. Sent as the
    /// initialize request's `excludeDynamicSections`.
    #[serde(
        default,
        rename = "excludeDynamicSections",
        alias = "exclude_dynamic_sections",
        skip_serializing_if = "Option::is_none"
    )]
    pub exclude_dynamic_sections: Option<bool>,
    /// Whether the session keeps the system prompt it recorded on its first
    /// request (`None` acts as `true`, except in bare mode). Sent as the
    /// initialize request's `systemPromptSnapshot`. Requires Claude Code
    /// 2.1.257+.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<bool>,
}

impl SystemPromptPreset {
    /// The `claude_code` preset with no options set.
    pub fn claude_code() -> Self {
        Self {
            r#type: "preset".to_string(),
            preset: "claude_code".to_string(),
            append: None,
            exclude_dynamic_sections: None,
            snapshot: None,
        }
    }

    pub fn with_append(mut self, append: impl Into<String>) -> Self {
        self.append = Some(append.into());
        self
    }

    pub fn with_exclude_dynamic_sections(mut self, exclude: bool) -> Self {
        self.exclude_dynamic_sections = Some(exclude);
        self
    }

    pub fn with_snapshot(mut self, snapshot: bool) -> Self {
        self.snapshot = Some(snapshot);
        self
    }
}

impl Default for SystemPromptPreset {
    fn default() -> Self {
        Self::claude_code()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct SystemPromptFile {
    pub r#type: String,
    pub path: String,
}

impl SystemPromptFile {
    pub fn new(path: impl Into<String>) -> Self {
        Self {
            r#type: "file".to_string(),
            path: path.into(),
        }
    }
}

/// Extended thinking configuration (the TS `ThinkingConfig` union,
/// discriminated by `type`).
///
/// Serde keys are camelCase as in TS (`budgetTokens`); the snake case
/// `budget_tokens` is also accepted on input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ThinkingConfig {
    pub r#type: ThinkingConfigType,
    /// Sent as `--max-thinking-tokens=<n>`; `enabled` without it is adaptive.
    #[serde(
        default,
        rename = "budgetTokens",
        alias = "budget_tokens",
        skip_serializing_if = "Option::is_none"
    )]
    pub budget_tokens: Option<i32>,
    /// Ignored for `disabled`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<ThinkingDisplay>,
}

impl ThinkingConfig {
    /// `{"type": "adaptive"}`.
    pub fn adaptive() -> Self {
        Self {
            r#type: ThinkingConfigType::Adaptive,
            budget_tokens: None,
            display: None,
        }
    }

    /// `{"type": "enabled", "budgetTokens": budget_tokens}`.
    pub fn enabled(budget_tokens: i32) -> Self {
        Self {
            r#type: ThinkingConfigType::Enabled,
            budget_tokens: Some(budget_tokens),
            display: None,
        }
    }

    /// `{"type": "disabled"}`.
    pub fn disabled() -> Self {
        Self {
            r#type: ThinkingConfigType::Disabled,
            budget_tokens: None,
            display: None,
        }
    }

    pub fn with_display(mut self, display: ThinkingDisplay) -> Self {
        self.display = Some(display);
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct TaskBudget {
    pub total: i32,
}

impl TaskBudget {
    pub fn new(total: i32) -> Self {
        Self { total }
    }
}

type JsonObject = serde_json::Map<String, serde_json::Value>;

/// Take `key` out of `map` as a `T`. A `null`, or a value that is not a `T`,
/// stays in `map`.
fn take_typed<T: serde::de::DeserializeOwned>(map: &mut JsonObject, key: &str) -> Option<T> {
    let typed = T::deserialize(map.get(key).filter(|value| !value.is_null())?).ok()?;
    map.remove(key);
    Some(typed)
}

/// A permission rule (TS `PermissionRuleValue`). Decoding keeps whatever the
/// typed fields do not hold (other keys, a `null` or non-string
/// `ruleContent`) in `extra`, so a rule goes back to the CLI as it came, as
/// TS passes it through.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", try_from = "JsonObject")]
#[non_exhaustive]
pub struct PermissionRuleValue {
    /// Serialized first, so a typed field set after decoding wins in the
    /// CLI's `JSON.parse`.
    #[serde(flatten)]
    pub extra: JsonObject,
    pub tool_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule_content: Option<String>,
}

impl PermissionRuleValue {
    pub fn new(tool_name: impl Into<String>) -> Self {
        Self {
            extra: Default::default(),
            tool_name: tool_name.into(),
            rule_content: None,
        }
    }
}

impl TryFrom<JsonObject> for PermissionRuleValue {
    type Error = &'static str;

    fn try_from(mut extra: JsonObject) -> std::result::Result<Self, Self::Error> {
        Ok(Self {
            tool_name: take_typed(&mut extra, "toolName").ok_or("toolName is not a string")?,
            rule_content: take_typed(&mut extra, "ruleContent"),
            extra,
        })
    }
}

/// A permission update (TS `PermissionUpdate`).
///
/// Every enum-typed field keeps values from a newer CLI verbatim (`Other`).
/// Decoding keeps whatever the typed fields do not hold (other keys, `null`s,
/// values of another shape) in `extra`, so a decoded update serializes back
/// as it came. An update serializes with only the fields that are set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", try_from = "JsonObject")]
#[non_exhaustive]
pub struct PermissionUpdate {
    /// Serialized first, so a typed field set after decoding wins in the
    /// CLI's `JSON.parse`.
    #[serde(flatten)]
    pub extra: JsonObject,
    pub r#type: PermissionUpdateType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules: Option<Vec<PermissionRuleValue>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub behavior: Option<PermissionBehavior>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<PermissionUpdateMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directories: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination: Option<PermissionUpdateDestination>,
}

impl TryFrom<JsonObject> for PermissionUpdate {
    type Error = &'static str;

    fn try_from(mut extra: JsonObject) -> std::result::Result<Self, Self::Error> {
        Ok(Self {
            r#type: take_typed(&mut extra, "type").ok_or("type is not a string")?,
            rules: take_typed(&mut extra, "rules"),
            behavior: take_typed(&mut extra, "behavior"),
            mode: take_typed(&mut extra, "mode"),
            directories: take_typed(&mut extra, "directories"),
            destination: take_typed(&mut extra, "destination"),
            extra,
        })
    }
}

impl PermissionUpdate {
    /// An update of `kind` with every other field unset.
    pub fn new(kind: impl Into<PermissionUpdateType>) -> Self {
        Self {
            extra: JsonObject::new(),
            r#type: kind.into(),
            rules: None,
            behavior: None,
            mode: None,
            directories: None,
            destination: None,
        }
    }
}

/// TS `AbortSignal` for a callback answering a CLI control request. It
/// fires when the CLI withdraws the request (`control_cancel_request`) or the
/// session closes. A withdrawn request's callback keeps running and its
/// answer is still sent, as TS does; on close the callback's future is
/// dropped and nothing is sent. The `Default` signal never fires.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct AbortSignal(tokio::sync::watch::Receiver<bool>);

impl Default for AbortSignal {
    fn default() -> Self {
        Self(tokio::sync::watch::channel(false).1)
    }
}

impl AbortSignal {
    /// A signal and the sender that fires it (`send(true)`).
    pub(crate) fn new() -> (tokio::sync::watch::Sender<bool>, Self) {
        let (tx, rx) = tokio::sync::watch::channel(false);
        (tx, Self(rx))
    }

    /// Whether the signal has fired (TS `signal.aborted`).
    pub fn is_aborted(&self) -> bool {
        *self.0.borrow()
    }

    /// Resolves when the signal fires; never, once the request completed.
    pub async fn aborted(&self) {
        let mut rx = self.0.clone();
        if rx.wait_for(|aborted| *aborted).await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

/// The ask rule that forced a permission prompt (TS
/// `ToolPermissionContext.matchedAskRule`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct MatchedAskRule {
    pub source: String,
    pub tool_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule_content: Option<String>,
}

/// The `options` TS passes to `canUseTool`.
///
/// TS passes `suggestions` and the request's public fields (`blocked_path`,
/// `decision_reason`, `title`, `display_name`, `description`,
/// `default_to_no`, `suppress_always_allow_rule`, `tool_use_id`, `agent_id`,
/// the keys of `mcp_server` and `matched_ask_rule`) as they come. A typed
/// field here is set only when the value has the declared JSON type; a value
/// of another type is in [`Self::request`], as TS's callback sees it.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct ToolPermissionContext {
    /// Fires when the CLI withdraws the request or the session closes.
    pub signal: AbortSignal,
    /// The request's `permission_suggestions` as sent (`None` when absent),
    /// as TS passes it. Return it as `updated_permissions` to apply every
    /// suggestion as given; `Vec::<PermissionUpdate>::deserialize` reads
    /// well-formed entries.
    pub suggestions: Option<serde_json::Value>,
    pub tool_use_id: Option<String>,
    pub agent_id: Option<String>,
    pub blocked_path: Option<String>,
    /// For `mcp__*` tools: the serving MCP server and its source. Key trust
    /// decisions on `source`, not on the name.
    pub mcp_server: Option<McpServerProvenance>,
    pub decision_reason: Option<String>,
    pub title: Option<String>,
    pub display_name: Option<String>,
    pub description: Option<String>,
    /// Open the prompt on its decline option, with no one-key approve.
    pub default_to_no: Option<bool>,
    /// Auto mode's safety check did not run for this call; an allow covers
    /// this call only.
    pub auto_mode_unchecked: bool,
    /// Offer no persistent "don't ask again" choice.
    pub suppress_always_allow_rule: Option<bool>,
    /// The control request's `request_id`, for an answer sent out-of-band
    /// (see [`PermissionResult::NoResponse`]). A non-string id (the CLI
    /// sends none) is its JSON text; an absent one is empty.
    pub request_id: String,
    /// Set when a user ask rule forced this prompt.
    pub matched_ask_rule: Option<MatchedAskRule>,
    // The fields below are those TS passes at runtime beyond `sdk.d.ts`
    // (TS `processControlRequest`), each set only when the request's
    // snake_case key passes TS's type check.
    /// `decision_reason_type`, when a string.
    pub decision_reason_type: Option<String>,
    /// `decision_reason_code`, when a string.
    pub decision_reason_code: Option<String>,
    /// `server_policy_ask_only`, when a boolean. A replayed request
    /// (`reinitialize`) never carries it.
    pub server_policy_ask_only: Option<bool>,
    /// `plan_floor_ask_only`, when a boolean; never on a replay.
    pub plan_floor_ask_only: Option<bool>,
    /// `checked_call_ask_only`, when a boolean; never on a replay.
    pub checked_call_ask_only: Option<bool>,
    /// `ask_only_false_cause`, when a string; never on a replay.
    pub ask_only_false_cause: Option<String>,
    /// Both `server_policy_ask_only` and `turn_in_own_words` are `true`;
    /// never on a replay.
    pub turn_in_own_words: bool,
    /// `non_blocking` is `true`.
    pub non_blocking: bool,
    /// `prompt_question`, when a string.
    pub prompt_question: Option<String>,
    /// `prompt_detail`, when a string.
    pub prompt_detail: Option<String>,
    /// `managed_rules_only` is `true`.
    pub managed_rules_only: bool,
    /// `no_sandbox` is `true`; never on a replay.
    pub no_sandbox: bool,
    /// `protected_file`, when a string.
    pub protected_file: Option<String>,
    /// `link_outside`, when its `path` and `landing` are strings.
    pub link_outside: Option<LinkOutside>,
    /// `command_reason`, when a string.
    pub command_reason: Option<String>,
    /// `ask_rule_source`, when a string.
    pub ask_rule_source: Option<String>,
    /// `tool_warning`, when a string.
    pub tool_warning: Option<String>,
    /// `plugin`, when a string.
    pub plugin: Option<String>,
    /// `requires_user_interaction`, when a boolean.
    pub requires_user_interaction: Option<bool>,
    /// `server_prompt`, when a string.
    pub server_prompt: Option<String>,
    /// `computer_folder`, when its `path` and `computer_name` are strings.
    pub computer_folder: Option<ComputerFolder>,
    /// The `can_use_tool` request as received (a `reinitialize` replay
    /// without the keys TS clears): every value TS builds its options from,
    /// including `tool_name` and `input` when they are not a string and an
    /// object (the callback then gets `""` and `{}`).
    pub request: JsonObject,
}

/// A `can_use_tool` request's `link_outside` (TS passes the object as is).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct LinkOutside {
    pub path: String,
    pub landing: String,
    /// The object's other keys.
    #[serde(flatten)]
    pub extra: JsonObject,
}

/// A `can_use_tool` request's `computer_folder` (TS keeps these two keys).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ComputerFolder {
    pub path: String,
    pub computer_name: String,
}

open_string_enum! {
    /// Who decided a permission answer (TS `PermissionDecisionClassification`).
    #[non_exhaustive]
    pub enum PermissionDecisionClassification {
        UserTemporary => "user_temporary",
        UserPermanent => "user_permanent",
        UserReject => "user_reject",
        Config => "config",
    }
}

/// A `can_use_tool` answer (TS `PermissionResult | null`). The response
/// always carries the request's `toolUseID`, as TS sends it.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum PermissionResult {
    #[non_exhaustive]
    Allow {
        updated_input: Option<serde_json::Map<String, serde_json::Value>>,
        /// Sent as given, as TS spreads the callback's result:
        /// [`ToolPermissionContext::suggestions`] to apply every
        /// suggestion, or a list of [`PermissionUpdate`]s
        /// (`serde_json::json!([update])`).
        updated_permissions: Option<serde_json::Value>,
        decision_classification: Option<PermissionDecisionClassification>,
    },
    #[non_exhaustive]
    Deny {
        message: String,
        interrupt: bool,
        decision_classification: Option<PermissionDecisionClassification>,
    },
    /// TS `null`: the host already sent the control response out-of-band
    /// (echoing [`ToolPermissionContext::request_id`]), so the SDK writes
    /// nothing. The tool stays blocked if nobody answered.
    NoResponse,
}

impl PermissionResult {
    pub fn allow() -> Self {
        Self::Allow {
            updated_input: None,
            updated_permissions: None,
            decision_classification: None,
        }
    }

    pub fn deny(message: impl Into<String>) -> Self {
        Self::Deny {
            message: message.into(),
            interrupt: false,
            decision_classification: None,
        }
    }
}

/// The `options` TS passes to `onElicitation` and `onUserDialog`.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct ControlRequestOptions {
    /// Fires when the CLI withdraws the request or the session closes.
    pub signal: AbortSignal,
    /// The control request's `request_id`, for an answer sent out-of-band
    /// (return `None` from the callback then). A non-string id (the CLI
    /// sends none) is its JSON text; an absent one is empty.
    pub request_id: String,
}

/// An MCP server asks for user input (TS `ElicitationRequest`). Decoded from
/// the `elicitation` control request, whatever its shape: TS passes each
/// value as it comes, so a typed field is `None` when the key is absent or
/// its value has another JSON type, and `extra` keeps such a value.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(from = "JsonObject")]
#[non_exhaustive]
pub struct ElicitationRequest {
    /// The request's other keys (`subtype` included) and the values the
    /// typed fields do not hold. Serialized first, so a typed field wins.
    #[serde(flatten)]
    pub extra: JsonObject,
    /// Wire `mcp_server_name`.
    #[serde(rename = "mcp_server_name", skip_serializing_if = "Option::is_none")]
    pub server_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// `form` (structured input) or `url` (browser-based auth).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub elicitation_id: Option<String>,
    /// JSON Schema of the requested input (`form` mode).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested_schema: Option<JsonObject>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl From<JsonObject> for ElicitationRequest {
    fn from(mut extra: JsonObject) -> Self {
        Self {
            server_name: take_typed(&mut extra, "mcp_server_name"),
            message: take_typed(&mut extra, "message"),
            mode: take_typed(&mut extra, "mode"),
            url: take_typed(&mut extra, "url"),
            elicitation_id: take_typed(&mut extra, "elicitation_id"),
            requested_schema: take_typed(&mut extra, "requested_schema"),
            title: take_typed(&mut extra, "title"),
            display_name: take_typed(&mut extra, "display_name"),
            description: take_typed(&mut extra, "description"),
            extra,
        }
    }
}

/// The answer to an [`ElicitationRequest`] (TS `ElicitationResult`, the MCP
/// `ElicitResult`). Sent as given, as TS sends the callback's result.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ElicitationResult {
    /// Other keys, such as `_meta` (MCP `ElicitResult` passes unknown keys
    /// through). Serialized first, so a typed field wins.
    #[serde(flatten)]
    pub extra: JsonObject,
    pub action: ElicitationAction,
    /// Form values; only with `Accept`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<JsonObject>,
}

impl ElicitationResult {
    pub fn new(action: ElicitationAction) -> Self {
        Self {
            extra: Default::default(),
            action,
            content: None,
        }
    }
}

/// The CLI asks the host to render a blocking dialog (TS
/// `UserDialogRequest`). Decoded from the `request_user_dialog` control
/// request, whatever its shape: TS passes each value as it comes, so a typed
/// field is `None` when the key is absent or its value has another JSON
/// type, and `extra` keeps such a value.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(from = "JsonObject")]
#[non_exhaustive]
pub struct UserDialogRequest {
    /// The request's other keys (`subtype` included) and the values the
    /// typed fields do not hold. Serialized first, so a typed field wins.
    #[serde(flatten)]
    pub extra: JsonObject,
    /// Open set; answer a kind you do not know with
    /// [`UserDialogResult::Cancelled`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dialog_kind: Option<String>,
    /// Dialog-specific data; its shape depends on `dialog_kind`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payload: Option<JsonObject>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_use_id: Option<String>,
}

impl From<JsonObject> for UserDialogRequest {
    fn from(mut extra: JsonObject) -> Self {
        Self {
            dialog_kind: take_typed(&mut extra, "dialog_kind"),
            payload: take_typed(&mut extra, "payload"),
            tool_use_id: take_typed(&mut extra, "tool_use_id"),
            extra,
        }
    }
}

/// The answer to a [`UserDialogRequest`] (TS `UserDialogResult`). On
/// `Cancelled` the CLI applies the dialog's default behavior.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "behavior", rename_all = "lowercase")]
#[non_exhaustive]
pub enum UserDialogResult {
    #[non_exhaustive]
    Completed {
        result: serde_json::Value,
    },
    Cancelled,
}

impl UserDialogResult {
    pub fn completed(result: serde_json::Value) -> Self {
        Self::Completed { result }
    }
}

/// Declares an async callback newtype: `new(closure)`, `call(...)` and a
/// `Debug` that hides the closure.
macro_rules! async_callback {
    ($(#[$meta:meta])* $name:ident($($arg:ident: $ty:ty),*) -> $out:ty) => {
        $(#[$meta])*
        #[derive(Clone)]
        #[allow(clippy::type_complexity)]
        #[non_exhaustive]
        pub struct $name(
            Arc<dyn Fn($($ty),*) -> Pin<Box<dyn Future<Output = Result<$out>> + Send>> + Send + Sync>,
        );

        impl std::fmt::Debug for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.debug_tuple(stringify!($name)).field(&"<callback>").finish()
            }
        }

        impl $name {
            pub fn new<F, Fut>(callback: F) -> Self
            where
                F: Fn($($ty),*) -> Fut + Send + Sync + 'static,
                Fut: Future<Output = Result<$out>> + Send + 'static,
            {
                Self(Arc::new(move |$($arg),*| Box::pin(callback($($arg),*))))
            }

            pub async fn call(&self, $($arg: $ty),*) -> Result<$out> {
                (self.0)($($arg),*).await
            }
        }
    };
}

async_callback! {
    /// TS `canUseTool`: decides a tool call the CLI asks about.
    CanUseToolCallback(
        tool_name: String,
        input: serde_json::Map<String, serde_json::Value>,
        context: ToolPermissionContext
    ) -> PermissionResult
}

async_callback! {
    /// TS `onElicitation`. `None` is TS `null`: the host answered
    /// out-of-band, so nothing is written.
    OnElicitationCallback(request: ElicitationRequest, options: ControlRequestOptions)
        -> Option<ElicitationResult>
}

async_callback! {
    /// TS `onUserDialog`. `None` is TS `null`: the host answered
    /// out-of-band, so nothing is written.
    OnUserDialogCallback(request: UserDialogRequest, options: ControlRequestOptions)
        -> Option<UserDialogResult>
}

type StderrFn = dyn Fn(String) + Send + Sync;

#[derive(Clone)]
#[non_exhaustive]
pub struct StderrCallback(Arc<StderrFn>);

impl std::fmt::Debug for StderrCallback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("StderrCallback")
            .field(&"<callback>")
            .finish()
    }
}

impl StderrCallback {
    pub fn new<F>(callback: F) -> Self
    where
        F: Fn(String) + Send + Sync + 'static,
    {
        Self(Arc::new(callback))
    }

    pub fn call(&self, line: String) {
        (self.0)(line);
    }
}

/// Declares a synchronous callback newtype: `new(closure)`, `call(...)`
/// and a `Debug` that hides the closure.
macro_rules! sync_callback {
    ($(#[$meta:meta])* $name:ident($($arg:ident: $ty:ty),*) -> $out:ty) => {
        $(#[$meta])*
        #[derive(Clone)]
        #[allow(clippy::type_complexity, clippy::unused_unit)]
        #[non_exhaustive]
        pub struct $name(Arc<dyn Fn($($ty),*) -> $out + Send + Sync>);

        impl std::fmt::Debug for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.debug_tuple(stringify!($name)).field(&"<callback>").finish()
            }
        }

        #[allow(clippy::unused_unit)]
        impl $name {
            pub fn new<F>(callback: F) -> Self
            where
                F: Fn($($ty),*) -> $out + Send + Sync + 'static,
            {
                Self(Arc::new(callback))
            }

            pub fn call(&self, $($arg: $ty),*) -> $out {
                (self.0)($($arg),*)
            }
        }
    };
}

sync_callback! {
    /// TS `hostSpawn`: spawns the CLI from the command the SDK prepared
    /// (program, argv, environment, cwd, piped stdio).
    HostSpawnCallback(command: &mut tokio::process::Command)
        -> std::io::Result<tokio::process::Child>
}

sync_callback! {
    /// TS `onProcessSpawned`: the CLI's process id and how long the spawn
    /// call took.
    ProcessSpawnedCallback(pid: u32, info: ProcessSpawnInfo) -> ()
}

sync_callback! {
    /// TS `onProcessExit`: the CLI's exit code, `None` when a signal
    /// ended it.
    ProcessExitCallback(code: Option<i32>) -> ()
}

/// The second argument of [`ProcessSpawnedCallback`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct ProcessSpawnInfo {
    /// Milliseconds the spawn call took (TS `spawnSyncMs`).
    pub spawn_sync_ms: f64,
}

/// An `oauth_token_refresh` request (TS `getOAuthToken`'s argument).
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct OAuthTokenRequest {
    /// Fires when the CLI withdraws the request or the session closes.
    pub signal: AbortSignal,
    pub kind: Option<serde_json::Value>,
    /// `"refused"` or `"not_refused"`.
    pub token_state: Option<String>,
    /// With `token_state` `"refused"`: `"model"`, `"connector"` or
    /// `"other"`.
    pub refused_call: Option<String>,
    pub refused_bearer_sha256: Option<Vec<serde_json::Value>>,
}

/// Why the host has no OAuth token (TS `onDecline` reasons).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum OAuthDeclineReason {
    SignedOut,
    IdentityChanged,
    Transient,
    RefreshFailed,
}

/// What [`GetOAuthTokenCallback`] answers.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum OAuthTokenAnswer {
    /// `{accessToken: token}`.
    Token(String),
    /// `{accessToken: null}`.
    NoToken,
    /// `{accessToken: null, reason}` (TS `onDecline(reason)`, then no token).
    Declined(OAuthDeclineReason),
}

/// A `host_auth_token_refresh` request (TS `getHostAuthToken`'s argument).
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct HostAuthTokenRequest {
    /// Fires when the CLI withdraws the request or the session closes.
    pub signal: AbortSignal,
    pub status: Option<serde_json::Value>,
    /// `"not_refused"` when the CLI says so, else `None`.
    pub token_state: Option<String>,
    pub has_waited: bool,
}

/// What [`GetHostAuthTokenCallback`] answers.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum HostAuthTokenAnswer {
    /// `{authToken: token}`.
    Token(String),
    /// `{authToken: null}`.
    NoToken,
    /// This object, as the whole answer.
    Response(serde_json::Map<String, serde_json::Value>),
}

async_callback! {
    /// TS `getOAuthToken`.
    GetOAuthTokenCallback(request: OAuthTokenRequest) -> OAuthTokenAnswer
}

async_callback! {
    /// TS `getHostAuthToken`.
    GetHostAuthTokenCallback(request: HostAuthTokenRequest) -> HostAuthTokenAnswer
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct SDKPluginConfig {
    pub r#type: String,
    pub path: String,
    /// Load skills, hooks, agents and commands from the plugin, but not its
    /// MCP servers (`--plugin-dir-no-mcp`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip_mcp_discovery: Option<bool>,
    /// The organization requires this plugin (read by TS at runtime, not
    /// declared in `sdk.d.ts`): it also goes in the initialize request, and
    /// the CLI reads that at launch (`--await-initialize`), when `claude
    /// --version` reports 2.1.326 or newer; an older or unknown CLI gets it
    /// on argv only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_by_organization: Option<bool>,
}

impl SDKPluginConfig {
    /// A local plugin folder (TS `{type: 'local', path}`).
    pub fn new(path: impl Into<String>) -> Self {
        Self {
            r#type: "local".to_string(),
            path: path.into(),
            skip_mcp_discovery: None,
            required_by_organization: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct MCPToolAnnotations {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_only: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destructive: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open_world: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct MCPToolInfo {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub annotations: Option<MCPToolAnnotations>,
    /// The MCP Apps members of the tool's `_meta` (TS `_meta`).
    #[serde(rename = "_meta", default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<serde_json::Map<String, serde_json::Value>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct MCPServerInfo {
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct MCPServerStatus {
    pub name: String,
    pub status: MCPServerConnectionStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server_info: Option<MCPServerInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config: Option<MCPServerStatusConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    /// Where the server definition came from (`sdk`, `plugin`, or a config
    /// scope; an open set).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<MCPToolInfo>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct MCPStatusResponse {
    #[serde(default)]
    pub mcp_servers: Vec<MCPServerStatus>,
}

open_string_enum! {
    /// `SDKContextUsageCategory.id`. A later CLI may add values; TS says to
    /// treat an unknown one ([`ContextUsageCategoryId::Other`]) as absent.
    #[non_exhaustive]
    pub enum ContextUsageCategoryId {
        SystemPrompt => "system_prompt",
        SystemTools => "system_tools",
        McpTools => "mcp_tools",
        McpInstructions => "mcp_instructions",
        McpToolsDeferred => "mcp_tools_deferred",
        SystemToolsDeferred => "system_tools_deferred",
        CustomAgents => "custom_agents",
        MemoryFiles => "memory_files",
        Skills => "skills",
        Messages => "messages",
        AutocompactBuffer => "autocompact_buffer",
        CompactBuffer => "compact_buffer",
        FreeSpace => "free_space",
    }
}

open_string_enum! {
    /// `SDKContextUsageCategory.kind`: what the row is.
    #[non_exhaustive]
    pub enum ContextUsageCategoryKind {
        Used => "used",
        Free => "free",
        Buffer => "buffer",
        Deferred => "deferred",
    }
}

/// One row of [`ContextUsageResponse::categories`]. TS `getContextUsage`
/// returns the CLI's answer as is, so keys this type does not name are kept
/// in `extra`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct ContextUsageCategory {
    /// Which row this is; stable where `name` is not. `None` from a CLI that
    /// predates it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<ContextUsageCategoryId>,
    pub name: String,
    pub tokens: i32,
    /// What the row is; classify rows on this, not on `name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ContextUsageCategoryKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_deferred: Option<bool>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct ContextUsageResponse {
    pub categories: Vec<ContextUsageCategory>,
    pub total_tokens: i32,
    pub max_tokens: i32,
    pub raw_max_tokens: i32,
    pub percentage: f64,
    pub model: String,
    pub is_auto_compact_enabled: bool,
    pub memory_files: Vec<serde_json::Map<String, serde_json::Value>>,
    pub mcp_tools: Vec<serde_json::Map<String, serde_json::Value>>,
    pub agents: Vec<serde_json::Map<String, serde_json::Value>>,
    pub grid_rows: Vec<Vec<serde_json::Map<String, serde_json::Value>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_compact_threshold: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deferred_builtin_tools: Option<Vec<serde_json::Map<String, serde_json::Value>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_tools: Option<Vec<serde_json::Map<String, serde_json::Value>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_prompt_sections: Option<Vec<serde_json::Map<String, serde_json::Value>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slash_commands: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skills: Option<serde_json::Value>,
    /// The rest of the CLI's answer (e.g. `messageBreakdown`, `apiUsage`),
    /// which TS returns as is.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

// MCP Server Status Config (tagged enum)

/// Server configuration as reported by `get_mcp_status` (TS
/// `McpServerStatusConfig`).
///
/// Deserialization is lenient: a
/// stdio config without `type` parses as [`Self::Stdio`], and a config of
/// any other or unexpected shape is kept as [`Self::Other`] rather than
/// failing the whole response.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(remote = "Self", tag = "type", rename_all = "camelCase")]
#[non_exhaustive]
pub enum MCPServerStatusConfig {
    #[serde(rename = "sdk")]
    #[non_exhaustive]
    Sdk { name: String },
    #[serde(rename = "claudeai-proxy")]
    #[non_exhaustive]
    ClaudeAiProxy {
        url: String,
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout: Option<u64>,
    },
    #[serde(rename_all = "camelCase")]
    #[non_exhaustive]
    Sse {
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        headers: Option<HashMap<String, String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tools: Option<Vec<McpServerToolPolicy>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        always_load: Option<bool>,
    },
    #[serde(rename_all = "camelCase")]
    #[non_exhaustive]
    Http {
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        headers: Option<HashMap<String, String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tools: Option<Vec<McpServerToolPolicy>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        always_load: Option<bool>,
    },
    #[serde(rename = "stdio", rename_all = "camelCase")]
    #[non_exhaustive]
    Stdio {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        args: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        env: Option<HashMap<String, String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        always_load: Option<bool>,
    },
    /// A config type this SDK does not model (for example an IDE transport
    /// such as `ws`), or a known type with an unexpected shape. Holds the
    /// raw JSON as sent by the CLI.
    #[serde(skip)]
    Other(serde_json::Value),
}

impl Serialize for MCPServerStatusConfig {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        match self {
            MCPServerStatusConfig::Other(value) => value.serialize(serializer),
            other => MCPServerStatusConfig::serialize(other, serializer),
        }
    }
}

impl<'de> Deserialize<'de> for MCPServerStatusConfig {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let raw = serde_json::Value::deserialize(deserializer)?;
        let mut value = raw.clone();
        if let serde_json::Value::Object(map) = &mut value {
            if !map.contains_key("type") {
                map.insert("type".to_string(), serde_json::json!("stdio"));
            }
        }
        Ok(MCPServerStatusConfig::deserialize(value).unwrap_or(MCPServerStatusConfig::Other(raw)))
    }
}
