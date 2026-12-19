use serde::{Deserialize, Serialize};

use super::{AgentEffort, PermissionMode, SettingSource};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub enum SkillsConfig {
    All,
    Names(Vec<String>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub enum SessionStoreFlushMode {
    #[default]
    Batched,
    Eager,
}

/// TS `SandboxNetworkConfig`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct SandboxNetworkConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_domains: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub denied_domains: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_managed_domains_only: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_unix_sockets: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_all_unix_sockets: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_local_binding: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_mach_lookup: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub http_proxy_port: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub socks_proxy_port: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strict_allowlist: Option<bool>,
    /// `"deny"`: a host that no list names is never allowed. Needed beside
    /// [`SandboxSettings::default`] = `"allow"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<SandboxNetworkDefault>,
    /// macOS only: `"commands"` or `"everything"` (TS `appliesTo`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub applies_to: Option<SandboxNetworkAppliesTo>,
    /// Request rules. Each entry is a pattern string such as
    /// `"example.com/api/**"`, or an object
    /// `{path, when?, platforms?}` (the `ask*`/`deny*` lists also take
    /// `unless?`, `reason?`, `yesLasts?`), passed through as TS declares it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_read: Option<Vec<serde_json::Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_write: Option<Vec<serde_json::Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ask_read: Option<Vec<serde_json::Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ask_write: Option<Vec<serde_json::Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deny_read: Option<Vec<serde_json::Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deny_write: Option<Vec<serde_json::Value>>,
    /// macOS only: git hosts as `"host:port"`, such as `"github.com:22"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trust_git_over_ssh: Option<Vec<String>>,
    /// macOS only: localhost TCP ports sandboxed commands can connect to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_local_ports: Option<Vec<u16>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tls_terminate: Option<SandboxTlsTerminate>,
}

/// `SandboxNetworkConfig.tlsTerminate`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct SandboxTlsTerminate {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ca_cert_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ca_key_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude_domains: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub only_where_needed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra_ca_cert_paths: Option<Vec<String>>,
}

/// TS `SandboxFilesystemConfig`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct SandboxFilesystemConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_write: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deny_write: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deny_read: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_read: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_managed_read_paths_only: Option<bool>,
    /// Whether sandboxed commands can write a path no list names. Falls back
    /// to [`SandboxSettings::default`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<SandboxDefault>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
}

/// TS `SandboxCredentialsConfig`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct SandboxCredentialsConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preset: Option<SandboxCredentialsPreset>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<SandboxCredentialFile>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub env_vars: Option<Vec<SandboxCredentialEnvVar>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_plaintext_inject: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aws_pairs: Option<Vec<SandboxAwsPair>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sigv4: Option<SandboxSigv4>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum SandboxCredentialsPreset {
    None,
    Standard,
}

/// What the sandbox does with a credential: hide it or replace it with a mask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum SandboxCredentialMode {
    Deny,
    Mask,
}

/// `onExtractNoMatch`: what happens when `extract` matches nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum SandboxExtractNoMatch {
    Deny,
    Error,
    Warn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum SandboxCredentialDecode {
    Jwt,
}

/// An entry of `SandboxCredentialsConfig.files`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct SandboxCredentialFile {
    pub path: String,
    pub mode: SandboxCredentialMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extract: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_extract_no_match: Option<SandboxExtractNoMatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decode: Option<SandboxCredentialDecode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mask_claims: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mask_duplicates: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inject_hosts: Option<Vec<String>>,
}

impl SandboxCredentialFile {
    pub fn new(path: impl Into<String>, mode: SandboxCredentialMode) -> Self {
        Self {
            path: path.into(),
            mode,
            extract: None,
            on_extract_no_match: None,
            decode: None,
            mask_claims: None,
            mask_duplicates: None,
            inject_hosts: None,
        }
    }
}

/// An entry of `SandboxCredentialsConfig.envVars`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct SandboxCredentialEnvVar {
    pub name: String,
    pub mode: SandboxCredentialMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extract: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_extract_no_match: Option<SandboxExtractNoMatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decode: Option<SandboxCredentialDecode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mask_claims: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inject_hosts: Option<Vec<String>>,
}

