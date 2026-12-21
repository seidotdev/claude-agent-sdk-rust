use crate::error::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use super::PermissionBehavior;

pub type HookFuture = Pin<Box<dyn Future<Output = Result<serde_json::Value>> + Send>>;
type HookFn = dyn Fn(serde_json::Value, Option<String>, HookContext) -> HookFuture + Send + Sync;

/// The `options` TS passes to a hook callback.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct HookContext {
    /// Fires when the CLI withdraws the request or the session closes.
    pub signal: super::AbortSignal,
    /// The `hook_callback` request as received. TS passes its `input` and
    /// `tool_use_id` as they come; the callback gets `null` for an absent
    /// `input` and `None` for a `tool_use_id` that is not a string, so those
    /// values are only here.
    pub request: serde_json::Map<String, serde_json::Value>,
}

#[derive(Clone)]
#[non_exhaustive]
pub struct HookCallback(Arc<HookFn>);

impl std::fmt::Debug for HookCallback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("HookCallback").field(&"<callback>").finish()
    }
}

impl HookCallback {
    pub fn new<F, Fut>(callback: F) -> Self
    where
        F: Fn(serde_json::Value, Option<String>, HookContext) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<serde_json::Value>> + Send + 'static,
    {
        Self(Arc::new(move |input, tool_use_id, context| {
            Box::pin(callback(input, tool_use_id, context))
        }))
    }

    pub async fn call(
        &self,
        input: serde_json::Value,
        tool_use_id: Option<String>,
        context: HookContext,
    ) -> Result<serde_json::Value> {
        (self.0)(input, tool_use_id, context).await
    }
}

macro_rules! hook_events {
    ($($variant:ident($wire:literal, $input:ident)),* $(,)?) => {
        open_string_enum! {
            /// Hook event names (TS `HookEvent`, `HOOK_EVENTS`), keys of
            /// `ClaudeAgentOptions.hooks`. [`HookMap`] keeps `String` keys, so a
            /// name this crate does not know yet still registers; `HookEvent`
            /// converts into `String`, so `ClaudeAgentOptionsBuilder::hook`
            /// accepts either.
            #[non_exhaustive]
            pub enum HookEvent {
                $($variant => $wire),*
            }
        }

        /// Every hook event this crate knows (TS `HOOK_EVENTS`), in TS order.
        pub const HOOK_EVENTS: &[&str] = &[$($wire),*];

        /// Hook input, discriminated by `hook_event_name` (TS `HookInput`).
        ///
        /// An event this crate does not know, or a payload without
        /// `hook_event_name`, decodes to [`HookInput::Unknown`] with the raw
        /// JSON. A known event with a malformed payload is a decode error.
        #[derive(Debug, Clone)]
        #[allow(clippy::large_enum_variant)]
        #[non_exhaustive]
        pub enum HookInput {
            $($variant($input),)*
            Unknown(serde_json::Value),
        }

        impl HookInput {
            /// The event this input belongs to.
            pub fn hook_event(&self) -> HookEvent {
                match self {
                    $(HookInput::$variant(_) => HookEvent::$variant,)*
                    HookInput::Unknown(value) => HookEvent::from(
                        value.get("hook_event_name").and_then(|v| v.as_str()).unwrap_or_default(),
                    ),
                }
            }
        }

        impl Serialize for HookInput {
            fn serialize<S: serde::Serializer>(
                &self,
                serializer: S,
            ) -> std::result::Result<S::Ok, S::Error> {
                let mut value = match self {
                    $(HookInput::$variant(input) => {
                        serde_json::to_value(input).map_err(serde::ser::Error::custom)?
                    })*
                    HookInput::Unknown(value) => return value.serialize(serializer),
                };
                if let Some(map) = value.as_object_mut() {
                    map.insert("hook_event_name".into(), self.hook_event().as_str().into());
                }
                value.serialize(serializer)
            }
        }

        impl<'de> Deserialize<'de> for HookInput {
            fn deserialize<D: serde::Deserializer<'de>>(
                deserializer: D,
            ) -> std::result::Result<Self, D::Error> {
                let mut value = serde_json::Value::deserialize(deserializer)?;
                let event = value
                    .get("hook_event_name")
                    .and_then(|v| v.as_str())
                    .map(HookEvent::from);
                let Some(map) = value.as_object_mut().filter(|_| {
                    !matches!(event, None | Some(HookEvent::Other(_)))
                }) else {
                    return Ok(HookInput::Unknown(value));
                };
                map.remove("hook_event_name");
                Ok(match event {
                    $(Some(HookEvent::$variant) => HookInput::$variant(
                        serde_json::from_value(value).map_err(serde::de::Error::custom)?,
                    ),)*
                    _ => unreachable!("unknown events returned above"),
                })
            }
        }

        $(
            impl From<$input> for HookInput {
                fn from(input: $input) -> Self {
                    HookInput::$variant(input)
                }
            }
        )*
    };
}

