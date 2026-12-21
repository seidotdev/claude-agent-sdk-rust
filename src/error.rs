use thiserror::Error;

type JsonMap = serde_json::Map<String, serde_json::Value>;

/// Base error type for SDK-specific failures.
///
/// `Display` of every variant is the bare message, as TS's `Error.message`,
/// with no category prefix.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ClaudeSDKError {
    #[error(transparent)]
    CLIConnection(#[from] CLIConnectionError),

    /// The CLI could not be found. Upstream `CLINotFoundError` subclasses
    /// `CLIConnectionError`; see [`ClaudeSDKError::is_connection_error`].
    #[error(transparent)]
    CLINotFound(CLINotFoundError),

    #[error(transparent)]
    Process(#[from] ProcessError),

    /// The CLI exited after reporting a terminal error result. Upstream
    /// `ResultError` subclasses `ProcessError`; see
    /// [`ClaudeSDKError::is_process_error`].
    #[error(transparent)]
    Result(Box<ResultError>),

    #[error(transparent)]
    CLIJSONDecode(#[from] CLIJSONDecodeError),

    #[error(transparent)]
    MessageParse(#[from] MessageParseError),

    #[error(transparent)]
    IO(#[from] std::io::Error),

    #[error(transparent)]
    Serialization(#[from] serde_json::Error),

    #[error("{0}")]
    Session(String),

    #[error("{0}")]
    MCP(String),

    /// A control request the SDK sent failed: the CLI answered with a
    /// `subtype` other than `"success"`. `Display` is `message` alone,
    /// the CLI's `error` text (TS `Error(h.error)`). `error_code` and
    /// `refusal_cause` are the CLI's `error_code` and `refusal_cause` (TS
    /// `errorCode`, `refusalCause`), such as `reload_plugins_busy`, kept only
    /// when they match TS `cU` (`^[a-z][a-z0-9_]{0,63}$`). `metadata` of a
    /// request the SDK sent has `error_class` `"control_request_failed"` and
    /// `telemetry_message` `"Claude Code control request failed ({subtype})"`.
    #[error("{message}")]
    #[non_exhaustive]
    ControlRequest {
        subtype: String,
        message: String,
        error_code: Option<String>,
        refusal_cause: Option<String>,
        metadata: Option<Box<ErrorMetadata>>,
    },

    /// TS `TelemetrySafeError` (class `Ee`): an error TS throws with a
    /// fixed `telemetry_message` that holds no user data, such as an
    /// invalid session id given to `fork_session`. `Display` is `message`.
    #[error("{message}")]
    #[non_exhaustive]
    TelemetrySafe {
        message: String,
        telemetry_message: String,
    },

    /// A JS `TypeError` TS throws (a result's malformed `errors`, a
    /// control item in a prompt stream). `resume_failed` and
    /// `session_stopped` are TS's `resumeFailed` and `sessionStopped`, which
    /// `setError` puts on the error that ends a session after a `result`
    /// with `resume_failed: true` or `session_stopped: true`.
    #[error("{message}")]
    #[non_exhaustive]
    TypeError {
        message: String,
        resume_failed: bool,
        session_stopped: bool,
    },

    #[error("{0}")]
    Other(String),
}

impl ClaudeSDKError {
    pub fn control_request(subtype: impl Into<String>, message: impl Into<String>) -> Self {
        Self::ControlRequest {
            subtype: subtype.into(),
            message: message.into(),
            error_code: None,
            refusal_cause: None,
            metadata: None,
        }
    }
}

impl From<ResultError> for ClaudeSDKError {
    fn from(err: ResultError) -> Self {
        ClaudeSDKError::Result(Box::new(err))
    }
}

impl From<CLINotFoundError> for ClaudeSDKError {
    fn from(err: CLINotFoundError) -> Self {
        ClaudeSDKError::CLINotFound(err)
    }
}

impl ClaudeSDKError {
    /// `true` for connection errors, `CLINotFoundError` included.
    pub fn is_connection_error(&self) -> bool {
        matches!(
            self,
            ClaudeSDKError::CLIConnection(_) | ClaudeSDKError::CLINotFound(_)
        )
    }

    /// `true` for process errors, `ResultError` included, so one check
    /// catches both.
    pub fn is_process_error(&self) -> bool {
        matches!(self, ClaudeSDKError::Process(_) | ClaudeSDKError::Result(_))
    }

    /// TS `resumeFailed` of the error that ended a session: carried by
    /// process, result and `TypeError` errors.
    pub fn resume_failed(&self) -> bool {
        match self {
            ClaudeSDKError::Process(err) => err.resume_failed,
            ClaudeSDKError::Result(err) => err.resume_failed,
            ClaudeSDKError::TypeError { resume_failed, .. } => *resume_failed,
            _ => false,
        }
    }

    /// TS `sessionStopped` of the error that ended a session: the last
    /// `result` before it carried `session_stopped: true`. Carried by
    /// process, result and `TypeError` errors.
    pub fn session_stopped(&self) -> bool {
        match self {
            ClaudeSDKError::Process(err) => err.session_stopped,
            ClaudeSDKError::Result(err) => err.session_stopped,
            ClaudeSDKError::TypeError {
                session_stopped, ..
            } => *session_stopped,
            _ => false,
        }
    }

    /// TS `TypeError(message)`.
    pub(crate) fn type_error(message: impl Into<String>) -> Self {
        ClaudeSDKError::TypeError {
            message: message.into(),
            resume_failed: false,
            session_stopped: false,
        }
    }

    /// The CLI exit code carried by a process or result error.
    pub fn exit_code(&self) -> Option<i32> {
        match self {
            ClaudeSDKError::Process(err) => err.exit_code,
            ClaudeSDKError::Result(err) => err.exit_code,
            _ => None,
        }
    }

    /// The CLI's `error_code` of a failed control request (TS `errorCode`),
    /// or TS `code`: Node's code of a failed CLI spawn (`ENOENT`, ...),
    /// `"SESSION_NOT_FOUND"` for the `IO(NotFound)` that rename, tag,
    /// archive, unarchive and delete return for a missing session, and
    /// `"ENOTEMPTY"` for a session folder delete could not empty.
    pub fn error_code(&self) -> Option<&str> {
        match self {
            ClaudeSDKError::ControlRequest { error_code, .. } => error_code.as_deref(),
            ClaudeSDKError::IO(err) => ts_io_error(err).and_then(|e| e.code),
            _ => self.metadata()?.error_code.as_deref(),
        }
    }

    /// The TS runtime fields of the error kinds that carry an
    /// [`ErrorMetadata`].
    fn metadata(&self) -> Option<&ErrorMetadata> {
        match self {
            ClaudeSDKError::CLIConnection(err) => err.metadata.as_deref(),
            ClaudeSDKError::CLINotFound(err) => err.metadata.as_deref(),
            ClaudeSDKError::Process(err) => err.metadata.as_deref(),
            ClaudeSDKError::Result(err) => err.metadata.as_deref(),
            ClaudeSDKError::ControlRequest { metadata, .. } => metadata.as_deref(),
            _ => None,
        }
    }

    /// TS `telemetryMessage`: the error's text without user data, where TS
    /// sets one: a failed spawn or exit of the CLI, an error result, a
    /// failed control request, an initialize timeout, a CLI too old for MCP
    /// servers over stdin, [`ClaudeSDKError::TelemetrySafe`], and a few
    /// session `IO` errors.
    pub fn telemetry_message(&self) -> Option<&str> {
        match self {
            ClaudeSDKError::TelemetrySafe {
                telemetry_message, ..
            } => Some(telemetry_message),
            ClaudeSDKError::IO(err) => ts_io_error(err).and_then(|e| e.telemetry_message),
            _ => self.metadata()?.telemetry_message.as_deref(),
        }
    }

    /// TS `errorClass`: `executable_not_found`, `executable_launch_failed`,
    /// `spawn_failed`, `process_exited_nonzero`, `process_killed_by_signal`,
    /// `error_result`, `control_request_failed` or `initialize_timeout`.
    pub fn error_class(&self) -> Option<&str> {
        self.metadata()?.error_class.as_deref()
    }

    /// TS `startupMark` of an `initialize_timeout` from `alpha::startup` or
    /// `alpha::prewarm`: the last start-up stage the CLI reported, or
    /// `"none"`.
    pub fn startup_mark(&self) -> Option<&str> {
        self.metadata()?.startup_mark.as_deref()
    }

    /// TS `startupMarkAgeMs`: how long before the timeout that stage was
    /// reported; `None` when none was.
    pub fn startup_mark_age_ms(&self) -> Option<u64> {
        self.metadata()?.startup_mark_age_ms
    }

    /// TS `startupHooksOpen` of an `initialize_timeout`: the SessionStart
    /// and Setup hooks still running.
    pub fn startup_hooks_open(&self) -> Option<usize> {
        self.metadata()?.startup_hooks_open
    }

    /// TS `new Ee(message, telemetryMessage)`.
    pub(crate) fn telemetry_safe(message: impl Into<String>, telemetry_message: &str) -> Self {
        ClaudeSDKError::TelemetrySafe {
            message: message.into(),
            telemetry_message: telemetry_message.to_string(),
        }
    }

    /// An `IO` error with the TS `code` and `telemetryMessage` TS sets on it.
    pub(crate) fn ts_io(
        kind: std::io::ErrorKind,
        message: String,
        code: Option<&'static str>,
        telemetry_message: Option<&'static str>,
    ) -> Self {
        ClaudeSDKError::IO(std::io::Error::new(
            kind,
            TsIoError {
                message,
                code,
                telemetry_message,
            },
        ))
    }

    /// The [`ResultError`] when this is one.
    pub fn as_result_error(&self) -> Option<&ResultError> {
        match self {
            ClaudeSDKError::Result(err) => Some(err.as_ref()),
            _ => None,
        }
    }
}

/// Inner error of an `IO` error TS decorates (a missing session, a folder
/// delete could not empty): what [`ClaudeSDKError::error_code`] and
/// [`ClaudeSDKError::telemetry_message`] read.
#[derive(Debug, Error)]
#[error("{message}")]
pub(crate) struct TsIoError {
    message: String,
    code: Option<&'static str>,
    telemetry_message: Option<&'static str>,
}

fn ts_io_error(err: &std::io::Error) -> Option<&TsIoError> {
    err.get_ref()?.downcast_ref()
}

/// The fields TS sets on an error at runtime (TS `_n`), which the
/// [`ClaudeSDKError`] accessors read. Boxed in each error, so a `Result`
/// stays small.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ErrorMetadata {
    /// TS `telemetryMessage`: the error's text without user data.
    pub telemetry_message: Option<String>,
    /// TS `errorClass`.
    pub error_class: Option<String>,
    /// TS `code`: Node's code of a failed CLI spawn (`ENOENT`, ...). On a
    /// claim error, also the `errorCode` of the control request that
    /// refused the claim.
    pub error_code: Option<String>,
    /// TS `startupMark` of an `initialize_timeout`: the last `startup_mark`
    /// a `keep_alive` frame carried, or `"none"`.
    pub startup_mark: Option<String>,
    /// TS `startupMarkAgeMs`: milliseconds from that frame to the timeout;
    /// `None` without one.
    pub startup_mark_age_ms: Option<u64>,
    /// TS `startupHooksOpen`: SessionStart/Setup hooks still running at an
    /// `initialize_timeout`.
    pub startup_hooks_open: Option<usize>,
}

impl ErrorMetadata {
    /// TS `_n(error, {telemetryMessage, errorClass})`.
    pub(crate) fn new(telemetry_message: impl Into<String>, error_class: &str) -> Self {
        Self {
            telemetry_message: Some(telemetry_message.into()),
            error_class: Some(error_class.to_string()),
            ..Self::default()
        }
    }

    /// As an error's `metadata` field.
    pub(crate) fn boxed(self) -> Option<Box<Self>> {
        Some(Box::new(self))
    }
}

/// Reports failures when the SDK cannot connect to the CLI.
///
/// `metadata` is set where TS sets its fields: a CLI that could not be
/// started (`executable_launch_failed`, `spawn_failed`), a CLI too old for
/// MCP servers over stdin, and an `initialize_timeout` of `alpha::startup` /
/// `alpha::prewarm`.
#[derive(Debug, Clone, Default, Error)]
#[error("{message}")]
#[non_exhaustive]
pub struct CLIConnectionError {
    pub message: String,
    pub metadata: Option<Box<ErrorMetadata>>,
}

impl CLIConnectionError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            ..Self::default()
        }
    }
}

/// Reports that the Claude CLI could not be located.
///
/// Formats as `"{message}: {cli_path}"` when a path is set, else `"{message}"`.
/// `metadata` is set for a CLI path the spawn did not find (TS `errorClass`
/// `executable_not_found`).
#[derive(Debug, Clone, Error)]
#[non_exhaustive]
pub struct CLINotFoundError {
    pub message: String,
    pub cli_path: Option<String>,
    pub metadata: Option<Box<ErrorMetadata>>,
}

impl std::fmt::Display for CLINotFoundError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.cli_path {
            Some(path) => write!(f, "{}: {}", self.message, path),
            None => f.write_str(&self.message),
        }
    }
}

