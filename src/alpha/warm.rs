//! `startup` (a warm query) and `prewarm` (a parked spare process).

use crate::client::{user_message, ClaudeAgentClient};
use crate::error::{CLIConnectionError, ClaudeSDKError, ErrorMetadata, Result};
use crate::internal::runtime::Shared;
use crate::internal::transport::Transport;
use crate::query::QueryPrompt;
use crate::types::{ClaudeAgentOptions, PermissionMode};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::Instant;

type JsonMap = serde_json::Map<String, Value>;

/// Settings keys a claim cannot apply (TS `Ydt`).
const HOOK_SETTINGS: [&str; 5] = [
    "hooks",
    "disableAllHooks",
    "allowManagedHooksOnly",
    "allowedHttpHookUrls",
    "httpHookAllowedEnvVars",
];
/// Overlay keys applied after the claim (they follow it in TS).
const FOLLOW_CLAIM: [&str; 6] = [
    "model",
    "agent",
    "fastMode",
    "permissions",
    "availableModels",
    "disableAutoMode",
];
/// Initialize keys the claim answer inherits from the first initialize.
const APPLIED_KEYS: [&str; 8] = [
    "hooks_applied",
    "plugins_applied",
    "managed_settings_applied",
    "settings_applied",
    "disallowed_tools_applied",
    "additional_directories_applied",
    "mcp_servers_applied",
    "code_running_mcp_tools_applied",
];

/// A started, initialized CLI waiting for its first prompt (TS `WarmQuery`).
#[non_exhaustive]
pub struct WarmQuery {
    client: ClaudeAgentClient,
}

impl WarmQuery {
    /// Send the first prompt and return the connected client, the TS `Query`
    /// (read its messages with `receive_response()` / `receive_messages()`).
    /// Consumes the warm query, so it runs once, as TS.
    /// A string prompt is one user turn: stdin closes once the run ends. A
    /// [`QueryPrompt::messages`] stream keeps stdin open while it yields
    /// and closes it once the stream has ended and the run is over.
    pub async fn query(mut self, prompt: impl Into<QueryPrompt>) -> Result<ClaudeAgentClient> {
        let sent = match self.client.shared() {
            Ok(shared) => send_prompt(&shared, prompt.into()).await,
            Err(error) => Err(error),
        };
        if let Err(error) = sent {
            let _ = self.client.disconnect().await;
            return Err(error);
        }
        Ok(self.client)
    }

    /// Close the CLI without sending a prompt.
    pub async fn close(mut self) -> Result<()> {
        self.client.disconnect().await
    }
}

/// Alpha (TS `@alpha`): start the CLI and run the initialize handshake now,
/// so the first prompt does not wait for them (TS `startup`).
///
/// `initialize_timeout_ms` is the most time counted while the CLI
/// initializes (default 60000). Without a value, time in which the CLI
/// reports a SessionStart or Setup hook running is not counted, for at most
/// 10 minutes in total; a value that is passed counts throughout (TS).
pub async fn startup(
    options: ClaudeAgentOptions,
    initialize_timeout_ms: Option<u64>,
) -> Result<WarmQuery> {
    warm(ClaudeAgentClient::new(options)?, initialize_timeout_ms).await
}

/// [`startup`] over a caller-supplied transport.
pub async fn startup_with_transport(
    options: ClaudeAgentOptions,
    transport: Box<dyn Transport>,
    initialize_timeout_ms: Option<u64>,
) -> Result<WarmQuery> {
    warm(
        ClaudeAgentClient::with_transport(options, transport)?,
        initialize_timeout_ms,
    )
    .await
}

async fn warm(mut client: ClaudeAgentClient, timeout_ms: Option<u64>) -> Result<WarmQuery> {
    let hooks = client.observe_startup_hooks();
    // TS `startup` races `initializationResult()`; `connect` is cancel-safe.
    let initialized = async {
        client.connect().await?;
        client.initialization().await.map(drop)
    };
    let outcome = tokio::select! {
        initialized = initialized => initialized,
        expired = startup_clock(hooks, timeout_ms) => Err(expired),
    };
    if let Err(error) = outcome {
        let _ = client.disconnect().await;
        return Err(error);
    }
    Ok(WarmQuery { client })
}

