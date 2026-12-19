//! Arguments and results of the `Query` control methods on
//! [`crate::ClaudeAgentClient`] (TS `SDKControl*Response` and friends).
//!
//! Required TS fields default when absent, so an older or newer CLI that
//! leaves one out still decodes; fields this SDK does not model are kept in
//! `extra`.

use serde::{Deserialize, Serialize};

use super::{MCPServerStatus, SDKPluginConfig};

type JsonMap = serde_json::Map<String, serde_json::Value>;

/// TS `SDKControlInterruptResponse`: the async user messages that will still
/// run after an interrupt.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct InterruptReceipt {
    pub still_queued: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancelled: Option<Vec<String>>,
}

/// The `mode` of `set_mcp_permission_mode_override` (TS `'default' | 'auto'`;
/// `None` clears the override).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum McpPermissionModeOverride {
    Default,
    Auto,
}

/// The `thinking_display` of `set_max_thinking_tokens` (TS
/// `'summarized' | 'omitted' | 'highlights'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum ThinkingDisplayOverride {
    Summarized,
    Omitted,
    Highlights,
}

/// The settings file `update_settings` writes (TS `source`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub enum SettingsUpdateSource {
    LocalSettings,
    UserSettings,
}

/// `get_context_usage` detail (TS `'summary' | 'full'`; the CLI defaults to
/// `full`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum ContextUsageDetail {
    Summary,
    Full,
}

/// `read_file` encoding (TS `'utf-8' | 'base64'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ReadFileEncoding {
    #[serde(rename = "utf-8")]
    Utf8,
    #[serde(rename = "base64")]
    Base64,
}

/// TS `SlashCommand`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct SlashCommand {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub argument_hint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aliases: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builtin: Option<bool>,
    #[serde(flatten)]
    pub extra: JsonMap,
}

/// TS `ModelInfo`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct ModelInfo {
    #[serde(default)]
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_model: Option<String>,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_effort: Option<bool>,
    /// `low`, `medium`, `high`, `xhigh`, `max`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supported_effort_levels: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_adaptive_thinking: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_fast_mode: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_auto_mode: Option<bool>,
    #[serde(flatten)]
    pub extra: JsonMap,
}

/// TS `AgentInfo`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct AgentInfo {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(flatten)]
    pub extra: JsonMap,
}

/// TS `AccountInfo`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct AccountInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organization: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscription_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_source: Option<String>,
    /// `firstParty`, `bedrock`, `vertex`, `foundry`, `anthropicAws`,
    /// `anthropicGoogleCloud`, `mantle` or `gateway`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_provider: Option<String>,
    #[serde(flatten)]
    pub extra: JsonMap,
}

/// TS `SDKControlInitializeResponse`. The confirmation flags
/// (`hooks_applied`, `settings_applied`, ...) are in `extra`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct InitializationResult {
    #[serde(default)]
    pub commands: Vec<SlashCommand>,
    #[serde(default)]
    pub agents: Vec<AgentInfo>,
    #[serde(default)]
    pub output_style: String,
    #[serde(default)]
    pub available_output_styles: Vec<String>,
    #[serde(default)]
    pub models: Vec<ModelInfo>,
    #[serde(default)]
    pub account: AccountInfo,
    #[serde(flatten)]
    pub extra: JsonMap,
}

/// TS `SDKControlReadFileResponse`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct ReadFileResponse {
    #[serde(default)]
    pub contents: String,
    #[serde(default)]
    pub abs_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
    /// `base64` when asked for; absent means utf-8.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lossy: Option<bool>,
    #[serde(flatten)]
    pub extra: JsonMap,
}

/// Options of `reload_plugins` (TS `holdOnCacheImpact`, `addPlugins`,
/// `refuseIfBusy`).
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct ReloadPluginsOptions {
    pub hold_on_cache_impact: bool,
    pub add_plugins: Vec<SDKPluginConfig>,
    /// A busy session reloads nothing and the call fails with
    /// `error_code() == Some("reload_plugins_busy")`.
    pub refuse_if_busy: bool,
}

/// One plugin in [`ReloadPluginsResponse::plugins`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ReloadedPlugin {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(flatten)]
    pub extra: JsonMap,
}

/// TS `SDKControlReloadPluginsResponse`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ReloadPluginsResponse {
    #[serde(default)]
    pub commands: Vec<SlashCommand>,
    #[serde(default)]
    pub agents: Vec<AgentInfo>,
    #[serde(default)]
    pub plugins: Vec<ReloadedPlugin>,
    #[serde(default, rename = "mcpServers")]
    pub mcp_servers: Vec<MCPServerStatus>,
    #[serde(default)]
    pub error_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<bool>,
    /// `{mcp_servers_added, mcp_servers_removed, lsp_tool_change}`, with
    /// `held: true` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_impact: Option<serde_json::Value>,
    #[serde(flatten)]
    pub extra: JsonMap,
}

/// TS `SDKControlReloadSkillsResponse`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ReloadSkillsResponse {
    #[serde(default)]
    pub skills: Vec<SlashCommand>,
    #[serde(flatten)]
    pub extra: JsonMap,
}

/// TS `SDKControlReloadOutputStylesResponse`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ReloadOutputStylesResponse {
    #[serde(default)]
    pub available_output_styles: Vec<String>,
    #[serde(flatten)]
    pub extra: JsonMap,
}

/// TS `RewindFilesResult`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct RewindFilesResult {
    #[serde(default)]
    pub can_rewind: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files_changed: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub insertions: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deletions: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped_links: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped_for_failed_backup: Option<u64>,
    #[serde(flatten)]
    pub extra: JsonMap,
}

/// Options of `set_mcp_servers_with_options` (TS `setMcpServers`'s second
/// argument, read at runtime, not declared in `sdk.d.ts`).
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct SetMcpServersOptions {
    /// Send `connect_in_background: true` (TS `connectInBackground`).
    pub connect_in_background: bool,
}

/// TS `McpSetServersResult`: what `set_mcp_servers` changed.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct McpSetServersResult {
    /// Names of servers that were added.
    #[serde(default)]
    pub added: Vec<String>,
    /// Names of servers that were removed.
    #[serde(default)]
    pub removed: Vec<String>,
    /// Server name -> error message, for servers that failed to connect.
    #[serde(default)]
    pub errors: std::collections::HashMap<String, String>,
}

/// One item of [`McpReadResourceResponse::contents`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct McpResourceContents {
    #[serde(default)]
    pub uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Base64, for a binary item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<String>,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<JsonMap>,
}

/// TS `SDKControlMcpReadResourceResponse`. The contents are untrusted
/// third-party data.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct McpReadResourceResponse {
    #[serde(default)]
    pub contents: Vec<McpResourceContents>,
    #[serde(flatten)]
    pub extra: JsonMap,
}