hook_events! {
    PreToolUse("PreToolUse", PreToolUseHookInput),
    PostToolUse("PostToolUse", PostToolUseHookInput),
    PostToolUseFailure("PostToolUseFailure", PostToolUseFailureHookInput),
    PostToolBatch("PostToolBatch", PostToolBatchHookInput),
    Notification("Notification", NotificationHookInput),
    UserPromptSubmit("UserPromptSubmit", UserPromptSubmitHookInput),
    UserPromptExpansion("UserPromptExpansion", UserPromptExpansionHookInput),
    SessionStart("SessionStart", SessionStartHookInput),
    SessionEnd("SessionEnd", SessionEndHookInput),
    Stop("Stop", StopHookInput),
    StopFailure("StopFailure", StopFailureHookInput),
    Interrupt("Interrupt", InterruptHookInput),
    SubagentStart("SubagentStart", SubagentStartHookInput),
    SubagentStop("SubagentStop", SubagentStopHookInput),
    PreCompact("PreCompact", PreCompactHookInput),
    PostCompact("PostCompact", PostCompactHookInput),
    PreModelSwitch("PreModelSwitch", PreModelSwitchHookInput),
    PostModelSwitch("PostModelSwitch", PostModelSwitchHookInput),
    PermissionRequest("PermissionRequest", PermissionRequestHookInput),
    PermissionDenied("PermissionDenied", PermissionDeniedHookInput),
    Setup("Setup", SetupHookInput),
    TeammateIdle("TeammateIdle", TeammateIdleHookInput),
    TaskCreated("TaskCreated", TaskCreatedHookInput),
    TaskCompleted("TaskCompleted", TaskCompletedHookInput),
    Elicitation("Elicitation", ElicitationHookInput),
    ElicitationResult("ElicitationResult", ElicitationResultHookInput),
    ConfigChange("ConfigChange", ConfigChangeHookInput),
    WorktreeCreate("WorktreeCreate", WorktreeCreateHookInput),
    WorktreeRemove("WorktreeRemove", WorktreeRemoveHookInput),
    InstructionsLoaded("InstructionsLoaded", InstructionsLoadedHookInput),
    CwdChanged("CwdChanged", CwdChangedHookInput),
    FileChanged("FileChanged", FileChangedHookInput),
    DirectoryAdded("DirectoryAdded", DirectoryAddedHookInput),
    MessageDisplay("MessageDisplay", MessageDisplayHookInput),
    PreSkillShellCommand("PreSkillShellCommand", PreSkillShellCommandHookInput),
}

/// What happens when a callback in a [`HookMatcher`] fails.
///
/// TS `HookCallbackMatcher.onFailure` (`'continue' | 'block'`). Sent on the initialize request as the
/// matcher's `onFailure` key. Unknown values are carried through verbatim in
/// [`HookOnFailure::Other`]; the CLI reads any value other than `"continue"`
/// as `"block"`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum HookOnFailure {
    /// A failure counts as no decision (the CLI default).
    Continue,
    /// A callback that errors, returns nothing usable, or returns a value the
    /// CLI rejects blocks the action.
    Block,
    /// Any other value, passed through as-is.
    Other(String),
}

impl HookOnFailure {
    /// The wire string for this value.
    pub fn as_str(&self) -> &str {
        match self {
            HookOnFailure::Continue => "continue",
            HookOnFailure::Block => "block",
            HookOnFailure::Other(value) => value,
        }
    }

    /// Whether the CLI treats this value as fail-closed. Any value other than
    /// `"continue"` is read as `"block"`.
    pub fn blocks(&self) -> bool {
        !matches!(self, HookOnFailure::Continue)
    }
}

impl From<&str> for HookOnFailure {
    fn from(value: &str) -> Self {
        match value {
            "continue" => HookOnFailure::Continue,
            "block" => HookOnFailure::Block,
            other => HookOnFailure::Other(other.to_string()),
        }
    }
}

impl From<String> for HookOnFailure {
    fn from(value: String) -> Self {
        HookOnFailure::from(value.as_str())
    }
}

impl std::fmt::Display for HookOnFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for HookOnFailure {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for HookOnFailure {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        Ok(HookOnFailure::from(String::deserialize(deserializer)?))
    }
}

#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct HookMatcher {
    pub matcher: Option<String>,
    pub hooks: Vec<HookCallback>,
    /// Timeout in seconds for all hooks in this matcher (CLI default: 60).
    pub timeout: Option<f64>,
    /// What happens when a callback in this matcher fails. With
    /// [`HookOnFailure::Block`], a callback that errors, returns nothing, or
    /// returns a value the CLI rejects (such as `permissionDecision: "Deny"`)
    /// blocks the action, so a callback with no opinion must return `{}`.
    /// Unrecognized keys are not a failure. `Stop`, `SubagentStop`,
    /// `TaskCompleted` and `TeammateIdle` ignore this option. A
    /// `PermissionRequest` block counts only if it lands before `can_use_tool`
    /// answers. Unset or `Continue` counts a failure as no decision. With
    /// `Block`, connecting to a CLI too old to honor it fails with
    /// `CLIConnectionError`.
    pub on_failure: Option<HookOnFailure>,
}

impl HookMatcher {
    pub fn new(callback: HookCallback) -> Self {
        Self {
            matcher: None,
            hooks: vec![callback],
            timeout: None,
            on_failure: None,
        }
    }

    pub fn matcher(mut self, matcher: impl Into<String>) -> Self {
        self.matcher = Some(matcher.into());
        self
    }

    pub fn timeout(mut self, timeout: f64) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Set what happens when a callback in this matcher fails (`onFailure`).
    pub fn on_failure(mut self, on_failure: impl Into<HookOnFailure>) -> Self {
        self.on_failure = Some(on_failure.into());
        self
    }

    /// Whether this matcher makes hook failures fail closed (an `on_failure`
    /// other than `"continue"`).
    pub fn blocks_on_failure(&self) -> bool {
        self.on_failure.as_ref().is_some_and(HookOnFailure::blocks)
    }
}

pub type HookMap = HashMap<String, Vec<HookMatcher>>;