/// TS `rR`: the hooks whose time `startup` does not count.
const STARTUP_HOOK_EVENTS: [&str; 2] = ["SessionStart", "Setup"];
/// TS `Ldt`: hook ids followed one by one; more are only counted.
const FOLLOWED_HOOKS: usize = 64;
/// TS `dh` and `_se`.
const DEFAULT_INITIALIZE_TIMEOUT_MS: u64 = 60_000;
const MAX_UNCOUNTED_MS: u64 = 600_000;

/// The SessionStart/Setup hooks the CLI reported while it initializes
/// (TS `oU.note`).
#[derive(Debug, Default)]
pub(crate) struct StartupHooks {
    followed: HashSet<String>,
    unfollowed_open: usize,
    reported: usize,
    events: Vec<String>,
    /// TS `ph.startupMark`: the last `keep_alive` `startup_mark` and when it
    /// came; the router sets it.
    pub(crate) mark: Option<(String, Instant)>,
}

impl StartupHooks {
    /// Note a `system` frame; true when it changed what is running.
    pub(crate) fn note(&mut self, frame: &Value) -> bool {
        let id = frame.get("hook_id").and_then(Value::as_str).unwrap_or("");
        let event = frame
            .get("hook_event")
            .and_then(Value::as_str)
            .unwrap_or("");
        let startup_event = STARTUP_HOOK_EVENTS.contains(&event);
        match frame.get("subtype").and_then(Value::as_str) {
            Some("hook_started") => {
                if !startup_event || self.followed.contains(id) {
                    return false;
                }
                if self.followed.len() < FOLLOWED_HOOKS {
                    self.followed.insert(id.to_string());
                } else {
                    self.unfollowed_open += 1;
                }
                if !self.events.iter().any(|e| e == event) {
                    self.events.push(event.to_string());
                }
                self.reported += 1;
                true
            }
            Some("hook_response") => {
                if !self.followed.remove(id) {
                    if self.unfollowed_open == 0 || !startup_event {
                        return false;
                    }
                    self.unfollowed_open -= 1;
                }
                true
            }
            _ => false,
        }
    }

    fn open(&self) -> usize {
        self.followed.len() + self.unfollowed_open
    }
}

/// TS `oU`: fails once `timeout_ms` (default 60000) has been counted. With
/// no `timeout_ms`, time with a startup hook open is not counted, up to
/// 10 minutes in total. Sign-in time counts: TS stops for it only with an
/// option `sdk.d.ts` does not declare.
async fn startup_clock(
    mut hooks: watch::Receiver<StartupHooks>,
    timeout_ms: Option<u64>,
) -> ClaudeSDKError {
    let limit_ms = timeout_ms.unwrap_or(DEFAULT_INITIALIZE_TIMEOUT_MS);
    let mut counted_left = Duration::from_millis(limit_ms);
    let mut uncounted_left = Duration::from_millis(match timeout_ms {
        None => MAX_UNCOUNTED_MS,
        Some(_) => 0,
    });
    let mut uncounted = Duration::ZERO;
    let mut counting = true;
    let mut closed = false;
    loop {
        let armed = Instant::now();
        tokio::select! {
            _ = tokio::time::sleep(if counting { counted_left } else { uncounted_left }) => {
                if counting {
                    break;
                }
                uncounted += uncounted_left;
                uncounted_left = Duration::ZERO;
            }
            changed = hooks.changed(), if !closed => {
                closed = changed.is_err();
                let elapsed = armed.elapsed();
                if counting {
                    counted_left = counted_left.saturating_sub(elapsed);
                } else {
                    let spent = elapsed.min(uncounted_left);
                    uncounted_left -= spent;
                    uncounted += spent;
                }
            }
        }
        counting = hooks.borrow().open() == 0 || uncounted_left.is_zero();
    }
    let hooks = hooks.borrow();
    // TS `oU.expire`'s `_n` fields, then the `startupMark` and
    // `startupMarkAgeMs` TS `vie` puts on an `initialize_timeout`.
    let mark = hooks.mark.as_ref();
    let metadata = ErrorMetadata {
        startup_mark: Some(mark.map_or("none", |(mark, _)| mark).to_string()),
        startup_mark_age_ms: mark.map(|(_, at)| at.elapsed().as_millis() as u64),
        startup_hooks_open: Some(hooks.open()),
        ..ErrorMetadata::new(
            format!("Subprocess initialization did not complete within {limit_ms}ms"),
            "initialize_timeout",
        )
    };
    CLIConnectionError {
        message: startup_timeout_message(limit_ms, uncounted, &hooks),
        metadata: metadata.boxed(),
    }
    .into()
}