impl Default for CLINotFoundError {
    fn default() -> Self {
        Self {
            message: "Claude Code not found".to_string(),
            cli_path: None,
            metadata: None,
        }
    }
}

impl CLINotFoundError {
    /// Build an error with a message and CLI path; an empty path is treated as
    /// absent.
    pub fn new(message: impl Into<String>, cli_path: impl Into<String>) -> Self {
        let cli_path = cli_path.into();
        Self {
            message: message.into(),
            cli_path: (!cli_path.is_empty()).then_some(cli_path),
            ..Self::default()
        }
    }

    /// Build an error with a message and no CLI path.
    pub fn without_path(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            ..Self::default()
        }
    }
}

/// The CLI exited with a non-zero code or was killed by a signal (TS
/// `getProcessExitError`). `Display` is the message, which already ends with
/// the stderr tail when there is one; `exit_code` is `None` for a signal.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ProcessError {
    pub message: String,
    /// TS `exitCode`.
    pub exit_code: Option<i32>,
    /// The tail of the CLI's stderr the message shows (redacted, at most
    /// 2048 UTF-16 code units), or empty (TS `stderrTail`).
    pub stderr: String,
    /// The signal that ended the CLI (TS `signal`): its name when it matches
    /// `^SIG[A-Z0-9]{1,8}$`, else `"unknown"`; `None` for an exit code.
    pub signal: Option<String>,
    /// TS `resumeFailed`: the last `result` before the failure carried
    /// `resume_failed: true`.
    pub resume_failed: bool,
    /// TS `sessionStopped`: the last `result` before the failure carried
    /// `session_stopped: true`.
    pub session_stopped: bool,
    /// For the CLI's exit: `telemetry_message` `"Claude Code process exited
    /// with code {n}"` (`error_class` `process_exited_nonzero`) or `"Claude
    /// Code process terminated by signal {signal}"`
    /// (`process_killed_by_signal`).
    pub metadata: Option<Box<ErrorMetadata>>,
}