/// Build the per-matcher object sent in the initialize request's `hooks`
/// config (TS `buildInitializeRequest`): `{"matcher"?, "hookCallbackIds",
/// "timeout"?, "onFailure"?}`, each optional key only when set.
pub(crate) fn hook_matcher_wire_config(
    matcher: &HookMatcher,
    callback_ids: Vec<String>,
) -> serde_json::Value {
    let mut value = serde_json::Map::new();
    if let Some(text) = &matcher.matcher {
        value.insert("matcher".to_string(), text.clone().into());
    }
    value.insert(
        "hookCallbackIds".to_string(),
        serde_json::Value::Array(
            callback_ids
                .into_iter()
                .map(serde_json::Value::String)
                .collect(),
        ),
    );
    if let Some(timeout) = matcher.timeout {
        value.insert("timeout".to_string(), serde_json::json!(timeout));
    }
    if let Some(on_failure) = &matcher.on_failure {
        value.insert(
            "onFailure".to_string(),
            serde_json::Value::String(on_failure.as_str().to_string()),
        );
    }
    serde_json::Value::Object(value)
}

/// Whether any matcher in `hooks` is set to fail closed (TS
/// `hasHookSetToBlock`).
pub(crate) fn hooks_block_on_failure(hooks: &HookMap) -> bool {
    hooks.values().flatten().any(HookMatcher::blocks_on_failure)
}

/// TS `initialize` error texts.
pub(crate) const HOOK_ON_FAILURE_UNSUPPORTED_MESSAGE: &str =
    "The process answering initialize does not honor onFailure on hook matchers, so a \
     hook that fails would not block. Update Claude Code if it is old, or remove \
     onFailure: \"block\" from your hooks.";

pub(crate) const HOOKS_NOT_APPLIED_MESSAGE: &str =
    "This session was already running and did not register your hooks, so a hook set to \
     onFailure: \"block\" would never run. Start a new session, or remove onFailure: \
     \"block\" from your hooks.";

/// Guard to run after every initialize response.
///
/// When a matcher is set to fail closed, a responder that does not honor
/// `onFailure` (`hook_on_failure_supported` is not exactly `true`) or that did not
/// register the hooks on the first initialize (`hooks_applied` is exactly
/// `false`; a missing key passes) would make the guard fail open or never run, so this returns a
/// `CLIConnectionError`.
pub(crate) fn check_initialize_response_hook_on_failure(
    blocks_on_failure: bool,
    first: bool,
    response: &serde_json::Value,
) -> Result<()> {
    if !blocks_on_failure {
        return Ok(());
    }
    if response.get("hook_on_failure_supported") != Some(&serde_json::Value::Bool(true)) {
        return Err(
            crate::error::CLIConnectionError::new(HOOK_ON_FAILURE_UNSUPPORTED_MESSAGE).into(),
        );
    }
    // A re-sent initialize (`reinitialize`) may leave hooks unapplied, as TS.
    if first && response.get("hooks_applied") == Some(&serde_json::Value::Bool(false)) {
        return Err(crate::error::CLIConnectionError::new(HOOKS_NOT_APPLIED_MESSAGE).into());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Typed hook input/output payloads (the TS SDK's hook types).
//
// The hook callback itself stays generic over `serde_json::Value` for
// flexibility; these strongly-typed structs let callers deserialize a known
// event or construct a structured response.
// Input field names are snake_case on the wire; output field names are
// camelCase, matching the CLI exactly.
// ---------------------------------------------------------------------------

/// Reasoning effort in effect when a hook fires.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct HookEffort {
    /// Effort level for the current turn (e.g. `"low"`, `"high"`, `"max"`),
    /// after any downgrade for the selected model.
    pub level: String,
}

/// Context window of the model in use (TS `BaseHookInput.context_window`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct HookContextWindow {
    /// Size of the model's context window, in tokens.
    pub context_window_size: u64,
}

/// Fields common to every hook input (TS `BaseHookInput`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct BaseHookInput {
    pub session_id: String,
    pub transcript_path: String,
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<String>,
    /// UUID of the user prompt being processed. Absent until the first user
    /// input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_id: Option<String>,
    /// Subagent id, present only when the hook fires inside a subagent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    /// Agent type name, inside a subagent or on the main thread of an
    /// `--agent` session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_type: Option<String>,
    /// Effort in effect for the current turn, on models that support effort.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<HookEffort>,
    /// Model in use, including any `[1m]` suffix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<HookContextWindow>,
}

/// MCP server serving a tool, and where its definition came from (TS
/// `McpServerProvenance`). `source: "sdk"` is one of this host's in-process
/// servers; any other source names a configured server, whose `name` is
/// untrusted text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct McpServerProvenance {
    pub name: String,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub built_in: Option<bool>,
}

/// One call of a `PostToolBatch` input (TS `PostToolBatchToolCall`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PostToolBatchToolCall {
    pub tool_name: String,
    pub tool_input: serde_json::Value,
    pub tool_use_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_response: Option<serde_json::Value>,
}

/// An attachment of a `UserPromptSubmit` prompt.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct UserPromptAttachment {
    /// `"image"` or `"document"`.
    pub r#type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_path: Option<String>,
}

/// In-flight background task, as listed on `Stop` and `SubagentStop` inputs.
///
/// `description` and `command` are capped at 1000 characters; a clipped value
/// ends with an in-string `"… [+N chars]"` marker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct BackgroundTaskSummary {
    pub id: String,
    /// Task-type label (e.g. `"shell"`, `"subagent"`, `"monitor"`,
    /// `"workflow"`). Falls back to the raw discriminant for unknown types.
    pub r#type: String,
    pub status: String,
    pub description: String,
    /// Shell command line. Only present for `shell` tasks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Subagent type name. Only present for `subagent` tasks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_type: Option<String>,
    /// MCP server name. Only present for `monitor` / MCP tasks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    /// MCP tool name. Only present for `monitor` / MCP tasks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    /// Workflow name. Only present for `workflow` tasks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// Session-scoped scheduled wakeup, as listed on `Stop` and `SubagentStop`