/// TS `oU.expire`'s message.
fn startup_timeout_message(limit_ms: u64, uncounted: Duration, hooks: &StartupHooks) -> String {
    let plural = |n: usize, word: &str| format!("{n} {word}{}", if n == 1 { "" } else { "s" });
    let events = STARTUP_HOOK_EVENTS.join(" or ");
    let slow = "Slow plugins, MCP servers, hooks that Claude Code does not report, disks or network can each cause this.";
    let mut parts = vec![format!(
        "Subprocess initialization did not complete within {limit_ms}ms."
    )];
    let seconds = (uncounted.as_millis() as f64 / 1000.0).round() as usize;
    if seconds > 0 {
        parts.push(format!(
            "Not counted: {} in which Claude Code reported a {events} hook running.",
            plural(seconds, "second")
        ));
    }
    let (reported, open) = (hooks.reported, hooks.open());
    let summary = format!(
        "{reported} {} {}",
        hooks.events.join(" and "),
        if reported == 1 { "hook" } else { "hooks" }
    );
    parts.push(if reported == 0 {
        format!("Claude Code did not answer the initialize request and reported no {events} hook running. {slow}")
    } else if open == 0 {
        format!(
            "Claude Code reported {summary}, which {}finished, and then did not answer the initialize request. {slow}",
            if reported == 1 { "" } else { "all " }
        )
    } else {
        let unfinished = if reported == 1 {
            "which had not finished".to_string()
        } else if open == reported {
            "none of which had finished".to_string()
        } else {
            format!("{open} of which had not finished")
        };
        format!(
            "Claude Code reported {summary}, {unfinished}, and did not answer the initialize request. A hook that runs in the background counts as not finished until it ends. Check {} first, then authentication and network connectivity.",
            if reported == 1 { "this hook" } else { "these hooks" }
        )
    });
    parts.join(" ")
}

/// What a claim may set (TS `ClaimOptions`).
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct ClaimOptions {
    /// The session's working directory (required). A relative path resolves
    /// against this process; `~/...` is expanded by the CLI.
    pub cwd: String,
    /// Per-session environment additions the CLI accepts at claim time.
    pub env: Option<HashMap<String, String>>,
    /// As `--add-dir`.
    pub additional_directories: Option<Vec<String>>,
    pub model: Option<String>,
    /// Part of the claim itself: a mode the process cannot take refuses it.
    pub permission_mode: Option<PermissionMode>,
    /// `Some(None)` clears the limit (TS `null`).
    pub max_thinking_tokens: Option<Option<u64>>,
    /// Flag-tier settings overlay, as `apply_flag_settings`. Keys that
    /// govern hooks are refused before anything is sent.
    pub settings: Option<JsonMap>,
    pub append_system_prompt: Option<String>,
    pub title: Option<String>,
    /// Agent definitions, as the initialize `agents` object.
    pub agents: Option<JsonMap>,
    /// The host's workspace trust attestation for `cwd`, as
    /// `ClaudeAgentOptions::workspace_trust` (read by TS at runtime, not
    /// declared in `sdk.d.ts`). Sent only when accepted with an absolute
    /// `directory`.
    pub workspace_trust: Option<crate::types::WorkspaceTrust>,
}

/// The claim's answer (TS `SpareProcess.claimed` value).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ClaimInfo {
    /// Canonical working directory.
    pub cwd: String,
    pub session_id: String,
    pub parked_ms: Option<u64>,
    pub sdk_mcp_settled: bool,
}