impl std::fmt::Display for ProcessError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ProcessError {}

impl ProcessError {
    pub fn new(
        message: impl Into<String>,
        exit_code: Option<i32>,
        stderr: impl Into<String>,
    ) -> Self {
        Self {
            message: message.into(),
            exit_code,
            stderr: stderr.into(),
            signal: None,
            resume_failed: false,
            session_stopped: false,
            metadata: None,
        }
    }
}

/// Normalize the `errors` field of a `result` frame to clean strings:
/// a bare string becomes `[s]`, a
/// non-list becomes `[]`, non-string and blank entries are dropped, the rest
/// are trimmed.
pub(crate) fn normalize_result_errors(raw: Option<&serde_json::Value>) -> Vec<String> {
    match raw {
        Some(serde_json::Value::String(error)) => {
            let trimmed = error.trim();
            if trimmed.is_empty() {
                Vec::new()
            } else {
                vec![trimmed.to_string()]
            }
        }
        Some(serde_json::Value::Array(items)) => items
            .iter()
            .filter_map(|item| item.as_str())
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(ToString::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

/// Pick a text for a `result` frame with `is_error` that always has one:
/// normalized `errors` joined with `"; "`, then the trimmed `result`, then a
/// non-`"success"` `subtype`, then `"API error (HTTP {status})"`, else
/// `"unknown error"`. Only for the Rust-only `StreamEvent::Error` of
/// `client_stream`; [`ResultError`] uses TS's text.
pub(crate) fn error_result_text(data: &JsonMap) -> String {
    let errors = normalize_result_errors(data.get("errors"));
    if !errors.is_empty() {
        return errors.join("; ");
    }
    if let Some(result) = data.get("result").and_then(|value| value.as_str()) {
        let result = result.trim();
        if !result.is_empty() {
            return result.to_string();
        }
    }
    if let Some(subtype) = data.get("subtype").and_then(|value| value.as_str()) {
        if !subtype.is_empty() && subtype != "success" {
            return subtype.to_string();
        }
    }
    match data.get("api_error_status") {
        None | Some(serde_json::Value::Null) => "unknown error".to_string(),
        Some(serde_json::Value::String(status)) => format!("API error (HTTP {status})"),
        Some(status) => format!("API error (HTTP {status})"),
    }
}

/// TS `ph.readMessages`' text of a `result` frame, or `None` where TS
/// records no error result: only a truthy `is_error` has one; a `"success"`
/// result without an `errors` key gives a truthy `result` as `String(result)`,
/// any other the JS-trimmed, non-empty `errors` joined with `"; "` when that
/// is not empty. `Err` is the `TypeError` message V8 gives TS's
/// `(e.errors ?? []).map((n) => n.trim())` for an `errors` that is not an
/// array of strings (`null` counts as `[]`).
pub(crate) fn ts_error_result_text(data: &JsonMap) -> std::result::Result<Option<String>, String> {
    use crate::sessions::js::{to_string, truthy};
    if !truthy(data.get("is_error")) {
        return Ok(None);
    }
    if data.get("subtype").and_then(|v| v.as_str()) == Some("success")
        && !data.contains_key("errors")
    {
        let result = data.get("result");
        return Ok(truthy(result).then(|| to_string(result)));
    }
    let items = match data.get("errors") {
        None | Some(serde_json::Value::Null) => &Vec::new(),
        Some(serde_json::Value::Array(items)) => items,
        Some(_) => return Err("(e.errors ?? []).map is not a function".to_string()),
    };
    let mut trimmed = Vec::with_capacity(items.len());
    for item in items {
        match item {
            serde_json::Value::String(text) => trimmed.push(crate::sessions::prompt::js_trim(text)),
            serde_json::Value::Null => {
                return Err("Cannot read properties of null (reading 'trim')".to_string())
            }
            _ => return Err("n.trim is not a function".to_string()),
        }
    }
    let text = trimmed
        .into_iter()
        .filter(|item| !item.is_empty())
        .collect::<Vec<_>>()
        .join("; ");
    Ok((!text.is_empty()).then_some(text))
}

/// TS `cU`: a CLI code (`error_code`, `refusal_cause`) is kept only when it
/// is a string matching `^[a-z][a-z0-9_]{0,63}$`.
pub(crate) fn cli_code(value: Option<&serde_json::Value>) -> Option<String> {
    let text = value?.as_str()?;
    let mut chars = text.chars();
    (chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && text.len() <= 64
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'))
    .then(|| text.to_string())
}

/// Raised when the CLI exits after reporting a terminal error result.
///
/// The CLI ends a failed run by emitting a `result` message with
/// `is_error: true` and then exiting non-zero. As TS `ph.readMessages`, the
/// error that ends the reader is replaced by this one, with message
/// `"Claude Code returned an error result: {text}"` and the result's
/// payload, so callers can branch on *why* the run failed (e.g.
/// `terminal_reason == Some("api_error")`, `subtype == Some("error_max_turns")`).
///
/// Use [`ClaudeSDKError::is_process_error`] / [`ClaudeSDKError::exit_code`]
/// to handle it with [`ProcessError`]. `Display` is the message alone, as
/// TS; stderr is not carried over.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ResultError {
    pub message: String,
    /// The raw `result` message payload as emitted by the CLI.
    pub data: JsonMap,
    /// The result subtype (`"error_max_turns"`, `"error_during_execution"`,
    /// ... or `"success"` when the last turn was an API error).
    pub subtype: Option<String>,
    /// Error strings reported by the CLI (normalized; may be empty).
    pub errors: Vec<String>,
    /// The result text, if any (for API failures the `"API Error: ..."` prose).
    pub result: Option<String>,
    /// HTTP status of the failing API call, if any.
    pub api_error_status: Option<i64>,
    /// Why the run ended (e.g. `"api_error"`, `"max_turns"`), if reported.
    pub terminal_reason: Option<String>,
    /// Session the result belongs to, if reported.
    pub session_id: Option<String>,
    /// Exit code of the CLI process, when the replaced error had one.
    pub exit_code: Option<i32>,
    /// TS `apiError`: the result's `api_error`, on a `"success"` result only.
    pub api_error: Option<serde_json::Value>,
    /// TS `apiErrorCode`: the result's `api_error_code`, on a `"success"`
    /// result only.
    pub api_error_code: Option<serde_json::Value>,
    /// TS `startupFailureReason`: the last result's `startup_failure_reason`
    /// when it is a string and the result is an error.
    pub startup_failure_reason: Option<String>,
    /// TS `startupFailureLabelLength`: the last result's
    /// `startup_failure_label_length`, as sent.
    pub startup_failure_label_length: Option<serde_json::Value>,
    /// TS `resumeFailed`: the last result carried `resume_failed: true`.
    pub resume_failed: bool,
    /// TS `sessionStopped`: the last result carried `session_stopped: true`.
    pub session_stopped: bool,
    /// `telemetry_message` `"Claude Code returned an error result"` and
    /// `error_class` `"error_result"` when it ended a session.
    pub metadata: Option<Box<ErrorMetadata>>,
}

impl std::fmt::Display for ResultError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ResultError {}

impl ResultError {
    /// Build a result error from a message and a raw `result` payload, reading
    /// each typed attribute only when it has the expected JSON type, and the
    /// TS fields as TS reads them from that payload.
    pub fn new(message: impl Into<String>, data: JsonMap, exit_code: Option<i32>) -> Self {
        let string = |key: &str| {
            data.get(key)
                .and_then(|value| value.as_str())
                .map(ToString::to_string)
        };
        let success = data.get("subtype").and_then(|v| v.as_str()) == Some("success");
        let is_error = crate::sessions::js::truthy(data.get("is_error"));
        Self {
            message: message.into(),
            subtype: string("subtype"),
            errors: normalize_result_errors(data.get("errors")),
            result: string("result"),
            api_error_status: data
                .get("api_error_status")
                .and_then(|value| value.as_i64()),
            terminal_reason: string("terminal_reason"),
            session_id: string("session_id"),
            exit_code,
            api_error: data.get("api_error").filter(|_| success).cloned(),
            api_error_code: data.get("api_error_code").filter(|_| success).cloned(),
            startup_failure_reason: string("startup_failure_reason").filter(|_| is_error),
            startup_failure_label_length: data.get("startup_failure_label_length").cloned(),
            resume_failed: data.get("resume_failed") == Some(&serde_json::Value::Bool(true)),
            session_stopped: data.get("session_stopped") == Some(&serde_json::Value::Bool(true)),
            metadata: None,
            data,
        }
    }
}

/// An error result TS `ph.readMessages` recorded: its text and frame.
#[derive(Debug, Clone)]
struct RecordedErrorResult {
    text: String,
    frame: JsonMap,
}

/// TS `ph.readMessages`' error-result bookkeeping (`lastErrorResult`,
/// `errorBeforeModelLessTurns`, `modelLessTurnEnded`, `resumeFailed`,
/// `sessionStopped`, the
/// startup-failure fields), so the error that ends the reader can be
/// replaced by a [`ResultError`].
///
/// Feed every stdout message to [`ErrorResultTracker::observe`]; pass the
/// reader's terminal error through [`ErrorResultTracker::replace`].
#[derive(Debug, Default, Clone)]
pub(crate) struct ErrorResultTracker {
    last_error_result: Option<RecordedErrorResult>,
    startup_failure_reason: Option<String>,
    startup_failure_label_length: Option<serde_json::Value>,
    resume_failed: bool,
    session_stopped: bool,
    model_less_turn_ended: bool,
    error_before_model_less_turns: Option<RecordedErrorResult>,
}

impl ErrorResultTracker {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Record a raw stdout message as TS `ph.readMessages` does. Frames TS
    /// consumes before its bookkeeping (control frames, `keep_alive`,
    /// `transcript_mirror`, `post_turn_summary`/`task_summary`/
    /// `session_metadata`, `active_goal`, `autocompact_state`) and
    /// `session_state_changed`, `session_writes_lost`, a `ui_*` frame with
    /// `op` and `plugin_install` keep the state; a `result` sets it; any
    /// other message clears the last error result.
    ///
    /// `Err` is the `TypeError` TS throws on a result whose `errors` is not
    /// an array of strings: the state is left as it was, and TS ends the
    /// reader with that error (see [`Self::replace`]).
    pub(crate) fn observe(&mut self, message: &serde_json::Value) -> Result<()> {
        use crate::sessions::js::{to_string, truthy};
        let msg_type = message.get("type").and_then(|value| value.as_str());
        let subtype = message.get("subtype");
        let subtype_is = |name: &str| subtype.and_then(|v| v.as_str()) == Some(name);
        let system = msg_type == Some("system");
        if matches!(
            msg_type,
            Some(
                "control_response"
                    | "control_request"
                    | "control_cancel_request"
                    | "keep_alive"
                    | "transcript_mirror"
                    | "active_goal"
                    | "autocompact_state"
            )
        ) || (system
            && (subtype_is("post_turn_summary")
                || subtype_is("task_summary")
                || subtype_is("session_metadata")))
        {
            return Ok(());
        }
        if msg_type == Some("result") {
            let Some(frame) = message.as_object() else {
                return Ok(());
            };
            let is_error = truthy(message.get("is_error"));
            let text = ts_error_result_text(frame).map_err(ClaudeSDKError::type_error)?;
            self.last_error_result = text.map(|text| RecordedErrorResult {
                text,
                frame: frame.clone(),
            });
            self.startup_failure_reason = message
                .get("startup_failure_reason")
                .and_then(|v| v.as_str())
                .filter(|_| is_error)
                .map(ToString::to_string);
            self.startup_failure_label_length =
                message.get("startup_failure_label_length").cloned();
            self.resume_failed =
                message.get("resume_failed") == Some(&serde_json::Value::Bool(true));
            self.session_stopped =
                message.get("session_stopped") == Some(&serde_json::Value::Bool(true));
            self.model_less_turn_ended = subtype_is("success")
                && !is_error
                && message.get("num_turns").and_then(|v| v.as_f64()) == Some(0.0)
                && message.get("result").and_then(|v| v.as_str()) == Some("");
            if !self.model_less_turn_ended {
                self.error_before_model_less_turns = self.last_error_result.clone();
            }
            return Ok(());
        }
        if system
            && (subtype_is("session_state_changed")
                || subtype_is("session_writes_lost")
                || (to_string(subtype).starts_with("ui_") && message.get("op").is_some())
                || subtype_is("plugin_install"))
        {
            return Ok(());
        }
        self.last_error_result = None;
        self.startup_failure_reason = None;
        self.startup_failure_label_length = None;
        if system && subtype_is("init") {
            self.model_less_turn_ended = false;
        } else if if system {
            subtype_is("compact_boundary")
        } else {
            msg_type != Some("rate_limit_event")
                && message
                    .get("parent_tool_use_id")
                    .is_none_or(serde_json::Value::is_null)
        } {
            self.error_before_model_less_turns = None;
            self.model_less_turn_ended = false;
        }
        Ok(())
    }

    /// TS `ph.readMessages`' catch and `setError`: with a recorded error
    /// result (the last one, or the one before model-less turns), any error
    /// becomes a [`ClaudeSDKError::Result`] with TS's `_n` fields; then the
    /// error gets `resume_failed` and `session_stopped`.
    pub(crate) fn replace(&self, error: ClaudeSDKError) -> ClaudeSDKError {
        let recorded = self.last_error_result.as_ref().or(self
            .error_before_model_less_turns
            .as_ref()
            .filter(|_| self.model_less_turn_ended));
        let error = match recorded {
            Some(recorded) => {
                let mut result = ResultError::new(
                    format!("Claude Code returned an error result: {}", recorded.text),
                    recorded.frame.clone(),
                    error.exit_code(),
                );
                result.startup_failure_reason = self.startup_failure_reason.clone();
                result.startup_failure_label_length = self.startup_failure_label_length.clone();
                result.resume_failed = false;
                result.session_stopped = false;
                result.metadata =
                    ErrorMetadata::new("Claude Code returned an error result", "error_result")
                        .boxed();
                result.into()
            }
            None => error,
        };
        self.mark(error)
    }

    /// TS `setError`'s `Object.assign(e, { resumeFailed: true })` and
    /// `Object.assign(e, { sessionStopped: true })`, on the error shapes
    /// that carry them.
    pub(crate) fn mark(&self, mut error: ClaudeSDKError) -> ClaudeSDKError {
        let (resume_failed, session_stopped) = match &mut error {
            ClaudeSDKError::Process(err) => (&mut err.resume_failed, &mut err.session_stopped),
            ClaudeSDKError::Result(err) => (&mut err.resume_failed, &mut err.session_stopped),
            ClaudeSDKError::TypeError {
                resume_failed,
                session_stopped,
                ..
            } => (resume_failed, session_stopped),
            _ => return error,
        };
        *resume_failed |= self.resume_failed;
        *session_stopped |= self.session_stopped;
        error
    }
}

/// Reports malformed JSON from CLI stdout.
///
/// `line` is the full offending line; `Display` is
/// `"Failed to decode JSON: {first 100 chars}..."`.
#[derive(Debug, Error)]
#[non_exhaustive]
pub struct CLIJSONDecodeError {
    pub line: String,
    #[source]
    pub original_error: Box<dyn std::error::Error + Send + Sync>,
}

impl std::fmt::Display for CLIJSONDecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let preview: String = self.line.chars().take(100).collect();
        write!(f, "Failed to decode JSON: {preview}...")
    }
}

impl CLIJSONDecodeError {
    pub fn new(
        line: impl Into<String>,
        original_error: impl Into<Box<dyn std::error::Error + Send + Sync>>,
    ) -> Self {
        Self {
            line: line.into(),
            original_error: original_error.into(),
        }
    }
}

/// Reports malformed, known CLI payloads
#[derive(Debug, Error)]
#[error("{message}")]
#[non_exhaustive]
pub struct MessageParseError {
    pub message: String,
    pub data: Option<serde_json::Map<String, serde_json::Value>>,
}

impl MessageParseError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            data: None,
        }
    }

    pub fn with_data(mut self, data: serde_json::Map<String, serde_json::Value>) -> Self {
        self.data = Some(data);
        self
    }
}