/// inputs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SessionCronSummary {
    pub id: String,
    /// Cron expression, e.g. `"0 9 * * 1-5"`.
    pub schedule: String,
    /// `false` for one-shot wakeups; `true` for tasks that re-fire on every
    /// match.
    pub recurring: bool,
    /// Prompt submitted when the cron fires (capped at 1000 characters).
    pub prompt: String,
}

type JsonMap = serde_json::Map<String, serde_json::Value>;

/// Declares a hook input struct: the common [`BaseHookInput`] fields
/// (flattened), the required fields, the optional fields (after `?`), and
/// `extra`, which keeps every key this crate does not model. TS string
/// unions stay `String`, so a new CLI value still decodes.
macro_rules! hook_input {
    ($(
        $(#[$meta:meta])*
        $name:ident {
            $($(#[$fmeta:meta])* $field:ident: $ty:ty),* $(,)?
        } $(? {
            $($(#[$ometa:meta])* $ofield:ident: $oty:ty),* $(,)?
        })?
    )*) => {$(
        $(#[$meta])*
        #[derive(Debug, Clone, Serialize, Deserialize)]
        #[non_exhaustive]
        pub struct $name {
            #[serde(flatten)]
            pub base: BaseHookInput,
            $($(#[$fmeta])* pub $field: $ty,)*
            $($(
                $(#[$ometa])*
                #[serde(default, skip_serializing_if = "Option::is_none")]
                pub $ofield: Option<$oty>,
            )*)?
            /// Keys this crate does not model, kept as sent.
            #[serde(flatten)]
            pub extra: JsonMap,
        }
    )*};
}

hook_input! {
    /// Input for `PreToolUse` (TS `PreToolUseHookInput`).
    PreToolUseHookInput {
        tool_name: String,
        tool_input: JsonMap,
        tool_use_id: String,
    } ? {
        mcp_server: McpServerProvenance,
    }

    /// Input for `PostToolUse` (TS `PostToolUseHookInput`).
    PostToolUseHookInput {
        tool_name: String,
        tool_input: JsonMap,
        tool_response: serde_json::Value,
        tool_use_id: String,
    } ? {
        /// Tool execution time in milliseconds. Excludes permission-prompt
        /// and hook time.
        duration_ms: i64,
        mcp_server: McpServerProvenance,
    }

    /// Input for `PostToolUseFailure` (TS `PostToolUseFailureHookInput`).
    PostToolUseFailureHookInput {
        tool_name: String,
        tool_input: JsonMap,
        tool_use_id: String,
        error: String,
    } ? {
        is_interrupt: bool,
        /// Tool execution time in milliseconds. Excludes permission-prompt
        /// and hook time.
        duration_ms: i64,
        mcp_server: McpServerProvenance,
    }

    /// Input for `PostToolBatch` (TS `PostToolBatchHookInput`).
    PostToolBatchHookInput {
        tool_calls: Vec<PostToolBatchToolCall>,
    }

    /// Input for `Notification` (TS `NotificationHookInput`).
    NotificationHookInput {
        message: String,
        notification_type: String,
    } ? {
        title: String,
    }

    /// Input for `UserPromptSubmit` (TS `UserPromptSubmitHookInput`).
    UserPromptSubmitHookInput {
        prompt: String,
    } ? {
        /// `user`, `sdk`, `system`, `loop_wakeup`, `schedule_wakeup` or
        /// `poll_event`.
        source: String,
        session_title: String,
        attachments: Vec<UserPromptAttachment>,
    }

    /// Input for `UserPromptExpansion` (TS `UserPromptExpansionHookInput`).
    UserPromptExpansionHookInput {
        /// `slash_command` or `mcp_prompt`.
        expansion_type: String,
        command_name: String,
        command_args: String,
        prompt: String,
    } ? {
        command_source: String,
    }

    /// Input for `SessionStart` (TS `SessionStartHookInput`). `agent_type`
    /// and `model` are in `base`.
    SessionStartHookInput {
        /// `startup`, `resume`, `clear`, `compact` or `fork`.
        source: String,
    } ? {
        session_title: String,
        seconds_since_last_response: f64,
        context_tokens: u64,
        prompt_cache_likely_expired: bool,
        estimated_cache_write_usd: f64,
    }

    /// Input for `SessionEnd` (TS `SessionEndHookInput`).
    SessionEndHookInput {
        /// TS `ExitReason`: `clear`, `resume`, `logout`,
        /// `prompt_input_exit` or `other`.
        reason: String,
    }

    /// Input for `Stop` (TS `StopHookInput`).
    StopHookInput {
        stop_hook_active: bool,
    } ? {
        /// Text content of the last assistant message before stopping.
        last_assistant_message: String,
        /// In-flight background work in this session.
        background_tasks: Vec<BackgroundTaskSummary>,
        /// Session-scoped scheduled wakeups that will resume this session
        /// later.
        session_crons: Vec<SessionCronSummary>,
    }

    /// Input for `StopFailure` (TS `StopFailureHookInput`).
    StopFailureHookInput {
        /// TS `SDKAssistantMessageError` (`rate_limit`, `server_error`, ...).
        error: String,
    } ? {
        error_details: String,
        last_assistant_message: String,
    }

    /// Input for `Interrupt` (TS `InterruptHookInput`).
    InterruptHookInput {
        /// `user`, `session` or `system`.
        source: String,
        /// `stop`, `permission_denied`, `rewind` or `other`.
        reason: String,
    } ? {
        /// `terminal` or `client`.
        via: String,
    }

    /// Input for `SubagentStart` (TS `SubagentStartHookInput`). The event's
    /// own `agent_id`/`agent_type` are here, not in `base`.
    SubagentStartHookInput {
        agent_id: String,
        agent_type: String,
    }

    /// Input for `SubagentStop` (TS `SubagentStopHookInput`). The event's
    /// own `agent_id`/`agent_type` are here, not in `base`.
    SubagentStopHookInput {
        stop_hook_active: bool,
        agent_id: String,
        agent_transcript_path: String,
        agent_type: String,
    } ? {
        /// Text content of the subagent's last assistant message before
        /// stopping. If the subagent ended by reporting through a tool, this
        /// is that report instead, as a JSON string for structured output.
        last_assistant_message: String,
        /// In-flight background work, scoped to the parent session.
        background_tasks: Vec<BackgroundTaskSummary>,
        /// Scheduled wakeups, scoped to the parent session.
        session_crons: Vec<SessionCronSummary>,
    }

    /// Input for `PreCompact` (TS `PreCompactHookInput`).
    PreCompactHookInput {
        /// `manual` or `auto`.
        trigger: String,
        custom_instructions: Option<String>,
    }

    /// Input for `PostCompact` (TS `PostCompactHookInput`).
    PostCompactHookInput {
        /// `manual` or `auto`.
        trigger: String,
        compact_summary: String,
    }

    /// Input for `PreModelSwitch` (TS `PreModelSwitchHookInput`).
    PreModelSwitchHookInput {
        from_model: String,
        to_model: String,
        requested_model: Option<String>,
        /// `command`, `picker` or `sdk`.
        source: String,
        context_tokens: u64,
        prompt_cache_warm: bool,
        /// `5m` or `1h`.
        cache_ttl: String,
        estimated_cache_write_usd: f64,
        /// `configured`, `catalog` or `default`.
        pricing: String,
    }

    /// Input for `PostModelSwitch` (TS `PostModelSwitchHookInput`).
    PostModelSwitchHookInput {
        from_model: String,
        to_model: String,
        requested_model: Option<String>,
        /// `command`, `picker`, `sdk`, `auto` or `resume`.
        source: String,
        context_tokens: u64,
        prompt_cache_warm: bool,
        /// `5m` or `1h`.
        cache_ttl: String,
        estimated_cache_write_usd: f64,
        /// `configured`, `catalog` or `default`.
        pricing: String,
    }

    /// Input for `PermissionRequest` (TS `PermissionRequestHookInput`).
    PermissionRequestHookInput {
        tool_name: String,
        tool_input: JsonMap,
    } ? {
        permission_suggestions: Vec<super::PermissionUpdate>,
        mcp_server: McpServerProvenance,
    }

    /// Input for `PermissionDenied` (TS `PermissionDeniedHookInput`).
    PermissionDeniedHookInput {
        tool_name: String,
        tool_input: JsonMap,
        tool_use_id: String,
        reason: String,
    } ? {
        mcp_server: McpServerProvenance,
    }

    /// Input for `Setup` (TS `SetupHookInput`).
    SetupHookInput {
        /// `init` or `maintenance`.
        trigger: String,
    }

    /// Input for `TeammateIdle` (TS `TeammateIdleHookInput`).
    TeammateIdleHookInput {
        teammate_name: String,
        team_name: String,
    }

    /// Input for `TaskCreated` (TS `TaskCreatedHookInput`).
    TaskCreatedHookInput {
        task_id: String,
        task_subject: String,
    } ? {
        task_description: String,
        teammate_name: String,
        team_name: String,
    }

    /// Input for `TaskCompleted` (TS `TaskCompletedHookInput`).
    TaskCompletedHookInput {
        task_id: String,
        task_subject: String,
    } ? {
        task_description: String,
        teammate_name: String,
        team_name: String,
    }

    /// Input for `Elicitation` (TS `ElicitationHookInput`): an MCP server
    /// asks for user input.
    ElicitationHookInput {
        mcp_server_name: String,
        message: String,
    } ? {
        /// `form` or `url`.
        mode: String,
        url: String,
        elicitation_id: String,
        requested_schema: JsonMap,
    }

    /// Input for `ElicitationResult` (TS `ElicitationResultHookInput`).
    ElicitationResultHookInput {
        mcp_server_name: String,
        action: ElicitationAction,
    } ? {
        elicitation_id: String,
        /// `form` or `url`.
        mode: String,
        content: JsonMap,
    }

    /// Input for `ConfigChange` (TS `ConfigChangeHookInput`).
    ConfigChangeHookInput {
        /// `user_settings`, `project_settings`, `local_settings`,
        /// `policy_settings` or `skills`.
        source: String,
    } ? {
        file_path: String,
    }

    /// Input for `WorktreeCreate` (TS `WorktreeCreateHookInput`).
    WorktreeCreateHookInput {
        name: String,
    }

    /// Input for `WorktreeRemove` (TS `WorktreeRemoveHookInput`).
    WorktreeRemoveHookInput {
        worktree_path: String,
    }

    /// Input for `InstructionsLoaded` (TS `InstructionsLoadedHookInput`).
    InstructionsLoadedHookInput {
        file_path: String,
        /// `User`, `Project`, `Local` or `Managed`.
        memory_type: String,
        /// `session_start`, `nested_traversal`, `path_glob_match`, `include`
        /// or `compact`.
        load_reason: String,
    } ? {
        globs: Vec<String>,
        trigger_file_path: String,
        parent_file_path: String,
    }

    /// Input for `CwdChanged` (TS `CwdChangedHookInput`).
    CwdChangedHookInput {
        old_cwd: String,
        new_cwd: String,
    }

    /// Input for `FileChanged` (TS `FileChangedHookInput`).
    FileChangedHookInput {
        file_path: String,
        /// `change`, `add` or `unlink`.
        event: String,
    }

    /// Input for `DirectoryAdded` (TS `DirectoryAddedHookInput`).
    DirectoryAddedHookInput {
        directory: String,
        /// `slash_command` or `register_repo_root`.
        source: String,
    }

    /// Input for `MessageDisplay` (TS `MessageDisplayHookInput`).
    MessageDisplayHookInput {
        turn_id: String,
        message_id: String,
        index: u64,
        r#final: bool,
        delta: String,
    }

    /// Input for `PreSkillShellCommand` (TS `PreSkillShellCommandHookInput`).
    PreSkillShellCommandHookInput {
        tool_name: String,
        /// `{"command": "..."}`.
        tool_input: JsonMap,
        tool_use_id: String,
        command_name: String,
        /// `user`, `claude` or `other`.
        invoked_by: String,
    } ? {
        command_source: String,
    }
}

// ---------------------------------------------------------------------------
// Hook-specific outputs.
//
// Each `*HookSpecificOutput` struct carries the event-specific fields. The
// CLI routes a `hookSpecificOutput` by its `hookEventName` key, which the
// [`HookSpecificOutput`] enum adds as its serde tag: wrap a struct in the enum
// (every struct converts with `.into()`) before sending it.
// ---------------------------------------------------------------------------

/// `permissionDecision` values for `PreToolUse` hook output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum HookPermissionDecision {
    Allow,
    Deny,
    Ask,
    Defer,
}

/// `action` values for `Elicitation` / `ElicitationResult` hook output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum ElicitationAction {
    Accept,
    Decline,
    Cancel,
}

/// Hook-specific output for `PreToolUse` events.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct PreToolUseHookSpecificOutput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_decision: Option<HookPermissionDecision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_decision_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_input: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_context: Option<String>,
}

/// Hook-specific output for `PostToolUse` events.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct PostToolUseHookSpecificOutput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_context: Option<String>,
    /// Context for the auto-mode classifier about this tool result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub classifier_context: Option<String>,
    /// Replaces the tool output before it is sent to the model. For built-in
    /// tools the value must match the tool's output schema.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_tool_output: Option<serde_json::Value>,
    /// Replaces the output for MCP tools only. Prefer `updated_tool_output`.
    #[serde(
        rename = "updatedMCPToolOutput",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub updated_mcp_tool_output: Option<serde_json::Value>,
}

/// Hook-specific output for `PostToolUseFailure` events.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct PostToolUseFailureHookSpecificOutput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_context: Option<String>,
}

/// Hook-specific output for `UserPromptSubmit` events.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct UserPromptSubmitHookSpecificOutput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_context: Option<String>,
    /// Sets the session title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_title: Option<String>,
    /// When `decision` is `"block"`, omit the original prompt from the block
    /// message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suppress_original_prompt: Option<bool>,
}

/// Hook-specific output for `UserPromptExpansion` events.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct UserPromptExpansionHookSpecificOutput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_context: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suppress_original_prompt: Option<bool>,
}

/// Hook-specific output for `SessionStart` events.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct SessionStartHookSpecificOutput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_context: Option<String>,
    /// Used as the first user message of the session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_user_message: Option<String>,
    /// Sets the session title. Ignored when the session starts from `clear`
    /// or `compact`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_title: Option<String>,
    /// Absolute paths to watch for `FileChanged` events during this session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch_paths: Option<Vec<String>>,
    /// Re-scan skill and command directories after `SessionStart` hooks
    /// complete.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reload_skills: Option<bool>,
}

/// Hook-specific output for `Notification` events.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct NotificationHookSpecificOutput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_context: Option<String>,
}