/// Why [`SpareProcess::claimed`] did not resolve (the TS rejection).
///
/// `message` starts with the reason as in TS: the CLI's refusal
/// (`not_a_spare`, `cwd_not_found`, `permission_mode_not_claimable`,
/// `claim_failed`, ...), `spare_exited`, `spare_closed`,
/// `settings_not_applied` or `option_not_applied`. Only after
/// `option_not_applied` does the prompt run. `claim` is set, as TS `.claim`,
/// for `option_not_applied` and for a `settings_not_applied` that came after
/// the claim was accepted.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("{message}")]
#[non_exhaustive]
pub struct ClaimError {
    pub message: String,
    pub claim: Option<ClaimInfo>,
    /// TS's runtime fields: `telemetry_message` `settings_not_applied` or
    /// `option_not_applied`, or those of the error that refused the claim
    /// (for the CLI's refusal, `error_class` `control_request_failed`,
    /// `telemetry_message` `"Claude Code control request failed
    /// (claim_session)"` and its `error_code`).
    pub metadata: Option<Box<ErrorMetadata>>,
}

impl ClaimError {
    fn new(message: impl Into<String>, claim: Option<ClaimInfo>) -> Self {
        Self {
            message: message.into(),
            claim,
            metadata: None,
        }
    }

    /// TS `Ee(message, telemetryMessage)` with `{claim}`.
    fn telemetry_safe(message: String, telemetry_message: &str, claim: ClaimInfo) -> Self {
        let metadata = ErrorMetadata {
            telemetry_message: Some(telemetry_message.to_string()),
            ..ErrorMetadata::default()
        };
        Self {
            metadata: metadata.boxed(),
            ..Self::new(message, Some(claim))
        }
    }

    /// TS rejects `claimed` with the error the claim request failed with.
    fn refused(error: &ClaudeSDKError) -> Self {
        let owned = |text: Option<&str>| text.map(str::to_string);
        let metadata = ErrorMetadata {
            telemetry_message: owned(error.telemetry_message()),
            error_class: owned(error.error_class()),
            error_code: owned(error.error_code()),
            ..ErrorMetadata::default()
        };
        Self {
            metadata: metadata.boxed(),
            ..Self::new(reason(error), None)
        }
    }
}

type Claimed = std::result::Result<ClaimInfo, ClaimError>;

/// TS `m`, `h`, `S`: claim called, closed, exited before a claim.
#[derive(Default)]
struct Flags {
    claim_started: bool,
    closed: bool,
    exited: bool,
}

/// What the spare's background tasks share with it.
struct SpareState {
    flags: Mutex<Flags>,
    claimed: watch::Sender<Option<Claimed>>,
    /// The parking directory `prewarm` created, removed when it is empty.
    park_dir: Option<PathBuf>,
}

impl SpareState {
    fn flags(&self) -> MutexGuard<'_, Flags> {
        self.flags.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Settle `claimed` once; later outcomes are ignored, as for a promise.
    fn settle(&self, outcome: Claimed) {
        self.claimed.send_if_modified(|slot| {
            if slot.is_some() {
                return false;
            }
            *slot = Some(outcome);
            true
        });
    }

    fn remove_park_dir(&self) {
        remove_park_dir(self.park_dir.as_ref());
    }
}

/// A parked CLI waiting to be bound to a session (TS `SpareProcess`).
///
/// Dropping it before a claim ends the process like [`Self::close`]; the
/// parking directory goes once the process has exited.
#[non_exhaustive]
pub struct SpareProcess {
    client: Option<ClaudeAgentClient>,
    shared: Arc<Shared>,
    state: Arc<SpareState>,
    sdk_mcp_servers: Vec<String>,
}

/// Alpha (TS `@alpha`): start a CLI with `--await-claim` in a parking
/// directory, run its start-up and initialize, and keep it waiting for a
/// session (TS `prewarm`). Claim it with [`SpareProcess::claim`].
///
/// Without `options.cwd` the spare parks in a new
/// `<config home>/spares/spare-XXXXXX` directory (config home from
/// `options.env` `CLAUDE_CONFIG_DIR` / `HOME` when `env` is set, else this
/// process's). `resume`, `continue_conversation` and `fork_session` are
/// refused.
pub async fn prewarm(
    options: ClaudeAgentOptions,
    initialize_timeout_ms: Option<u64>,
) -> Result<SpareProcess> {
    prewarm_inner(options, None, initialize_timeout_ms).await
}