impl SandboxCredentialEnvVar {
    pub fn new(name: impl Into<String>, mode: SandboxCredentialMode) -> Self {
        Self {
            name: name.into(),
            mode,
            extract: None,
            on_extract_no_match: None,
            decode: None,
            mask_claims: None,
            inject_hosts: None,
        }
    }
}

/// An entry of `SandboxCredentialsConfig.awsPairs`: the names of the
/// variables that hold one AWS key pair.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct SandboxAwsPair {
    pub access_key_id_var: String,
    pub secret_access_key_var: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_token_var: Option<String>,
}

impl SandboxAwsPair {
    pub fn new(
        access_key_id_var: impl Into<String>,
        secret_access_key_var: impl Into<String>,
    ) -> Self {
        Self {
            access_key_id_var: access_key_id_var.into(),
            secret_access_key_var: secret_access_key_var.into(),
            session_token_var: None,
        }
    }
}

/// `SandboxCredentialsConfig.sigv4`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct SandboxSigv4 {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub streaming: Option<SandboxSigv4Mode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub presigned: Option<SandboxSigv4Mode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sigv4a: Option<SandboxSigv4Mode>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum SandboxSigv4Mode {
    Deny,
    Passthrough,
}

/// `SandboxSettings.ripgrep`: the ripgrep the sandbox runs.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SandboxRipgrep {
    pub command: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub args: Option<Vec<String>>,
}

impl SandboxRipgrep {
    pub fn new(command: impl Into<String>) -> Self {
        Self {
            command: command.into(),
            args: None,
        }
    }
}

/// Sandbox violations to leave unreported (TS `SandboxIgnoreViolations`,
/// `Record<string, string[]>`).
///
/// Maps a command pattern to a list of strings. A violation is left
/// unreported when the command's text contains the pattern and the
/// violation's text contains one of the strings. The pattern `"*"` matches
/// every command. Both checks are plain substring matches, not globs.
///
/// Example: `{"*": ["/etc/hosts"]}` leaves violations that mention
/// `/etc/hosts` unreported for every command. This only affects which
/// violations are reported, not what the sandbox blocks.
pub type SandboxIgnoreViolations = std::collections::BTreeMap<String, Vec<String>>;

/// TS `SandboxSettings`, merged into `--settings` as `sandbox`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct SandboxSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_allow_bash_if_sandboxed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub excluded_commands: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_unsandboxed_commands: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<SandboxNetworkConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ignore_violations: Option<SandboxIgnoreViolations>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enable_weaker_nested_sandbox: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fail_if_unavailable: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filesystem: Option<SandboxFilesystemConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credentials: Option<SandboxCredentialsConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_nested_user_namespaces: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_new_repositories: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enable_weaker_network_isolation: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_apple_events: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_managed_excluded_commands_only: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ripgrep: Option<SandboxRipgrep>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bwrap_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub socat_path: Option<String>,
    /// `"deny"` is the full sandbox; `"allow"` (macOS only) needs
    /// `network.default = "deny"` and leaves files open.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<SandboxDefault>,
    /// Keys this crate does not model, kept as sent (the TS schema is loose).
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// A subagent definition (TS `AgentDefinition`), sent in the initialize
/// request's `agents` map with `None` fields left out.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct AgentDefinition {
    pub description: String,
    pub prompt: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disallowed_tools: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skills: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory: Option<SettingSource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mcp_servers: Option<Vec<serde_json::Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub initial_prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_turns: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<bool>,
    /// A named effort level or a token count (TS `EffortLevel | number`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<AgentEffort>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<PermissionMode>,
    /// Experimental: critical reminder added to the system prompt.
    #[serde(
        rename = "criticalSystemReminder_EXPERIMENTAL",
        skip_serializing_if = "Option::is_none"
    )]
    pub critical_system_reminder_experimental: Option<String>,
    /// Token count at which this agent compacts its own conversation when it
    /// runs as a subagent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_compact_window: Option<u64>,
    /// Run without the user, project and local CLAUDE.md files when it runs as
    /// a subagent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub omit_claude_md: Option<bool>,
    /// Agent type (or comma-separated list of up to four) spawned as a
    /// background observer whenever this agent runs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observer: Option<String>,
    /// Postamble appended to each activity digest sent to the observer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observer_message: Option<String>,
}