/// Hook-specific output for `SubagentStart` events.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct SubagentStartHookSpecificOutput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_context: Option<String>,
}

/// Hook-specific output for `PermissionRequest` events.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct PermissionRequestHookSpecificOutput {
    pub decision: PermissionRequestDecision,
}

impl PermissionRequestHookSpecificOutput {
    pub fn new(decision: PermissionRequestDecision) -> Self {
        Self { decision }
    }
}

/// The `decision` of a [`PermissionRequestHookSpecificOutput`], tagged by
/// `behavior`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "behavior", rename_all = "lowercase")]
#[non_exhaustive]
pub enum PermissionRequestDecision {
    #[serde(rename_all = "camelCase")]
    #[non_exhaustive]
    Allow {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        updated_input: Option<serde_json::Map<String, serde_json::Value>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        updated_permissions: Option<Vec<super::PermissionUpdate>>,
    },
    #[non_exhaustive]
    Deny {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        interrupt: Option<bool>,
    },
}

impl PermissionRequestDecision {
    pub fn allow() -> Self {
        Self::Allow {
            updated_input: None,
            updated_permissions: None,
        }
    }

    pub fn deny() -> Self {
        Self::Deny {
            message: None,
            interrupt: None,
        }
    }
}

/// Hook-specific output for `Setup` events.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct SetupHookSpecificOutput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_context: Option<String>,
}