/// Map internal transport errors to public SDK errors
pub fn map_transport_error<E>(err: E) -> ClaudeSDKError
where
    E: std::error::Error + 'static,
{
    // Try downcasting to specific error types
    if let Some(e) =
        (&err as &(dyn std::error::Error + 'static)).downcast_ref::<CLIConnectionError>()
    {
        return ClaudeSDKError::CLIConnection(e.clone());
    }

    ClaudeSDKError::Other(err.to_string())
}

/// Result type alias for SDK operations
pub type Result<T> = std::result::Result<T, ClaudeSDKError>;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn map(value: serde_json::Value) -> JsonMap {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn error_result_text_prefers_errors_then_result_then_subtype_then_status() {
        assert_eq!(
            error_result_text(&map(json!({"errors": [" a ", "", "b"], "result": "r"}))),
            "a; b"
        );
        assert_eq!(
            error_result_text(&map(
                json!({"errors": [], "result": "  API Error: 529  ", "subtype": "success"})
            )),
            "API Error: 529"
        );
        assert_eq!(
            error_result_text(&map(json!({"result": "   ", "subtype": "error_max_turns"}))),
            "error_max_turns"
        );
        assert_eq!(
            error_result_text(&map(json!({"subtype": "success", "api_error_status": 500}))),
            "API error (HTTP 500)"
        );
        assert_eq!(
            error_result_text(&map(json!({"subtype": "success"}))),
            "unknown error"
        );
        assert_eq!(error_result_text(&map(json!({"errors": "bare"}))), "bare");
    }

    /// Feed `frames`, then end the reader with `error`.
    fn ended(frames: &[serde_json::Value], error: ClaudeSDKError) -> ClaudeSDKError {
        let mut tracker = ErrorResultTracker::new();
        for frame in frames {
            if let Err(thrown) = tracker.observe(frame) {
                return tracker.replace(thrown);
            }
        }
        tracker.replace(error)
    }

    fn exit_1() -> ClaudeSDKError {
        ClaudeSDKError::Process(ProcessError::new("P", Some(1), "stderr text"))
    }

    // Expected values come from TS `ph.readMessages` run in node on the same
    // frames.
    #[test]
    fn error_result_replaces_the_reader_error_as_ts() {
        let error_result = json!({"type": "result", "subtype": "error_max_turns",
            "is_error": true, "errors": [" Reached max turns ", ""], "session_id": "s"});
        // Frames TS keeps the error result across.
        let kept = [
            error_result.clone(),
            json!({"type": "control_request"}),
            json!({"type": "system", "subtype": "session_state_changed"}),
            json!({"type": "system", "subtype": "plugin_install"}),
            json!({"type": "system", "subtype": "ui_copy", "op": 1}),
            json!({"type": "active_goal"}),
        ];
        for error in [exit_1(), ClaudeSDKError::Other("router".into())] {
            let exit_code = error.exit_code();
            match ended(&kept, error) {
                ClaudeSDKError::Result(err) => {
                    assert_eq!(
                        err.to_string(),
                        "Claude Code returned an error result: Reached max turns"
                    );
                    assert_eq!(err.exit_code, exit_code);
                    assert_eq!(err.subtype.as_deref(), Some("error_max_turns"));
                    assert_eq!(err.session_id.as_deref(), Some("s"));
                    assert!(!err.resume_failed);
                }
                other => panic!("expected ResultError, got {other:?}"),
            }
        }
        // A sub-agent message and a `ui_*` frame without `op` clear it.
        for clearing in [
            json!({"type": "assistant", "parent_tool_use_id": "toolu_1"}),
            json!({"type": "system", "subtype": "ui_copy"}),
        ] {
            let frames = [error_result.clone(), clearing];
            assert!(matches!(
                ended(&frames, exit_1()),
                ClaudeSDKError::Process(_)
            ));
        }
    }

    #[test]
    fn model_less_turns_keep_the_error_before_them_until_a_main_message() {
        let mut frames = vec![
            json!({"type": "result", "subtype": "error_during_execution",
                "is_error": true, "errors": ["first"]}),
            json!({"type": "result", "subtype": "success", "is_error": false,
                "num_turns": 0, "result": ""}),
            json!({"type": "rate_limit_event"}),
            json!({"type": "assistant", "parent_tool_use_id": "toolu_1"}),
        ];
        assert_eq!(
            ended(&frames, exit_1()).to_string(),
            "Claude Code returned an error result: first"
        );
        frames.push(json!({"type": "user", "parent_tool_use_id": null}));
        assert!(matches!(
            ended(&frames, exit_1()),
            ClaudeSDKError::Process(_)
        ));
    }

    #[test]
    fn success_error_result_carries_its_raw_text_and_ts_fields() {
        let frames = [
            json!({"type": "result", "subtype": "success", "is_error": true,
            "result": " API Error: 529 ", "api_error": {"type": "overloaded"},
            "api_error_code": null, "startup_failure_reason": "x",
            "startup_failure_label_length": 3, "resume_failed": true,
            "session_stopped": true}),
        ];
        let ClaudeSDKError::Result(err) = ended(&frames, exit_1()) else {
            panic!("expected ResultError");
        };
        assert_eq!(
            err.message,
            "Claude Code returned an error result:  API Error: 529 "
        );
        assert_eq!(err.api_error, Some(json!({"type": "overloaded"})));
        assert_eq!(err.api_error_code, Some(serde_json::Value::Null));
        assert_eq!(err.startup_failure_reason.as_deref(), Some("x"));
        assert_eq!(err.startup_failure_label_length, Some(json!(3)));
        assert!(err.resume_failed && err.session_stopped);

        // Blank `errors`: no error result, but the exit error is marked.
        let frames = [json!({"type": "result", "subtype": "error_max_turns",
            "is_error": true, "errors": ["  "], "resume_failed": true})];
        match ended(&frames, exit_1()) {
            ClaudeSDKError::Process(err) => assert!(err.resume_failed && !err.session_stopped),
            other => panic!("expected ProcessError, got {other:?}"),
        }
        // Only `true` marks it; the last result decides.
        let stopped = json!({"type": "result", "subtype": "success",
            "is_error": false, "num_turns": 1, "result": "ok", "session_stopped": true});
        let error = ended(std::slice::from_ref(&stopped), exit_1());
        assert!(error.session_stopped() && !error.resume_failed());
        let mut not_true = stopped.clone();
        not_true["session_stopped"] = json!("true");
        assert!(!ended(&[stopped, not_true], exit_1()).session_stopped());
    }

    #[test]
    fn malformed_errors_end_the_reader_with_the_ts_type_error() {
        // V8's messages for TS's `(e.errors ?? []).map((n) => n.trim())`,
        // from node v26.15.0 on the pinned sdk.mjs code.
        for (errors, thrown) in [
            (json!("abc"), "(e.errors ?? []).map is not a function"),
            (json!({"map": 1}), "(e.errors ?? []).map is not a function"),
            (json!(["a", 2]), "n.trim is not a function"),
            (
                json!(["a", null]),
                "Cannot read properties of null (reading 'trim')",
            ),
        ] {
            let malformed = json!({"type": "result", "subtype": "error_max_turns",
                "is_error": true, "errors": errors});
            match ended(std::slice::from_ref(&malformed), exit_1()) {
                ClaudeSDKError::TypeError { message, .. } => assert_eq!(message, thrown),
                other => panic!("expected the TypeError, got {other:?}"),
            }
            // TS `setError` marks it after a `resume_failed` result; the
            // malformed result throws before its own flag is read.
            let resumed = json!({"type": "result", "subtype": "success",
                "is_error": false, "num_turns": 1, "result": "ok", "resume_failed": true});
            let mut flagged = malformed.clone();
            flagged["resume_failed"] = json!(false);
            assert!(ended(&[resumed, flagged], exit_1()).resume_failed());
            // An error result recorded before it still replaces the error.
            let earlier = json!({"type": "result", "subtype": "error_max_turns",
                "is_error": true, "errors": ["first"]});
            assert_eq!(
                ended(&[earlier, malformed], exit_1()).to_string(),
                "Claude Code returned an error result: first"
            );
        }
    }
}