/// [`prewarm`] over a caller-supplied transport (the `--await-claim` flag
/// and the parking `cwd` then only reach the options).
pub async fn prewarm_with_transport(
    options: ClaudeAgentOptions,
    transport: Box<dyn Transport>,
    initialize_timeout_ms: Option<u64>,
) -> Result<SpareProcess> {
    prewarm_inner(options, Some(transport), initialize_timeout_ms).await
}

async fn prewarm_inner(
    mut options: ClaudeAgentOptions,
    transport: Option<Box<dyn Transport>>,
    initialize_timeout_ms: Option<u64>,
) -> Result<SpareProcess> {
    if options.resume.is_some() || options.continue_conversation || options.fork_session {
        return Err(ClaudeSDKError::Other(
            "prewarm(): resume/continue/forkSession describe a session; a spare has none — pass them to query() instead".to_string(),
        ));
    }
    let park_dir = match &options.cwd {
        Some(_) => None,
        None => Some(make_park_dir(&options)?),
    };
    if let Some(dir) = &park_dir {
        options.cwd = Some(dir.to_string_lossy().into_owned());
    }
    if options.workspace_trust.take().is_some() {
        tracing::warn!(
            "prewarm(): workspaceTrust is a per-session attestation — pass it to claim(); not sent to the spare"
        );
    }
    options.extra_args.push(("await-claim".to_string(), None));
    let mut sdk_mcp_servers: Vec<String> = options.sdk_mcp_servers.keys().cloned().collect();
    sdk_mcp_servers.sort();
    let client = match transport {
        Some(transport) => ClaudeAgentClient::with_transport(options, transport),
        None => ClaudeAgentClient::new(options),
    };
    let warmed = match client {
        Ok(client) => {
            warm(
                client,
                initialize_timeout_ms.or(Some(DEFAULT_INITIALIZE_TIMEOUT_MS)),
            )
            .await
        }
        Err(error) => Err(error),
    };
    let client = match warmed {
        Ok(warm) => warm.client,
        Err(error) => {
            remove_park_dir(park_dir.as_ref());
            return Err(error);
        }
    };
    let shared = client.shared()?;
    let state = Arc::new(SpareState {
        flags: Mutex::new(Flags::default()),
        claimed: watch::Sender::new(None),
        park_dir,
    });
    // TS `exited.then(...)`: an unclaimed spare that dies rejects `claimed`;
    // the parking directory goes once the process is gone (TS `g()`).
    let exited = shared.exited();
    let watcher = Arc::clone(&state);
    tokio::spawn(async move {
        exited.await;
        let unclaimed = {
            let mut flags = watcher.flags();
            flags.exited |= !flags.claim_started;
            !flags.claim_started
        };
        if unclaimed {
            watcher.settle(Err(ClaimError::new(
                "spare_exited: the spare process exited before it was claimed",
                None,
            )));
        }
        watcher.remove_park_dir();
    });
    Ok(SpareProcess {
        client: Some(client),
        shared,
        state,
        sdk_mcp_servers,
    })
}

fn make_park_dir(options: &ClaudeAgentOptions) -> Result<PathBuf> {
    let home = match &options.env {
        None => crate::sessions::paths::claude_config_home_dir(),
        Some(env) => {
            let nonempty = |key: &str| env.get(key).map(|v| v.trim()).filter(|v| !v.is_empty());
            match nonempty("CLAUDE_CONFIG_DIR") {
                Some(dir) => PathBuf::from(dir),
                None => nonempty("HOME")
                    .map(PathBuf::from)
                    .or_else(dirs::home_dir)
                    .unwrap_or_default()
                    .join(".claude"),
            }
        }
    };
    let home = if home.is_absolute() {
        home
    } else {
        dirs::home_dir().unwrap_or_default().join(".claude")
    };
    if !home.is_absolute() {
        return Err(ClaudeSDKError::Other("prewarm(): no absolute config home to park the spare under (neither CLAUDE_CONFIG_DIR nor HOME gives an absolute path); set one of them to an absolute path or pass options.cwd".to_string()));
    }
    let spares = home.join("spares");
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(&spares)?;
    let suffix: String = uuid::Uuid::new_v4().simple().to_string()[..6].to_string();
    let dir = spares.join(format!("spare-{suffix}"));
    builder.recursive(false).create(&dir)?;
    Ok(dir)
}