/// Hook-specific output for `PreSkillShellCommand` events.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct PreSkillShellCommandHookSpecificOutput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_decision: Option<HookPermissionDecision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_decision_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_input: Option<serde_json::Map<String, serde_json::Value>>,
}

/// Hook-specific output for `PostToolBatch` events.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct PostToolBatchHookSpecificOutput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_context: Option<String>,
}

/// Hook-specific output for `Stop` events. `additional_context` is non-error
/// feedback delivered to the model; the conversation continues.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct StopHookSpecificOutput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_context: Option<String>,
}

/// Hook-specific output for `SubagentStop` events. `additional_context` is
/// non-error feedback delivered to the subagent; the subagent continues.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct SubagentStopHookSpecificOutput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_context: Option<String>,
}

/// Hook-specific output for `PermissionDenied` events.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct PermissionDeniedHookSpecificOutput {
    /// Tell the model it may retry the denied tool call. Ignored for denials
    /// without a classifier verdict.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<bool>,
}

/// Hook-specific output for `PreModelSwitch` events.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct PreModelSwitchHookSpecificOutput {
    /// `allow` proceeds, `deny` cancels the switch. `ask` is treated as a
    /// refusal outside an interactive session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_decision: Option<PermissionBehavior>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_decision_reason: Option<String>,
}