impl AgentDefinition {
    /// An agent with `description` and `prompt` and every optional field
    /// unset.
    pub fn new(description: impl Into<String>, prompt: impl Into<String>) -> Self {
        Self {
            description: description.into(),
            prompt: prompt.into(),
            ..Default::default()
        }
    }
}

// ---------------------------------------------------------------------------
// Permission update vocabulary (TS `PermissionBehavior`,
// `PermissionUpdateDestination` and `PermissionUpdate.type`).
//
// Each enum keeps an `Other(String)` fallback so values from a newer CLI
// round-trip instead of failing to deserialize.
// ---------------------------------------------------------------------------

macro_rules! open_string_enum {
    (
        $(#[$meta:meta])*
        $name:ident { $($variant:ident => $wire:literal),* $(,)? }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        pub enum $name {
            $($variant,)*
            /// A value this SDK version does not know, kept verbatim.
            Other(String),
        }

        impl $name {
            /// The wire string for this value.
            pub fn as_str(&self) -> &str {
                match self {
                    $($name::$variant => $wire,)*
                    $name::Other(value) => value,
                }
            }
        }

        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                match value {
                    $($wire => $name::$variant,)*
                    other => $name::Other(other.to_string()),
                }
            }
        }

        impl From<String> for $name {
            fn from(value: String) -> Self {
                $name::from(value.as_str())
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.as_str().to_string()
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl PartialEq<str> for $name {
            fn eq(&self, other: &str) -> bool {
                self.as_str() == other
            }
        }

        impl PartialEq<&str> for $name {
            fn eq(&self, other: &&str) -> bool {
                self.as_str() == *other
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                self.as_str()
            }
        }

        impl Serialize for $name {
            fn serialize<S: serde::Serializer>(
                &self,
                serializer: S,
            ) -> std::result::Result<S::Ok, S::Error> {
                serializer.serialize_str(self.as_str())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(
                deserializer: D,
            ) -> std::result::Result<Self, D::Error> {
                Ok($name::from(String::deserialize(deserializer)?))
            }
        }
    };
}

open_string_enum! {
    /// Permission rule behavior (`"allow" | "deny" | "ask"`).
    PermissionBehavior {
        Allow => "allow",
        Deny => "deny",
        Ask => "ask",
    }
}

open_string_enum! {
    /// Where a permission update applies and is kept (TS
    /// `PermissionUpdateDestination`).
    PermissionUpdateDestination {
        UserSettings => "userSettings",
        ProjectSettings => "projectSettings",
        LocalSettings => "localSettings",
        Session => "session",
        CliArg => "cliArg",
    }
}

open_string_enum! {
    /// The kind of a permission update (`PermissionUpdate.type`).
    PermissionUpdateType {
        AddRules => "addRules",
        ReplaceRules => "replaceRules",
        RemoveRules => "removeRules",
        SetMode => "setMode",
        AddDirectories => "addDirectories",
        RemoveDirectories => "removeDirectories",
    }
}

/// `PermissionUpdate.mode`: a [`PermissionMode`], or a mode this SDK version
/// does not know, kept verbatim so a suggestion from a newer CLI round-trips
/// (the raw string passes through).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PermissionUpdateMode {
    Known(PermissionMode),
    /// A value this SDK version does not know, kept verbatim.
    Other(String),
}

impl PermissionUpdateMode {
    /// The wire string for this mode.
    pub fn as_str(&self) -> &str {
        match self {
            PermissionUpdateMode::Known(mode) => mode.as_str(),
            PermissionUpdateMode::Other(value) => value,
        }
    }

    /// The typed mode, or `None` when it is unknown.
    pub fn known(&self) -> Option<PermissionMode> {
        match self {
            PermissionUpdateMode::Known(mode) => Some(*mode),
            PermissionUpdateMode::Other(_) => None,
        }
    }
}

impl From<PermissionMode> for PermissionUpdateMode {
    fn from(value: PermissionMode) -> Self {
        PermissionUpdateMode::Known(value)
    }
}

impl From<&str> for PermissionUpdateMode {
    fn from(value: &str) -> Self {
        match PermissionMode::from_wire(value) {
            Some(mode) => PermissionUpdateMode::Known(mode),
            None => PermissionUpdateMode::Other(value.to_string()),
        }
    }
}

impl From<String> for PermissionUpdateMode {
    fn from(value: String) -> Self {
        match PermissionMode::from_wire(&value) {
            Some(mode) => PermissionUpdateMode::Known(mode),
            None => PermissionUpdateMode::Other(value),
        }
    }
}

impl PartialEq<PermissionMode> for PermissionUpdateMode {
    fn eq(&self, other: &PermissionMode) -> bool {
        self.known() == Some(*other)
    }
}

impl std::fmt::Display for PermissionUpdateMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for PermissionUpdateMode {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for PermissionUpdateMode {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        Ok(PermissionUpdateMode::from(String::deserialize(
            deserializer,
        )?))
    }
}

// ---------------------------------------------------------------------------
// can_use_tool shadowing advisory.
// ---------------------------------------------------------------------------

/// `can_use_tool` is set but some tool calls are auto-approved before it runs.
///
/// The SDK reports it through `tracing::warn!` when connecting or
/// starting a query; it is advisory only, since shadowing can be intentional.
/// Compute it ahead of time with [`can_use_tool_shadowed_warning`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CanUseToolShadowedWarning {
    pub message: String,
}