/// `rmdir`, as TS: only an empty parking directory goes.
fn remove_park_dir(dir: Option<&PathBuf>) {
    if let Some(dir) = dir {
        let _ = std::fs::remove_dir(dir);
    }
}

impl SpareProcess {
    /// Bind the spare to a session and send its first message (TS
    /// `SpareProcess.claim`); returns the session (the TS `Query`) without
    /// waiting for the claim's answer. Await [`Self::claimed`] for that.
    ///
    /// Writes, in TS order, the overlay keys that do not follow the claim,
    /// `claim_session`, `set_model`, `set_max_thinking_tokens` and the
    /// following overlay keys, then the prompt. With a `settings` overlay the
    /// prompt waits until the claim and the overlay are accepted, and is not
    /// sent if either is refused. A string prompt is one user turn: stdin
    /// closes once the run ends, so the process then exits. A
    /// [`QueryPrompt::messages`] stream keeps stdin open while it yields and
    /// closes it once the stream has ended and the run is over (TS).
    ///
    /// If the process refuses the claim, the prompt (when sent) is answered
    /// with an error result whose text starts with `not_claimed`, stdin is
    /// closed and the process exits; `claimed` gives the reason. Start the
    /// session with `query()` instead.
    ///
    /// The session's [`ClaudeAgentClient::initialization_result`] waits for
    /// the claim's answer, then describes the claimed session (the parked
    /// process when the claim is refused or its answer has no `initialize`),
    /// as TS `claimSession`.
    ///
    /// Fails when called a second time, when the spare was closed or has
    /// exited, or when `settings` has a key that governs hooks; in that
    /// last case nothing is sent and the spare can still be claimed.
    pub async fn claim(
        &mut self,
        prompt: impl Into<QueryPrompt>,
        options: ClaimOptions,
    ) -> Result<ClaudeAgentClient> {
        {
            let mut flags = self.state.flags();
            if flags.claim_started {
                return Err(ClaudeSDKError::Other(
                    "SpareProcess.claim() can only be called once".to_string(),
                ));
            }
            if flags.closed || flags.exited {
                return Err(ClaudeSDKError::Other(
                    "SpareProcess.claim(): the spare was closed or has exited; start the session with query()".to_string(),
                ));
            }
            let hook_keys: Vec<&str> = HOOK_SETTINGS
                .into_iter()
                .filter(|key| {
                    options
                        .settings
                        .as_ref()
                        .is_some_and(|s| s.contains_key(*key))
                })
                .collect();
            if !hook_keys.is_empty() {
                return Err(ClaudeSDKError::telemetry_safe(
                    format!(
                        "SpareProcess.claim(): hook settings ({}) cannot be applied at claim; pass them to prewarm() in Options.settings, where they are in force before any hook, as on a cold start. Nothing was sent: this spare can still be claimed without them.",
                        hook_keys.join(", ")
                    ),
                    "SpareProcess.claim(): hook settings cannot be applied at claim",
                ));
            }
            flags.claim_started = true;
        }
        let client = self.client.take().ok_or_else(|| {
            ClaudeSDKError::Other(
                "SpareProcess.claim(): the spare was closed or has exited; start the session with query()".to_string(),
            )
        })?;
        let shared = Arc::clone(&self.shared);
        let cwd = resolve_claim_cwd(&options.cwd);

        let (before, after): (JsonMap, JsonMap) = options
            .settings
            .clone()
            .unwrap_or_default()
            .into_iter()
            .partition(|(key, _)| !FOLLOW_CLAIM.contains(&key.as_str()));
        let mut claim = json!({
            "subtype": "claim_session",
            "cwd": cwd,
            "sdk_mcp_servers": self.sdk_mcp_servers,
            "include_initialize": true,
        });
        let fields = [
            (
                "permission_mode",
                options.permission_mode.map(|m| json!(m.as_str())),
            ),
            ("env", options.env.as_ref().map(|env| json!(env))),
            (
                "additional_directories",
                options.additional_directories.as_ref().map(|d| json!(d)),
            ),
            (
                "append_system_prompt",
                options.append_system_prompt.as_ref().map(|p| json!(p)),
            ),
            ("title", options.title.as_ref().map(|t| json!(t))),
            ("agents", options.agents.clone().map(Value::Object)),
            (
                "workspace_trust",
                crate::types::WorkspaceTrust::checked(options.workspace_trust.as_ref())
                    .filter(|trust| trust.accepted)
                    .map(|trust| json!(trust)),
            ),
        ];
        for (key, value) in fields {
            if let Some(value) = value {
                claim[key] = value;
            }
        }

        // Each request is written here, in order; the answers are awaited
        // by the task below.
        let flag =
            |settings: JsonMap| json!({"subtype": "apply_flag_settings", "settings": settings});
        let start =
            |send: bool, request: Value| send.then(|| shared.start_control_request(request));
        let overlay_before = start(
            options.settings.is_some() && !before.is_empty(),
            flag(before),
        );
        let claimed = shared.start_control_request(claim);
        // TS `claimSession`: `initialization` now waits for the claim.
        let parked = shared.replace_initialization(None);
        let model = start(
            options.model.is_some(),
            json!({"subtype": "set_model", "model": options.model}),
        );
        let thinking = start(
            options.max_thinking_tokens.is_some(),
            json!({"subtype": "set_max_thinking_tokens", "max_thinking_tokens": options.max_thinking_tokens.flatten()}),
        );
        let overlay_after = start(!after.is_empty(), flag(after));
        let mut prompt = Some(prompt.into());
        let held = options.settings.is_some();
        // Without an overlay the prompt goes now, before any answer (TS).
        let sent = match prompt.take_if(|_| !held) {
            Some(prompt) => send_prompt(&shared, prompt).await,
            None => Ok(()),
        };

        let state = Arc::clone(&self.state);
        tokio::spawn(async move {
            let response = match claimed.await {
                Ok(response) => response,
                Err(error) => {
                    shared.replace_initialization(parked);
                    // TS `zn()`: the CLI answers the prompt and exits.
                    let _ = shared.end_input().await;
                    state.settle(Err(ClaimError::refused(&error)));
                    return;
                }
            };
            state.remove_park_dir();
            let info = ClaimInfo {
                cwd: response
                    .get("cwd")
                    .and_then(Value::as_str)
                    .unwrap_or(&cwd)
                    .to_string(),
                session_id: response
                    .get("session_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                parked_ms: response.get("parked_ms").and_then(Value::as_u64),
                sdk_mcp_settled: response
                    .get("sdk_mcp_settled")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            };
            let initialization = match response.get("initialize").cloned() {
                Some(Value::Object(mut claimed_init)) => {
                    let parked = parked.as_ref().and_then(|outcome| outcome.as_ref().ok());
                    for key in APPLIED_KEYS {
                        if claimed_init.get(key).is_none_or(Value::is_null) {
                            if let Some(value) = parked.and_then(|init| init.get(key)) {
                                claimed_init.insert(key.to_string(), value.clone());
                            }
                        }
                    }
                    Some(Ok(claimed_init))
                }
                _ => parked,
            };
            shared.replace_initialization(initialization);
            let settings = if held {
                let (before, after) = futures::join!(answer(overlay_before), answer(overlay_after));
                Some(before.and(after))
            } else {
                None
            };
            if let Some(Err(error)) = &settings {
                state.flags().closed = true;
                let _ = shared.close_transport().await;
                state.settle(Err(ClaimError::telemetry_safe(
                    format!("settings_not_applied: {} — the prompt was not sent and the process was closed; start the session with query()", reason(error)),
                    "settings_not_applied",
                    info,
                )));
                return;
            }
            if let Some(prompt) = prompt.filter(|_| !state.flags().closed) {
                let _ = send_prompt(&shared, prompt).await;
            }
            let (model, thinking) = futures::join!(answer(model), answer(thinking));
            let not_applied: Vec<String> = [("model", model), ("maxThinkingTokens", thinking)]
                .into_iter()
                .filter_map(|(name, result)| {
                    result
                        .err()
                        .map(|error| format!("{name}: {}", reason(&error)))
                })
                .collect();
            state.settle(if not_applied.is_empty() {
                Ok(info)
            } else {
                Err(ClaimError::telemetry_safe(
                    format!("option_not_applied: {} — the prompt was sent and the session runs without these options", not_applied.join("; ")),
                    "option_not_applied",
                    info,
                ))
            });
        });
        // A failed write drops the client, which also ends the claim task.
        sent?;
        Ok(client)
    }

    /// Settles once the process has answered the claim and the per-session
    /// settings sent with it (TS `claimed`); see [`ClaimError`] for the
    /// failures. Can be awaited any number of times, before or after
    /// [`Self::claim`].
    pub fn claimed(&self) -> impl Future<Output = Claimed> + Send + 'static {
        let mut claimed = self.state.claimed.subscribe();
        async move {
            match claimed.wait_for(Option::is_some).await {
                Ok(outcome) => outcome.clone().expect("waited for Some"),
                Err(_) => Err(ClaimError::new(
                    "spare_closed: the spare was closed before it was claimed",
                    None,
                )),
            }
        }
    }