/// Hook-specific output for `PostModelSwitch` events.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct PostModelSwitchHookSpecificOutput {
    /// Reaches the model with the next request the new model serves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_context: Option<String>,
}

/// Hook-specific output for `Elicitation` events: accept or decline an MCP
/// elicitation request programmatically.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct ElicitationHookSpecificOutput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<ElicitationAction>,
    /// Form field values to submit. Only used when `action` is `accept`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<serde_json::Map<String, serde_json::Value>>,
}

/// Hook-specific output for `ElicitationResult` events: override the action
/// or content before the response is sent to the MCP server.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct ElicitationResultHookSpecificOutput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<ElicitationAction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<serde_json::Map<String, serde_json::Value>>,
}

/// Hook-specific output for `CwdChanged` events.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct CwdChangedHookSpecificOutput {
    /// Absolute paths to watch for `FileChanged` events. Replaces the current
    /// dynamic watch list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch_paths: Option<Vec<String>>,
}

/// Hook-specific output for `FileChanged` events.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct FileChangedHookSpecificOutput {
    /// Absolute paths to watch for `FileChanged` events. Replaces the current
    /// dynamic watch list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch_paths: Option<Vec<String>>,
}

/// Hook-specific output for `WorktreeCreate` events.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct WorktreeCreateHookSpecificOutput {
    /// Absolute path to the created worktree directory.
    pub worktree_path: String,
}

/// Hook-specific output for `MessageDisplay` events. Display-only: replaces
/// the text on screen without changing the stored message or what the model
/// sees.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct MessageDisplayHookSpecificOutput {
    /// Text displayed in place of the delta. Omit it to display the original.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_content: Option<String>,
}

macro_rules! hook_specific_output_enum {
    ($($variant:ident($ty:ident)),* $(,)?) => {
        /// Event-specific hook output, discriminated by `hookEventName`.
        ///
        /// TS `hookSpecificOutput` union. Serializing
        /// a variant emits `{"hookEventName": "<Variant>", ...fields}`.
        #[derive(Debug, Clone, Serialize, Deserialize)]
        #[serde(tag = "hookEventName")]
        #[non_exhaustive]
        pub enum HookSpecificOutput {
            $($variant($ty),)*
        }

        impl HookSpecificOutput {
            /// The `hookEventName` this output is routed by.
            pub fn hook_event_name(&self) -> &'static str {
                match self {
                    $(HookSpecificOutput::$variant(_) => stringify!($variant),)*
                }
            }
        }

        $(
            impl From<$ty> for HookSpecificOutput {
                fn from(output: $ty) -> Self {
                    HookSpecificOutput::$variant(output)
                }
            }
        )*
    };
}

hook_specific_output_enum! {
    PreToolUse(PreToolUseHookSpecificOutput),
    PostToolUse(PostToolUseHookSpecificOutput),
    PostToolUseFailure(PostToolUseFailureHookSpecificOutput),
    UserPromptSubmit(UserPromptSubmitHookSpecificOutput),
    SessionStart(SessionStartHookSpecificOutput),
    Notification(NotificationHookSpecificOutput),
    SubagentStart(SubagentStartHookSpecificOutput),
    PermissionRequest(PermissionRequestHookSpecificOutput),
    UserPromptExpansion(UserPromptExpansionHookSpecificOutput),
    PostToolBatch(PostToolBatchHookSpecificOutput),
    Stop(StopHookSpecificOutput),
    SubagentStop(SubagentStopHookSpecificOutput),
    PermissionDenied(PermissionDeniedHookSpecificOutput),
    PreModelSwitch(PreModelSwitchHookSpecificOutput),
    PostModelSwitch(PostModelSwitchHookSpecificOutput),
    Elicitation(ElicitationHookSpecificOutput),
    ElicitationResult(ElicitationResultHookSpecificOutput),
    CwdChanged(CwdChangedHookSpecificOutput),
    FileChanged(FileChangedHookSpecificOutput),
    WorktreeCreate(WorktreeCreateHookSpecificOutput),
    MessageDisplay(MessageDisplayHookSpecificOutput),
    Setup(SetupHookSpecificOutput),
    PreSkillShellCommand(PreSkillShellCommandHookSpecificOutput),
}

// ---------------------------------------------------------------------------
// Hook JSON output (the value a hook callback returns).
// ---------------------------------------------------------------------------

/// `decision` values for [`SyncHookJSONOutput`] (`"approve"` is deprecated
/// for `PreToolUse`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum HookDecision {
    Approve,
    Block,
}

/// Async hook output that defers hook execution.
///
/// Serializes `async_` as the CLI's `async` key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct AsyncHookJSONOutput {
    /// Must be `true` to defer hook execution (wire key `async`).
    #[serde(rename = "async")]
    pub async_: bool,
    /// Optional timeout in milliseconds for the async operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub async_timeout: Option<u64>,
}