impl CanUseToolShadowedWarning {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for CanUseToolShadowedWarning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// TS `kpt`: the advisory for `permission_mode` and `allowed_tools` (the
/// option as given). An entry counts when it is non-empty and has no `(`.
fn shadowed_warning_message(
    permission_mode: Option<PermissionMode>,
    allowed_tools: &[String],
) -> Option<String> {
    if permission_mode == Some(PermissionMode::BypassPermissions) {
        return Some(
            "canUseTool will not be invoked: permissionMode 'bypassPermissions' auto-approves \
             every tool call (except explicit deny rules) before the callback is consulted. To \
             gate every tool call, use a PreToolUse hook instead."
                .to_string(),
        );
    }
    let bare: Vec<&str> = allowed_tools
        .iter()
        .map(String::as_str)
        .filter(|entry| !entry.is_empty() && !entry.contains('('))
        .collect();
    if bare.is_empty() {
        return None;
    }
    Some(format!(
        "canUseTool will not be invoked for: {}. Bare allowedTools entries auto-approve the \
         whole tool before the callback is consulted. To gate every tool call, use a \
         PreToolUse hook; or remove the bare names from allowedTools so they fall through to \
         canUseTool. Allow rules from settings files can also shadow the callback but are not \
         visible here.",
        bare.join(", ")
    ))
}

/// The [`CanUseToolShadowedWarning`] these options would produce, if any
/// (TS `_ie`): `None` unless `can_use_tool` is set.
pub fn can_use_tool_shadowed_warning(
    options: &super::ClaudeAgentOptions,
) -> Option<CanUseToolShadowedWarning> {
    options.can_use_tool.as_ref()?;
    shadowed_warning_message(options.permission_mode, &options.allowed_tools)
        .map(|message| CanUseToolShadowedWarning { message })
}

/// Emit the [`CanUseToolShadowedWarning`] via `tracing::warn!`, if any. Call
/// once per query construction / connect, after the `can_use_tool` /
/// `permission_prompt_tool_name` mutual-exclusion check.
pub(crate) fn warn_if_can_use_tool_shadowed(options: &super::ClaudeAgentOptions) {
    if let Some(warning) = can_use_tool_shadowed_warning(options) {
        tracing::warn!(
            target: "claude_agent_sdk::CanUseToolShadowedWarning",
            "{}",
            warning.message
        );
    }
}

open_string_enum! {
    /// What the sandbox does with whatever no list names (`"allow" | "deny"`).
    SandboxDefault {
        Allow => "allow",
        Deny => "deny",
    }
}

open_string_enum! {
    /// `network.default` of the sandbox settings (TS allows only `"deny"`).
    SandboxNetworkDefault {
        Deny => "deny",
    }
}

open_string_enum! {
    /// `network.appliesTo` of the sandbox settings.
    SandboxNetworkAppliesTo {
        Commands => "commands",
        Everything => "everything",
    }
}