    /// Resolves when the spare's process exits, claimed or not (TS
    /// `exited`); a parked spare that dies should be replaced.
    pub fn exited(&self) -> impl Future<Output = ()> + Send + 'static {
        self.shared.exited()
    }

    /// Terminate the process (TS `close()`), and wait for it to exit. Before
    /// a claim this discards the spare and settles `claimed` with
    /// `spare_closed`; after one it closes the claimed session's process.
    pub async fn close(&mut self) -> Result<()> {
        let claim_started = {
            let mut flags = self.state.flags();
            if flags.closed {
                return Ok(());
            }
            flags.closed = true;
            flags.claim_started
        };
        let result = match self.client.take() {
            Some(mut client) if !claim_started => {
                self.state.settle(Err(ClaimError::new(
                    "spare_closed: the spare was closed before it was claimed",
                    None,
                )));
                client.disconnect().await
            }
            _ => self.shared.close_transport().await,
        };
        self.state.remove_park_dir();
        result
    }
}

/// Write a string prompt and close stdin once the run ends (a single user
/// turn), or stream the messages and close stdin once the stream has ended
/// and the run is over, as TS.
async fn send_prompt(shared: &Arc<Shared>, prompt: QueryPrompt) -> Result<()> {
    let messages = match prompt {
        QueryPrompt::Text(text) => {
            shared
                .write_json(&shared.stamp(user_message(&text.into(), "")))
                .await?;
            None
        }
        QueryPrompt::Messages(messages) => Some(messages),
    };
    let task = Arc::clone(shared);
    shared.spawn_background(async move {
        match messages {
            Some(messages) => task.stream_prompt(messages).await,
            None => {
                if let Err(error) = task.wait_for_result_and_end_input().await {
                    tracing::debug!("Error closing input stream: {error}");
                }
            }
        }
    });
    Ok(())
}

/// The answer to an optional request; `Ok` when it was not sent.
async fn answer(request: Option<impl Future<Output = Result<JsonMap>>>) -> Result<()> {
    if let Some(request) = request {
        request.await?;
    }
    Ok(())
}

/// The CLI's own text for a refused request, as TS reports it.
fn reason(error: &ClaudeSDKError) -> String {
    match error {
        ClaudeSDKError::ControlRequest { message, .. } => message.clone(),
        other => other.to_string(),
    }
}

/// A relative `cwd` resolves against this process; `~` forms and absolute
/// paths go to the CLI as given.
fn resolve_claim_cwd(cwd: &str) -> String {
    let path = std::path::Path::new(cwd);
    if cwd.trim().is_empty() || path.is_absolute() || cwd == "~" || cwd.starts_with("~/") {
        return cwd.to_string();
    }
    std::path::absolute(path)
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| cwd.to_string())
}