impl Default for AsyncHookJSONOutput {
    fn default() -> Self {
        Self {
            async_: true,
            async_timeout: None,
        }
    }
}

/// Synchronous hook output with control and decision fields.
///
/// Serializes `continue_` as the CLI's `continue` key.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct SyncHookJSONOutput {
    /// Whether Claude should proceed after hook execution (CLI default: true).
    #[serde(rename = "continue", default, skip_serializing_if = "Option::is_none")]
    pub continue_: Option<bool>,
    /// Hide stdout from transcript mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suppress_output: Option<bool>,
    /// Message shown when `continue` is false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<HookDecision>,
    /// Warning message displayed to the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_message: Option<String>,
    /// Terminal escape sequence for Claude Code to emit (notification and
    /// title OSCs 0, 1, 2, 9, 99, 777 and BEL; anything else is dropped).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_sequence: Option<String>,
    /// Feedback message for Claude about the decision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Event-specific controls.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hook_specific_output: Option<HookSpecificOutput>,
}

/// Typed hook callback output: [`AsyncHookJSONOutput`] or
/// [`SyncHookJSONOutput`]. Hook callbacks return `serde_json::Value`; convert
/// with `.into()` (or [`HookJSONOutput::to_value`]).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
#[allow(clippy::large_enum_variant)]
#[non_exhaustive]
pub enum HookJSONOutput {
    Async(AsyncHookJSONOutput),
    Sync(SyncHookJSONOutput),
}

impl HookJSONOutput {
    /// The CLI wire form of this output.
    pub fn to_value(&self) -> serde_json::Value {
        // Serialization of these plain data types cannot fail.
        serde_json::to_value(self).unwrap_or_else(|_| serde_json::json!({}))
    }
}

impl From<AsyncHookJSONOutput> for HookJSONOutput {
    fn from(output: AsyncHookJSONOutput) -> Self {
        HookJSONOutput::Async(output)
    }
}

impl From<SyncHookJSONOutput> for HookJSONOutput {
    fn from(output: SyncHookJSONOutput) -> Self {
        HookJSONOutput::Sync(output)
    }
}

impl From<HookJSONOutput> for serde_json::Value {
    fn from(output: HookJSONOutput) -> Self {
        output.to_value()
    }
}

impl From<SyncHookJSONOutput> for serde_json::Value {
    fn from(output: SyncHookJSONOutput) -> Self {
        HookJSONOutput::Sync(output).to_value()
    }
}

impl From<AsyncHookJSONOutput> for serde_json::Value {
    fn from(output: AsyncHookJSONOutput) -> Self {
        HookJSONOutput::Async(output).to_value()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noop() -> HookCallback {
        HookCallback::new(|_, _, _| async { Ok(serde_json::json!({})) })
    }

    #[test]
    fn matcher_wire_config_initialize_shape() {
        let bare = HookMatcher::new(noop());
        assert_eq!(
            hook_matcher_wire_config(&bare, vec!["hook_0".into()]),
            serde_json::json!({"hookCallbackIds": ["hook_0"]})
        );

        let full = HookMatcher::new(noop())
            .matcher("Bash")
            .timeout(5.0)
            .on_failure(HookOnFailure::Block);
        assert_eq!(
            hook_matcher_wire_config(&full, vec!["hook_1".into()]),
            serde_json::json!({
                "matcher": "Bash",
                "hookCallbackIds": ["hook_1"],
                "timeout": 5.0,
                "onFailure": "block"
            })
        );

        let cont = HookMatcher::new(noop()).on_failure("continue");
        assert_eq!(
            hook_matcher_wire_config(&cont, vec![])["onFailure"],
            serde_json::json!("continue")
        );
    }

    #[test]
    fn blocks_on_failure_treats_unknown_values_as_block() {
        let mut hooks = HookMap::new();
        hooks.insert("PreToolUse".into(), vec![HookMatcher::new(noop())]);
        assert!(!hooks_block_on_failure(&hooks));
        hooks.insert(
            "Stop".into(),
            vec![HookMatcher::new(noop()).on_failure("continue")],
        );
        assert!(!hooks_block_on_failure(&hooks));
        hooks.insert(
            "PostToolUse".into(),
            vec![HookMatcher::new(noop()).on_failure("weird")],
        );
        assert!(hooks_block_on_failure(&hooks));
    }

    #[test]
    fn initialize_guard_semantics() {
        // Nothing to guard.
        assert!(
            check_initialize_response_hook_on_failure(false, true, &serde_json::json!({})).is_ok()
        );

        let err = check_initialize_response_hook_on_failure(true, true, &serde_json::json!({}))
            .unwrap_err()
            .to_string();
        assert!(err.contains("does not honor onFailure"), "{err}");

        let err = check_initialize_response_hook_on_failure(
            true,
            true,
            &serde_json::json!({"hook_on_failure_supported": false}),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("does not honor onFailure"), "{err}");

        let err = check_initialize_response_hook_on_failure(
            true,
            true,
            &serde_json::json!({"hook_on_failure_supported": true, "hooks_applied": false}),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("already running"), "{err}");
        // Not on a re-sent initialize.
        assert!(check_initialize_response_hook_on_failure(
            true,
            false,
            &serde_json::json!({"hook_on_failure_supported": true, "hooks_applied": false}),
        )
        .is_ok());

        // Missing hooks_applied passes (strict `is False` check).
        assert!(check_initialize_response_hook_on_failure(
            true,
            true,
            &serde_json::json!({"hook_on_failure_supported": true})
        )
        .is_ok());
        assert!(check_initialize_response_hook_on_failure(
            true,
            true,
            &serde_json::json!({"hook_on_failure_supported": true, "hooks_applied": null})
        )
        .is_ok());
    }
}
