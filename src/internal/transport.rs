use async_trait::async_trait;
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::{mpsc, Mutex};
use tokio::task::JoinHandle;

use crate::error::{
    CLIConnectionError, CLINotFoundError, ClaudeSDKError, ErrorMetadata, ProcessError, Result,
};
use crate::internal::client_app::EXPLICIT_CLIENT_APP_ENV;
use crate::internal::redact::redact_secrets;
use crate::internal::stdout_decoder::{StdoutDecoder, MAX_LINE_BYTES};
use crate::sessions::prompt::js_trim;
use crate::types::ClaudeAgentOptions;

/// TS sends `sdk-ts`; the CLI only treats `sdk-cli`, `sdk-ts` and `sdk-py` as
/// SDK entrypoints, so the port sends the TS value (DECISIONS Q39).
const DEFAULT_ENTRY_POINT: &str = "sdk-ts";
/// Asks the CLI for `session_state_changed` frames marked `sdk_host_only`,
/// which the read loop uses to tell when the run is over and keeps out of the
/// caller's stream.
pub(crate) const SDK_READS_SESSION_STATE_ENV: &str = "CLAUDE_CODE_SDK_READS_SESSION_STATE";
const SDK_READS_STARTUP_MARKS_ENV: &str = "CLAUDE_CODE_SDK_READS_STARTUP_MARKS";
/// TS `_dt`: how long `close` lets a CLI that was sent input exit on stdin
/// EOF before it sends SIGTERM.
const CLOSE_GRACE: Duration = Duration::from_millis(2000);
/// TS `shutDown`: SIGKILL follows SIGTERM after this long.
const KILL_AFTER: Duration = Duration::from_millis(5000);
/// TS `Query.performCleanup`'s `On(2000)`: how long a close waits for the
/// CLI to exit before it returns.
const CLEANUP_EXIT_WAIT: Duration = Duration::from_millis(2000);
/// TS `Sdt`: how long the exit waits for stderr to close.
const STDERR_DRAIN: Duration = Duration::from_millis(200);
/// TS `XM`: the stderr tail an exit error shows, in UTF-16 code units.
const STDERR_TAIL_UNITS: usize = 2048;

/// The connection to a Claude Code process (TS `Transport`): the
/// extension point for custom transports.
///
/// Once connected, the SDK moves the transport into a single background task
/// that interleaves reads with the writes, input close and close it is asked
/// for: a pending [`Transport::read`] is dropped whenever a write,
/// [`Transport::close_input`] or [`Transport::close`] must run, and `read` is
/// then called again. Two rules follow:
///
/// * **`read` must be cancel-safe**: dropping its future before it completes
///   must not lose a message (buffer partial data in `self`, as the
///   subprocess transport does).
/// * **`write` and `close_input` must not wait for the peer to consume the
///   data.** Nothing is read while they run, so a transport whose writes
///   apply backpressure (a full pipe, a bounded socket buffer) would deadlock
///   against a peer that is itself blocked writing output the SDK has not
///   read yet. Accept the data and return: hand it to a writer task (as
///   [`SubprocessCLITransport`] does) or buffer it, keeping the order of the
///   writes, and report a failure that happens later from a subsequent
///   `write` or `close_input` call.
#[async_trait]
pub trait Transport: Send + Sync {
    /// Start the process / open the connection.
    async fn connect(&mut self) -> Result<()>;
    /// Write raw bytes (one or more newline-terminated JSON messages).
    ///
    /// Must return once the data is accepted, in order, for delivery, without
    /// waiting for the peer to read it (see the trait docs). An error means
    /// the input stream is broken; it may come from an earlier write that
    /// failed after it returned.
    async fn write(&mut self, data: &[u8]) -> Result<()>;
    /// End the input stream (close stdin for process transports). Data already written is still delivered before the end
    /// of input; like `write`, this must not wait for the peer to read it.
    async fn close_input(&mut self) -> Result<()>;
    /// The next stdout message as raw JSON bytes, or `None` at end of output.
    /// Must be cancel-safe (see the trait docs).
    async fn read(&mut self) -> Result<Option<Vec<u8>>>;
    /// Close the connection and release its resources. Implementations must
    /// bound their own awaits: the SDK waits for this to return.
    async fn close(&mut self) -> Result<()>;
    /// End the connection now because its consumer abandoned it, without
    /// giving the peer time to finish (the subprocess transport skips the
    /// stdin-EOF grace period and signals the CLI at once). Defaults to
    /// [`Self::close`]. Must bound its awaits like `close`.
    async fn abort(&mut self) -> Result<()> {
        self.close().await
    }
    /// Whether the transport is ready for communication.
    fn is_ready(&self) -> bool {
        true
    }
}

#[derive(Debug)]
#[non_exhaustive]
pub struct SubprocessCLITransport {
    options: TransportOptions,
    child: Option<Child>,
    /// TS `ready`: connected, and the CLI has not exited, closed or broken
    /// its stdin.
    ready: bool,
    /// TS `processStdin`: set from connect until close.
    has_stdin: bool,
    /// Feeds the stdin writer task; `None` once input has ended.
    stdin: Option<mpsc::UnboundedSender<Vec<u8>>>,
    /// Owns `ChildStdin` and writes the queued data in order, so a write
    /// never stalls the reader on a full pipe.
    stdin_task: Option<JoinHandle<()>>,
    /// Set by the writer task when a write fails (TS stdin `error` event).
    stdin_failed: Arc<AtomicBool>,
    /// TS `wroteToChild`.
    wrote_to_child: bool,
    stdout_reader: Option<BufReader<ChildStdout>>,
    stdout_decoder: StdoutDecoder,
    stderr: Arc<Mutex<StderrTail>>,
    stderr_task: Option<JoinHandle<()>>,
    /// When `finish_read` stops waiting for the stderr reader to drain. Kept
    /// in `self` so a `read` cancelled during that wait resumes the same
    /// wait instead of losing the reader (or restarting the window).
    stderr_drain_deadline: Option<tokio::time::Instant>,
    kill_after: Duration,
    /// `true` once the CLI has exited or a close found none running.
    exited: Arc<tokio::sync::watch::Sender<bool>>,
}

#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct TransportOptions {
    pub tools: Vec<String>,
    pub tools_set: bool,
    pub tools_preset: Option<crate::types::ToolsPreset>,
    pub allowed_tools: Vec<String>,
    pub system_prompt: Option<String>,
    pub system_prompt_preset: Option<crate::types::SystemPromptPreset>,
    pub system_prompt_file: Option<crate::types::SystemPromptFile>,
    pub system_prompt_custom: Option<crate::types::SystemPromptCustom>,
    pub mcp_servers: std::collections::HashMap<String, crate::types::MCPServerConfig>,
    pub mcp_servers_config: Option<String>,
    pub permission_mode: Option<crate::types::PermissionMode>,
    pub continue_conversation: bool,
    pub resume: Option<String>,
    pub session_id: Option<String>,
    pub fork_session: bool,
    pub resume_session_at: Option<String>,
    pub resume_drops_turn: Option<String>,
    pub max_turns: Option<i32>,
    pub max_budget_usd: Option<f64>,
    pub task_budget: Option<crate::types::TaskBudget>,
    pub disallowed_tools: Vec<String>,
    pub model: Option<String>,
    pub fallback_model: Option<String>,
    pub betas: Vec<crate::types::SdkBeta>,
    pub permission_prompt_tool_name: Option<String>,
    pub cwd: Option<String>,
    pub cli_path: Option<String>,
    pub settings: Option<String>,
    pub add_dirs: Vec<String>,
    /// `None` inherits this process's environment; `Some` replaces it.
    pub env: Option<std::collections::HashMap<String, String>>,
    pub extra_args: Vec<(String, Option<String>)>,
    pub include_partial_messages: bool,
    pub include_hook_events: bool,
    pub strict_mcp_config: bool,
    pub setting_sources: Option<Vec<crate::types::SettingSource>>,
    pub skills: Option<crate::types::SkillsConfig>,
    pub sandbox: Option<crate::types::SandboxSettings>,
    pub plugins: Vec<crate::types::SDKPluginConfig>,
    pub max_thinking_tokens: Option<i32>,
    pub thinking: Option<crate::types::ThinkingConfig>,
    pub effort: Option<crate::types::EffortLevel>,
    pub output_format: Option<serde_json::Map<String, serde_json::Value>>,
    pub enable_file_checkpointing: bool,
    pub stderr: Option<crate::types::StderrCallback>,
    pub can_use_tool: Option<crate::types::CanUseToolCallback>,
    pub sdk_mcp_servers: std::collections::HashMap<String, crate::mcp::SimpleMCPServer>,
    pub session_store_enabled: bool,
    pub client_app: Option<String>,
    pub verbatim_prompts: bool,
    pub project_config_root: Option<String>,
    pub agent: Option<String>,
    pub debug: bool,
    pub debug_file: Option<String>,
    pub persist_session: bool,
    pub allow_dangerously_skip_permissions: bool,
    pub permission_prompts: Option<crate::types::PermissionPrompts>,
    pub managed_settings: Option<serde_json::Value>,
    pub tool_config: Option<crate::types::ToolConfig>,
    pub mcp_servers_delivery: crate::types::Delivery,
    pub settings_delivery: Option<crate::types::Delivery>,
    pub plugin_delivery: crate::types::Delivery,
    /// TS `readsStartupMarks`, set by `alpha::startup` and `alpha::prewarm`:
    /// ask the CLI for the `startup_mark` of its `keep_alive` frames, which
    /// an `initialize_timeout` reports.
    pub reads_startup_marks: bool,
    pub disallowed_tools_delivery: crate::types::Delivery,
    pub additional_directories_delivery: crate::types::Delivery,
    pub managed_settings_delivery: crate::types::Delivery,
    pub workload: Option<String>,
    pub args_in_environment: bool,
    pub host_spawn: Option<crate::types::HostSpawnCallback>,
    pub on_process_spawned: Option<crate::types::ProcessSpawnedCallback>,
    pub on_process_exit: Option<crate::types::ProcessExitCallback>,
    /// `get_oauth_token` is set (`CLAUDE_CODE_SDK_HAS_OAUTH_REFRESH`).
    pub oauth_refresh: bool,
    /// `get_host_auth_token` is set (`CLAUDE_CODE_SDK_HAS_HOST_AUTH_REFRESH`).
    pub host_auth_refresh: bool,
}

impl From<&ClaudeAgentOptions> for TransportOptions {
    fn from(opts: &ClaudeAgentOptions) -> Self {
        Self {
            tools: opts.tools.clone(),
            tools_set: opts.tools_set,
            tools_preset: opts.tools_preset.clone(),
            allowed_tools: opts.allowed_tools.clone(),
            system_prompt: opts.system_prompt.clone(),
            system_prompt_preset: opts.system_prompt_preset.clone(),
            system_prompt_file: opts.system_prompt_file.clone(),
            system_prompt_custom: opts.system_prompt_custom.clone(),
            mcp_servers: opts.mcp_servers.clone(),
            mcp_servers_config: opts.mcp_servers_config.clone(),
            permission_mode: opts.permission_mode,
            continue_conversation: opts.continue_conversation,
            resume: opts.resume.clone(),
            session_id: opts.session_id.clone(),
            fork_session: opts.fork_session,
            resume_session_at: opts.resume_session_at.clone(),
            resume_drops_turn: opts.resume_drops_turn.clone(),
            max_turns: opts.max_turns,
            max_budget_usd: opts.max_budget_usd,
            task_budget: opts.task_budget.clone(),
            disallowed_tools: opts.disallowed_tools.clone(),
            model: opts.model.clone(),
            fallback_model: opts.fallback_model.clone(),
            betas: opts.betas.clone(),
            permission_prompt_tool_name: opts
                .permission_prompt_tool_name
                .clone()
                .or_else(|| opts.can_use_tool.as_ref().map(|_| "stdio".to_string())),
            cwd: opts.cwd.clone(),
            cli_path: opts.cli_path.clone(),
            settings: opts.settings.clone(),
            add_dirs: opts.add_dirs.clone(),
            env: opts.env.clone(),
            extra_args: opts.extra_args.clone(),
            include_partial_messages: opts.include_partial_messages,
            include_hook_events: opts.include_hook_events,
            strict_mcp_config: opts.strict_mcp_config,
            setting_sources: opts.setting_sources.clone(),
            skills: opts.skills.clone(),
            sandbox: opts.sandbox.clone(),
            plugins: opts.plugins.clone(),
            max_thinking_tokens: opts.max_thinking_tokens,
            thinking: opts.thinking.clone(),
            effort: opts.effort,
            output_format: opts.output_format.clone(),
            enable_file_checkpointing: opts.enable_file_checkpointing,
            stderr: opts.stderr.clone(),
            can_use_tool: opts.can_use_tool.clone(),
            sdk_mcp_servers: opts.sdk_mcp_servers.clone(),
            session_store_enabled: opts.session_store.is_some(),
            client_app: opts.client_app.clone(),
            verbatim_prompts: opts.verbatim_prompts,
            project_config_root: opts.project_config_root.clone(),
            agent: opts.agent.clone(),
            debug: opts.debug,
            debug_file: opts.debug_file.clone(),
            persist_session: opts.persist_session,
            allow_dangerously_skip_permissions: opts.allow_dangerously_skip_permissions,
            permission_prompts: opts.permission_prompts,
            managed_settings: opts.managed_settings.clone(),
            tool_config: opts.tool_config.clone(),
            mcp_servers_delivery: opts.mcp_servers_delivery,
            settings_delivery: opts.settings_delivery,
            plugin_delivery: opts.plugin_delivery,
            reads_startup_marks: false,
            disallowed_tools_delivery: opts.disallowed_tools_delivery,
            additional_directories_delivery: opts.additional_directories_delivery,
            managed_settings_delivery: opts.managed_settings_delivery,
            workload: opts.workload.clone(),
            args_in_environment: opts.args_in_environment,
            host_spawn: opts.host_spawn.clone(),
            on_process_spawned: opts.on_process_spawned.clone(),
            on_process_exit: opts.on_process_exit.clone(),
            oauth_refresh: opts.get_oauth_token.is_some(),
            host_auth_refresh: opts.get_host_auth_token.is_some(),
        }
    }
}

impl SubprocessCLITransport {
    pub fn new(options: TransportOptions) -> Self {
        Self {
            options,
            child: None,
            ready: false,
            has_stdin: false,
            stdin: None,
            stdin_task: None,
            stdin_failed: Arc::new(AtomicBool::new(false)),
            wrote_to_child: false,
            stdout_reader: None,
            stdout_decoder: StdoutDecoder::new(MAX_LINE_BYTES),
            stderr: Arc::new(Mutex::new(StderrTail::default())),
            stderr_task: None,
            stderr_drain_deadline: None,
            kill_after: KILL_AFTER,
            exited: Arc::new(tokio::sync::watch::Sender::new(false)),
        }
    }

    /// Override how long SIGKILL waits after SIGTERM (tests only).
    #[cfg(test)]
    pub(crate) fn set_kill_after(&mut self, timeout: Duration) {
        self.kill_after = timeout;
    }

    fn resolve_cli_path(&self) -> Result<String> {
        crate::internal::cli_discovery::find_cli_path(self.options.cli_path.as_deref())
    }

    fn build_args(&self) -> Result<Vec<String>> {
        crate::internal::cli_args::build_cli_args(&self.options)
    }

    fn build_env(&self) -> std::collections::HashMap<String, String> {
        build_process_env(process_env(), &self.options)
    }

    /// TS `ready`, refreshed: the 'exit' and stdin 'error' events that clear
    /// it in TS are polled here.
    fn refresh_ready(&mut self) -> bool {
        if self.stdin_failed.load(Ordering::SeqCst)
            || self
                .child
                .as_mut()
                .is_some_and(|child| !matches!(child.try_wait(), Ok(None)))
        {
            self.ready = false;
        }
        self.ready
    }

    /// TS `waitForExit` after stdout ends: reap the CLI, let stderr drain
    /// (TS `spawnLocalProcess` reports the exit once stderr closes, or `Sdt`
    /// after it), then fail on a non-zero exit or a signal.
    async fn finish_read(&mut self) -> Result<Option<Vec<u8>>> {
        let Some(child) = self.child.as_mut() else {
            return Ok(None);
        };
        let status = child.wait().await?;
        if !self.exited.send_replace(true) {
            notify_exit(self.options.on_process_exit.as_ref(), status);
        }
        self.ready = false;
        // The handle is polled in place (cancel-safe: a dropped read leaves
        // it in `self`) and cleared once it has completed, as a JoinHandle
        // must not be polled again after that.
        if let Some(task) = self.stderr_task.as_mut() {
            let deadline = *self
                .stderr_drain_deadline
                .get_or_insert_with(|| tokio::time::Instant::now() + STDERR_DRAIN);
            if tokio::time::timeout_at(deadline, task).await.is_ok() {
                self.stderr_task = None;
            }
        }
        let (code, signal) = exit_parts(status);
        match self.process_exit_error(code, signal.as_deref()).await {
            Some(error) => Err(error.into()),
            None => Ok(None),
        }
    }

    /// TS `getProcessExitError`, its message built as TS `sse` builds it,
    /// with its `_n` `telemetryMessage` and `errorClass`.
    async fn process_exit_error(
        &self,
        code: Option<i32>,
        signal: Option<&str>,
    ) -> Option<ProcessError> {
        let tail = self.stderr.lock().await.text.clone();
        let shown = shown_stderr_tail(&tail);
        let stderr_part = if shown.is_empty() {
            String::new()
        } else {
            format!(". stderr: {shown}")
        };
        if let Some(code) = code.filter(|code| *code != 0) {
            let hint = if crate::internal::delivery::init_deliveries(&self.options)
                .mcp_servers
                .is_some()
                && tail.contains("unknown option '--await-initialize'")
            {
                ". This SDK sends MCP servers over stdin by default (--await-initialize), which needs Claude Code 2.1.326 or newer: update the Claude Code you start, or set mcpServersDelivery: 'argv', which puts the servers' env and headers on its command line"
            } else {
                ""
            };
            return Some(ProcessError {
                metadata: ErrorMetadata::new(
                    format!("Claude Code process exited with code {code}"),
                    "process_exited_nonzero",
                )
                .boxed(),
                ..ProcessError::new(
                    format!("Claude Code process exited with code {code}{hint}{stderr_part}"),
                    Some(code),
                    shown,
                )
            });
        }
        let signal = signal?;
        Some(ProcessError {
            // Every `signal_name` matches TS's `^SIG[A-Z0-9]{1,8}$`, so TS's
            // `"unknown"` cannot occur.
            signal: Some(signal.to_string()),
            metadata: ErrorMetadata::new(
                format!("Claude Code process terminated by signal {signal}"),
                "process_killed_by_signal",
            )
            .boxed(),
            ..ProcessError::new(
                format!("Claude Code process terminated by signal {signal}{stderr_part}"),
                None,
                shown,
            )
        })
    }
}

/// The exit code, or the name of the signal that killed the CLI (Node's
/// `code` and `signal` of the `exit` event).
fn exit_parts(status: std::process::ExitStatus) -> (Option<i32>, Option<String>) {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return (None, signal_name(signal).map(str::to_string));
        }
    }
    (status.code(), None)
}

/// Node's name for a signal number (`os.constants.signals`); `None` for one
/// it has no name for.
#[cfg(unix)]
fn signal_name(signal: i32) -> Option<&'static str> {
    const NAMES: &[(i32, &str)] = &[
        (libc::SIGHUP, "SIGHUP"),
        (libc::SIGINT, "SIGINT"),
        (libc::SIGQUIT, "SIGQUIT"),
        (libc::SIGILL, "SIGILL"),
        (libc::SIGTRAP, "SIGTRAP"),
        (libc::SIGABRT, "SIGABRT"),
        (libc::SIGBUS, "SIGBUS"),
        (libc::SIGFPE, "SIGFPE"),
        (libc::SIGKILL, "SIGKILL"),
        (libc::SIGUSR1, "SIGUSR1"),
        (libc::SIGSEGV, "SIGSEGV"),
        (libc::SIGUSR2, "SIGUSR2"),
        (libc::SIGPIPE, "SIGPIPE"),
        (libc::SIGALRM, "SIGALRM"),
        (libc::SIGTERM, "SIGTERM"),
        (libc::SIGCHLD, "SIGCHLD"),
        (libc::SIGCONT, "SIGCONT"),
        (libc::SIGSTOP, "SIGSTOP"),
        (libc::SIGTSTP, "SIGTSTP"),
        (libc::SIGTTIN, "SIGTTIN"),
        (libc::SIGTTOU, "SIGTTOU"),
        (libc::SIGURG, "SIGURG"),
        (libc::SIGXCPU, "SIGXCPU"),
        (libc::SIGXFSZ, "SIGXFSZ"),
        (libc::SIGVTALRM, "SIGVTALRM"),
        (libc::SIGPROF, "SIGPROF"),
        (libc::SIGWINCH, "SIGWINCH"),
        (libc::SIGIO, "SIGIO"),
        (libc::SIGSYS, "SIGSYS"),
    ];
    NAMES
        .iter()
        .find(|(number, _)| *number == signal)
        .map(|(_, name)| *name)
}

/// What the CLI wrote to stderr, as TS `stderrTail` keeps it.
#[derive(Debug, Default)]
struct StderrTail {
    text: String,
    /// `text.length` in JS (UTF-16 code units).
    units: usize,
}

impl StderrTail {
    /// Append a decoded chunk; past twice `XM` it is redacted and cut to the
    /// last `XM` units (TS `spawnLocalProcess`).
    fn push(&mut self, chunk: &str) {
        self.text.push_str(chunk);
        self.units += chunk.encode_utf16().count();
        if self.units > 2 * STDERR_TAIL_UNITS {
            self.text = js_tail(&redact_secrets(&self.text), STDERR_TAIL_UNITS).to_string();
            self.units = self.text.encode_utf16().count();
        }
    }
}

/// TS `i_`: the last `units` UTF-16 code units of `text`, without a low
/// surrogate left over from a pair the cut split.
fn js_tail(text: &str, units: usize) -> &str {
    let mut taken = 0;
    let mut start = text.len();
    for (index, c) in text.char_indices().rev() {
        taken += c.len_utf16();
        if taken > units {
            break;
        }
        start = index;
    }
    &text[start..]
}

/// TS `shownStderrTail`: redacted, `cli_exit_cause=` lines blanked, the last
/// `XM` units, trimmed.
fn shown_stderr_tail(tail: &str) -> String {
    static EXIT_CAUSE: OnceLock<regress::Regex> = OnceLock::new();
    let exit_cause = EXIT_CAUSE.get_or_init(|| {
        regress::Regex::with_flags("^cli_exit_cause=.*$", "m").expect("a valid ECMAScript regex")
    });
    let redacted = redact_secrets(tail);
    let blanked = exit_cause.replace_all(&redacted, "");
    js_trim(js_tail(&blanked, STDERR_TAIL_UNITS)).to_string()
}

/// The stdin writer task: write each queued chunk in order, then close stdin
/// once the queue is closed and drained. A failed write marks the transport
/// not ready (TS stdin `error` handler), closes stdin and drops whatever is
/// still queued.
async fn pump_stdin(
    mut stdin: ChildStdin,
    mut queue: mpsc::UnboundedReceiver<Vec<u8>>,
    failed: Arc<AtomicBool>,
) {
    while let Some(data) = queue.recv().await {
        let result = match stdin.write_all(&data).await {
            Ok(()) => stdin.flush().await,
            Err(e) => Err(e),
        };
        if let Err(e) = result {
            tracing::debug!(
                "[ProcessTransport] stdin write failed (child likely exited): {}",
                io_error_code(&e)
            );
            failed.store(true, Ordering::SeqCst);
            return;
        }
    }
    // Closing is best effort.
    let _ = stdin.shutdown().await;
}

/// Ask the child to exit: SIGTERM on unix. TS sends no SIGTERM on Windows
/// (it only kills after `KILL_AFTER`), so this is a no-op there.
fn terminate(child: &mut Child) {
    #[cfg(unix)]
    {
        if let Some(pid) = child.id() {
            // SAFETY: `kill` has no memory-safety preconditions; the pid is
            // our own unreaped child, so it cannot have been recycled.
            unsafe {
                libc::kill(pid as libc::pid_t, libc::SIGTERM);
            }
        }
    }
    #[cfg(not(unix))]
    let _ = child;
}

/// Node's `code` for an I/O error (`ENOENT`, ...), else its text.
fn io_error_code(error: &std::io::Error) -> String {
    errno_name(error).map_or_else(|| error.to_string(), str::to_string)
}

/// Node's `code` for an I/O error, for the errors a spawn can give.
fn errno_name(error: &std::io::Error) -> Option<&'static str> {
    #[cfg(unix)]
    {
        const CODES: &[(i32, &str)] = &[
            (libc::ENOENT, "ENOENT"),
            (libc::EACCES, "EACCES"),
            (libc::EPERM, "EPERM"),
            (libc::ENOTDIR, "ENOTDIR"),
            (libc::ELOOP, "ELOOP"),
            (libc::ENAMETOOLONG, "ENAMETOOLONG"),
            (libc::EROFS, "EROFS"),
            (libc::EPIPE, "EPIPE"),
            (libc::EAGAIN, "EAGAIN"),
            (libc::ENOMEM, "ENOMEM"),
            (libc::E2BIG, "E2BIG"),
            (libc::ENOEXEC, "ENOEXEC"),
            (libc::ETXTBSY, "ETXTBSY"),
            (libc::EMFILE, "EMFILE"),
            (libc::ENFILE, "ENFILE"),
            (libc::EINVAL, "EINVAL"),
            (libc::EISDIR, "EISDIR"),
            (libc::EFAULT, "EFAULT"),
            (libc::EIO, "EIO"),
        ];
        if let Some(code) = error
            .raw_os_error()
            .and_then(|raw| CODES.iter().find(|(number, _)| *number == raw))
        {
            return Some(code.1);
        }
    }
    #[cfg(not(unix))]
    let _ = error;
    None
}

/// TS `Cdt` and the spawn branch of `nU.initialize`'s `error` handler: the
/// error for a CLI that could not be started, with its `_n` fields.
fn spawn_error(cli_path: &str, cwd: Option<&str>, error: &std::io::Error) -> ClaudeSDKError {
    let code = io_error_code(error);
    // TS `Ii`, and `tU` after the telemetry text.
    let ts_code = errno_name(error).map(str::to_string);
    let suffix = ts_code
        .as_ref()
        .map_or_else(String::new, |code| format!(" ({code})"));
    let metadata = |telemetry: String, class: &str| {
        ErrorMetadata {
            error_code: ts_code.clone(),
            ..ErrorMetadata::new(format!("{telemetry}{suffix}"), class)
        }
        .boxed()
    };
    // TS `rle`: codes that mean the path or the directory is the problem.
    if !matches!(
        code.as_str(),
        "ENOENT" | "EACCES" | "EPERM" | "ENOTDIR" | "ELOOP" | "ENAMETOOLONG" | "EROFS"
    ) {
        return CLIConnectionError {
            message: format!(
                "Failed to spawn Claude Code process: {}",
                redact_secrets(&format!("spawn {cli_path} {code}"))
            ),
            metadata: metadata(
                "Failed to spawn Claude Code process".to_string(),
                "spawn_failed",
            ),
        }
        .into();
    }
    // TS `bdt`: anything but a JS file is a native binary.
    let native = ![".js", ".mjs", ".tsx", ".ts", ".jsx"]
        .iter()
        .any(|ext| cli_path.ends_with(ext));
    let kind = if native {
        "native binary"
    } else {
        "executable"
    };
    let shown = redact_secrets(cli_path);
    if std::path::Path::new(cli_path).exists() {
        let missing_cwd = cwd.filter(|cwd| code == "ENOENT" && !std::path::Path::new(cwd).exists());
        let telemetry = match missing_cwd {
            Some(_) => {
                format!("Claude Code {kind} could not be started in a missing working directory")
            }
            None => {
                format!("Claude Code {kind} exists at the configured path but failed to launch")
            }
        };
        let message = match missing_cwd {
            Some(cwd) => format!(
                "Claude Code {kind} at {shown} exists but failed to launch. The spawn failed (ENOENT) because its working directory does not exist: {}. Check options.cwd.",
                redact_secrets(cwd)
            ),
            None if native => format!(
                "Claude Code native binary at {shown} exists but failed to launch. This usually means the binary does not match this system's libc — e.g. spawning a musl-linked binary on a glibc Linux host fails because the musl dynamic loader (/lib/ld-musl-*) is missing. Specify a matching binary with options.pathToClaudeCodeExecutable."
            ),
            None => format!("Claude Code executable at {shown} exists but failed to launch."),
        };
        return CLIConnectionError {
            message,
            metadata: metadata(telemetry, "executable_launch_failed"),
        }
        .into();
    }
    let message = if native {
        format!("Claude Code native binary not found at {shown}. Please ensure Claude Code is installed via native installer or specify a valid path with options.pathToClaudeCodeExecutable.")
    } else {
        format!("Claude Code executable not found at {shown}. Is options.pathToClaudeCodeExecutable set?")
    };
    // The message names the path already.
    CLINotFoundError {
        message,
        cli_path: None,
        metadata: metadata(
            format!("Claude Code {kind} not found at the configured path"),
            "executable_not_found",
        ),
    }
    .into()
}

/// TS `Ce`: whether an environment value turns a flag on.
pub(crate) fn env_flag(value: Option<&String>) -> bool {
    value.is_some_and(|value| matches!(js_trim(&value.to_lowercase()), "1" | "true" | "yes" | "on"))
}

/// UTF-8 decoding across chunks, as Node's `StringDecoder`: a character
/// split by a chunk boundary waits for the rest, invalid bytes become U+FFFD.
#[derive(Default)]
struct Utf8Decoder {
    pending: Vec<u8>,
}

impl Utf8Decoder {
    fn write(&mut self, chunk: &[u8]) -> String {
        self.pending.extend_from_slice(chunk);
        let mut out = String::new();
        let mut rest: &[u8] = &self.pending;
        loop {
            match std::str::from_utf8(rest) {
                Ok(text) => {
                    out.push_str(text);
                    rest = &[];
                    break;
                }
                Err(error) => {
                    let (valid, after) = rest.split_at(error.valid_up_to());
                    out.push_str(std::str::from_utf8(valid).expect("checked by from_utf8"));
                    match error.error_len() {
                        Some(len) => {
                            out.push('\u{fffd}');
                            rest = &after[len..];
                        }
                        // An incomplete character at the end: keep it.
                        None => {
                            rest = after;
                            break;
                        }
                    }
                }
            }
        }
        self.pending = rest.to_vec();
        out
    }

    fn end(&mut self) -> String {
        String::from_utf8_lossy(&std::mem::take(&mut self.pending)).into_owned()
    }
}

/// Read the CLI's stderr until EOF (TS `spawnLocalProcess`): each decoded
/// chunk goes into the tail and, when `forward`, to the callback (a panic in
/// the callback is contained to that chunk).
async fn drain_stderr<R>(
    stderr: R,
    tail: Arc<Mutex<StderrTail>>,
    callback: Option<crate::types::StderrCallback>,
    debug: bool,
) where
    R: tokio::io::AsyncRead + Unpin,
{
    let mut reader = stderr;
    let mut decoder = Utf8Decoder::default();
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let n = match reader.read(&mut chunk).await {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                tracing::debug!(
                    "[ProcessTransport] stderr read failed: {}",
                    io_error_code(&e)
                );
                break;
            }
        };
        let text = decoder.write(&chunk[..n]);
        tail.lock().await.push(&text);
        if debug {
            tracing::debug!("{text}");
        }
        if let Some(callback) = &callback {
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| callback.call(text)))
                .is_err()
            {
                tracing::debug!("stderr callback panicked; continuing");
            }
        }
    }
    tail.lock().await.push(&decoder.end());
}

/// Variables TS sets only from options (`toolConfig.askUserQuestion`'s
/// `extendedQuestions` and `optionalDescriptions`, and agent progress
/// summaries, which no option turns on); TS drops inherited values so they
/// cannot turn the options on behind the caller's back.
const HIDDEN_OPTION_ENVS: [&str; 3] = [
    "CLAUDE_CODE_QUESTION_EXTENDED",
    "CLAUDE_CODE_QUESTION_OPTIONAL_DESCRIPTIONS",
    "CLAUDE_CODE_AGENT_PROGRESS_SUMMARIES",
];

/// Whether `key` names `name` as TS compares them (`key.toUpperCase()`).
fn names(key: &str, name: &str) -> bool {
    key.to_uppercase() == name
}

/// The environment a CLI child inherits from this process (TS
/// `{...process.env}`): every UTF-8 variable except
/// `CLAUDE_AGENT_SDK_VERSION`, which TS overwrites with its own version
/// first, and [`HIDDEN_OPTION_ENVS`].
pub(crate) fn process_env() -> HashMap<String, String> {
    std::env::vars_os()
        .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
        .filter(|(key, _)| {
            key != "CLAUDE_AGENT_SDK_VERSION"
                && !HIDDEN_OPTION_ENVS.iter().any(|name| names(key, name))
        })
        .collect()
}

/// The version `cli_path --version` reports (run with the session's
/// environment), or `None` when it cannot be run, does not answer within 10
/// seconds, or prints no `MAJOR.MINOR.PATCH`.
pub(crate) async fn probe_cli_version(
    cli_path: &str,
    options: &TransportOptions,
) -> Option<(u64, u64, u64)> {
    let mut cmd = Command::new(cli_path);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env_clear()
        .envs(build_process_env(process_env(), options))
        .kill_on_drop(true);
    // Retry ETXTBSY as spawn does: a busy script must not read as "unknown".
    let mut output = None;
    for attempt in 0..=5u64 {
        match tokio::time::timeout(Duration::from_secs(10), cmd.output()).await {
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && attempt < 5 => {
                tokio::time::sleep(Duration::from_millis(10 * (attempt + 1))).await;
            }
            result => {
                output = result.ok()?.ok();
                break;
            }
        }
    }
    let output = output?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    crate::internal::cli_discovery::parse_version_prefix(stdout.trim())
}

/// The CLI's environment, as TS `vU` builds `processEnv` and
/// `nU.initialize` finishes it: `options.env` when set (it replaces
/// `inherited`), else `inherited` (from [`process_env`]), plus the SDK's
/// own variables.
fn build_process_env<I>(inherited: I, options: &TransportOptions) -> HashMap<String, String>
where
    I: IntoIterator<Item = (String, String)>,
{
    let explicit = options.env.as_ref();
    let mut env = explicit
        .cloned()
        .unwrap_or_else(|| inherited.into_iter().collect());
    let unset =
        |env: &HashMap<String, String>, key: &str| env.get(key).is_none_or(String::is_empty);

    if unset(&env, "CLAUDE_CODE_ENTRYPOINT") {
        env.insert("CLAUDE_CODE_ENTRYPOINT".into(), DEFAULT_ENTRY_POINT.into());
    }
    if unset(&env, "CLAUDE_AGENT_SDK_VERSION") {
        env.insert(
            "CLAUDE_AGENT_SDK_VERSION".into(),
            crate::TS_SDK_PARITY_VERSION.into(),
        );
    }
    if options.enable_file_checkpointing {
        env.insert(
            "CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING".into(),
            "true".into(),
        );
    }
    // The read loop waits for the CLI's `session_state_changed` "idle" and
    // drops the `sdk_host_only` frames; ask for them unless the caller chose a
    // value, in any case.
    if !env
        .keys()
        .any(|key| names(key, SDK_READS_SESSION_STATE_ENV))
    {
        env.insert(SDK_READS_SESSION_STATE_ENV.into(), "1".into());
    }
    if options.reads_startup_marks
        && !env
            .keys()
            .any(|key| names(key, SDK_READS_STARTUP_MARKS_ENV))
    {
        env.insert(SDK_READS_STARTUP_MARKS_ENV.into(), "1".into());
    }
    for (on, key) in [
        (options.oauth_refresh, "CLAUDE_CODE_SDK_HAS_OAUTH_REFRESH"),
        (
            options.host_auth_refresh,
            "CLAUDE_CODE_SDK_HAS_HOST_AUTH_REFRESH",
        ),
    ] {
        if on {
            env.insert(key.into(), "1".into());
        }
    }
    let question = options
        .tool_config
        .as_ref()
        .and_then(|config| config.ask_user_question.as_ref());
    if let Some(format) = question.and_then(|question| question.preview_format) {
        env.insert(
            "CLAUDE_CODE_QUESTION_PREVIEW_FORMAT".into(),
            format.as_env().into(),
        );
    }
    // An option that is on sets its variable; one that is off drops an
    // inherited value, while an explicit `env` is the caller's.
    let on = |flag: Option<bool>| flag == Some(true);
    for (on, name) in [
        (
            on(question.and_then(|q| q.extended_questions)),
            HIDDEN_OPTION_ENVS[0],
        ),
        (
            on(question.and_then(|q| q.optional_descriptions)),
            HIDDEN_OPTION_ENVS[1],
        ),
        // TS has no option for it: always off.
        (false, HIDDEN_OPTION_ENVS[2]),
    ] {
        if on {
            env.insert(name.into(), "1".into());
        } else if explicit.is_none() {
            env.retain(|key, _| !names(key, name));
        }
    }

    apply_otel_trace_context(
        &mut env,
        explicit.unwrap_or(&HashMap::new()),
        active_otel_trace_context(),
    );

    // Rust extension: the app label TS takes from `env` only.
    if let Some(client_app) = &options.client_app {
        env.insert(EXPLICIT_CLIENT_APP_ENV.into(), client_app.clone());
    }

    // `nU.initialize`.
    env.remove("NODE_OPTIONS");
    if env_flag(env.get("DEBUG_CLAUDE_AGENT_SDK")) {
        env.insert("DEBUG".into(), "1".into());
    } else {
        env.remove("DEBUG");
    }
    let crash_keys: Vec<String> = env
        .keys()
        .filter(|key| {
            let key = if cfg!(windows) {
                key.to_uppercase()
            } else {
                key.to_string()
            };
            key == "BUN_ENABLE_CRASH_REPORTING" || key == "BUN_CRASH_REPORT_URL"
        })
        .cloned()
        .collect();
    if !crash_keys.iter().any(|key| !env[key].is_empty()) {
        for key in crash_keys {
            if names(&key, "BUN_ENABLE_CRASH_REPORTING") {
                env.remove(&key);
            }
        }
        env.insert("BUN_ENABLE_CRASH_REPORTING".into(), "0".into());
    }

    env
}

/// TS `vU`: with an active span, the trace context replaces the inherited
/// `TRACEPARENT`/`TRACESTATE`; every injected field is set unless the
/// caller's `env` has it.
fn apply_otel_trace_context(
    env: &mut HashMap<String, String>,
    explicit_env: &HashMap<String, String>,
    carrier: HashMap<String, String>,
) {
    if carrier.contains_key("traceparent") {
        for key in ["TRACEPARENT", "TRACESTATE"] {
            if !explicit_env.contains_key(key) {
                env.remove(key);
            }
        }
    }
    for (key, value) in carrier {
        let env_key = key.to_uppercase();
        if !explicit_env.contains_key(&env_key) {
            env.insert(env_key, value);
        }
    }
}

#[cfg(feature = "otel")]
fn active_otel_trace_context() -> HashMap<String, String> {
    let mut carrier = HashMap::new();
    opentelemetry::global::get_text_map_propagator(|propagator| {
        propagator.inject(&mut carrier);
    });
    carrier
}

#[cfg(not(feature = "otel"))]
fn active_otel_trace_context() -> HashMap<String, String> {
    HashMap::new()
}

#[async_trait]
impl Transport for SubprocessCLITransport {
    async fn connect(&mut self) -> Result<()> {
        if self.child.is_some() {
            return Ok(());
        }

        let cli_path = self.resolve_cli_path()?;
        // Validate the resolved CLI before spawning it.
        crate::internal::cli_discovery::reject_windows_batch_cli(&cli_path, cfg!(windows))?;

        let mut args = self.build_args()?;
        let mut env = self.build_env();
        if self.options.args_in_environment {
            args = args_from_env(args, &mut env);
        }
        let debug = env_flag(env.get("DEBUG_CLAUDE_AGENT_SDK"));

        let mut cmd = Command::new(&cli_path);
        cmd.args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // Replace the environment wholesale: removals in build_env (such
            // as NODE_OPTIONS) must not be undone by inheritance.
            .env_clear()
            .envs(&env)
            // A transport dropped without close() must not orphan the CLI.
            .kill_on_drop(true);

        if let Some(ref cwd) = self.options.cwd {
            cmd.current_dir(cwd);
        }

        // Retry briefly on ETXTBSY ("Text file busy"): on Linux a concurrent
        // fork elsewhere in the process can transiently hold a write handle to
        // a freshly written CLI script, making exec fail until it execs/exits.
        // TS `hostSpawn ?? spawn`, timed for `onProcessSpawned`.
        let host_spawn = self.options.host_spawn.clone();
        let spawn = |cmd: &mut Command| {
            let started = std::time::Instant::now();
            let child = match &host_spawn {
                Some(spawn) => spawn.call(cmd),
                None => cmd.spawn(),
            };
            (child, started.elapsed().as_secs_f64() * 1000.0)
        };
        let (mut spawn_result, mut spawn_ms) = spawn(&mut cmd);
        for attempt in 1..=5u64 {
            match &spawn_result {
                Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                    tokio::time::sleep(std::time::Duration::from_millis(10 * attempt)).await;
                    (spawn_result, spawn_ms) = spawn(&mut cmd);
                }
                _ => break,
            }
        }
        let mut child = match spawn_result {
            Ok(child) => child,
            Err(e) => return Err(spawn_error(&cli_path, self.options.cwd.as_deref(), &e)),
        };
        if let (Some(pid), Some(callback)) = (child.id(), &self.options.on_process_spawned) {
            let info = crate::types::ProcessSpawnInfo {
                spawn_sync_ms: spawn_ms,
            };
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| callback.call(pid, info)))
                .is_err()
            {
                tracing::debug!("onProcessSpawned threw");
            }
        }

        let missing = |what: &str| {
            CLIConnectionError::new(format!("Failed to spawn Claude Code process: no {what}"))
        };
        let stdin = child.stdin.take().ok_or_else(|| missing("stdin"))?;
        let stdout = child.stdout.take().ok_or_else(|| missing("stdout"))?;
        let stderr = child.stderr.take().ok_or_else(|| missing("stderr"))?;

        self.stderr = Arc::new(Mutex::new(StderrTail::default()));
        self.stderr_drain_deadline = None;
        self.stderr_task = Some(tokio::spawn(drain_stderr(
            stderr,
            self.stderr.clone(),
            self.options.stderr.clone(),
            debug,
        )));

        let (stdin_tx, stdin_rx) = mpsc::unbounded_channel();
        self.stdin_failed = Arc::new(AtomicBool::new(false));
        self.stdin_task = Some(tokio::spawn(pump_stdin(
            stdin,
            stdin_rx,
            self.stdin_failed.clone(),
        )));
        self.child = Some(child);
        self.stdin = Some(stdin_tx);
        self.has_stdin = true;
        self.wrote_to_child = false;
        self.stdout_reader = Some(BufReader::new(stdout));
        self.stdout_decoder = StdoutDecoder::new(MAX_LINE_BYTES);
        self.ready = true;

        Ok(())
    }

    /// TS `nU.write`.
    async fn write(&mut self, data: &[u8]) -> Result<()> {
        if !self.refresh_ready() || !self.has_stdin {
            return Err(
                CLIConnectionError::new("ProcessTransport is not ready for writing").into(),
            );
        }
        let Some(stdin) = self.stdin.as_ref() else {
            tracing::debug!("[ProcessTransport] Dropping write to ended stdin stream");
            return Ok(());
        };
        // Queue the data for the writer task and return: the stdin pipe may
        // be full while the CLI is itself blocked writing stdout, and the
        // reader must keep draining stdout meanwhile.
        if stdin.send(data.to_vec()).is_err() {
            // The writer task stopped: a write failed.
            self.ready = false;
            return Err(
                CLIConnectionError::new("ProcessTransport is not ready for writing").into(),
            );
        }
        self.wrote_to_child = true;
        Ok(())
    }

    fn is_ready(&self) -> bool {
        self.ready && !self.stdin_failed.load(Ordering::SeqCst)
    }

    /// TS `nU.endInput`: what is queued is still delivered, then stdin
    /// closes; later writes are dropped.
    async fn close_input(&mut self) -> Result<()> {
        self.stdin = None;
        Ok(())
    }

    async fn read(&mut self) -> Result<Option<Vec<u8>>> {
        loop {
            if let Some(frame) = self.stdout_decoder.next_item() {
                return Ok(Some(frame));
            }

            let mut chunk = [0u8; 8192];
            let read_result = {
                let reader = self.stdout_reader.as_mut().ok_or_else(|| {
                    CLIConnectionError::new("ProcessTransport output stream not available")
                })?;
                reader.read(&mut chunk).await
            };

            match read_result {
                Ok(0) => {
                    self.stdout_decoder.finish();
                    return self.finish_read().await;
                }
                Ok(n) => self.stdout_decoder.push_bytes(&chunk[..n]),
                Err(e) => {
                    return Err(
                        CLIConnectionError::new(format!("failed reading stdout: {}", e)).into(),
                    )
                }
            }
        }
    }

    async fn close(&mut self) -> Result<()> {
        self.shutdown(false).await
    }

    async fn abort(&mut self) -> Result<()> {
        self.shutdown(true).await
    }
}

impl SubprocessCLITransport {
    /// TS `shutDown` (`close`, or `closeNow` when `now`): end stdin, then end
    /// the CLI in the background as TS's timers do. One that was sent input
    /// gets `CLOSE_GRACE` to exit on stdin EOF (so it can flush its session
    /// transcript) unless `now`; then SIGTERM, and SIGKILL `KILL_AFTER`
    /// later (Windows: SIGKILL `KILL_AFTER` after the grace). Returns once
    /// the CLI has exited or after `CLEANUP_EXIT_WAIT`, as TS
    /// `Query.performCleanup` waits on `waitForExit`.
    async fn shutdown(&mut self, now: bool) -> Result<()> {
        self.stdin = None;
        self.has_stdin = false;
        self.ready = false;
        self.stdout_reader = None;
        let stdin_task = self.stdin_task.take();
        let stderr_task = self.stderr_task.take();
        let child = self.child.take();
        let exited = Arc::clone(&self.exited);
        let quick = now || !self.wrote_to_child;
        let kill_after = self.kill_after;
        let on_exit = self.options.on_process_exit.clone();
        tokio::spawn(async move {
            let status = match child {
                Some(mut child) => end_child(&mut child, quick, kill_after).await,
                None => None,
            };
            if !exited.send_replace(true) {
                if let Some(status) = status {
                    notify_exit(on_exit.as_ref(), status);
                }
            }
            // Once the CLI is gone a pending write fails at once; don't wait
            // on a grandchild that still holds the pipe open.
            if let Some(mut task) = stdin_task {
                if tokio::time::timeout(Duration::from_millis(500), &mut task)
                    .await
                    .is_err()
                {
                    task.abort();
                }
            }
            // The pipe closes when the CLI exits; TS stops reading it `Sdt`
            // after the exit when a grandchild still holds it.
            if let Some(mut task) = stderr_task {
                if tokio::time::timeout(STDERR_DRAIN, &mut task).await.is_err() {
                    task.abort();
                }
            }
        });
        let _ = tokio::time::timeout(CLEANUP_EXIT_WAIT, cli_exited(self.exit_watch())).await;
        Ok(())
    }

    /// Resolves once the CLI has exited (or the transport was dropped
    /// without a close, which kills it). TS `waitForExit` without its error.
    pub(crate) fn exit_watch(&self) -> tokio::sync::watch::Receiver<bool> {
        self.exited.subscribe()
    }
}

/// Waits until an [`SubprocessCLITransport::exit_watch`] reports the exit.
pub(crate) async fn cli_exited(mut exit: tokio::sync::watch::Receiver<bool>) {
    let _ = exit.wait_for(|exited| *exited).await;
}

/// TS `shutDown`'s timers (`setImmediate`/`setTimeout(_dt)` then `d`), run
/// to the end: the child is reaped here, and its exit status returned.
async fn end_child(
    child: &mut Child,
    quick: bool,
    kill_after: Duration,
) -> Option<std::process::ExitStatus> {
    let grace = if quick { Duration::ZERO } else { CLOSE_GRACE };
    match child.try_wait() {
        Ok(None) => {}
        done => return done.ok().flatten(),
    }
    if let Ok(status) = tokio::time::timeout(grace, child.wait()).await {
        return status.ok();
    }
    terminate(child);
    if let Ok(status) = tokio::time::timeout(kill_after, child.wait()).await {
        return status.ok();
    }
    let _ = child.start_kill();
    child.wait().await.ok()
}

/// TS `onProcessExit`: the exit code (`None` for a signal); a panic is
/// contained, as TS catches a throw.
fn notify_exit(
    callback: Option<&crate::types::ProcessExitCallback>,
    status: std::process::ExitStatus,
) {
    if let Some(callback) = callback {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            callback.call(status.code())
        }))
        .is_err()
        {
            tracing::debug!("onProcessExit threw");
        }
    }
}

/// TS `Zoe` (`argsInEnvironment`): the flags as a JSON list in
/// `CLAUDE_CODE_ARGS_FROM_ENV` and `--args-from-env` on argv, unless the
/// JSON is over 120000 bytes or a flag holds a NUL.
fn args_from_env(args: Vec<String>, env: &mut HashMap<String, String>) -> Vec<String> {
    let json = crate::sessions::js::json_stringify(&serde_json::json!(args));
    if json.len() > 120_000 || args.iter().any(|arg| arg.contains('\0')) {
        return args;
    }
    env.insert("CLAUDE_CODE_ARGS_FROM_ENV".into(), json);
    vec!["--args-from-env".to_string()]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Expectations from TS `vU` (processEnv) and `nU.initialize`.
    #[test]
    fn process_env_follows_ts() {
        let inherited = || {
            [
                ("CLAUDECODE", "1"),
                ("CLAUDE_CODE_ENTRYPOINT", ""),
                ("PATH", "/bin"),
                ("NODE_OPTIONS", "--inspect"),
                ("DEBUG", "x"),
                ("BUN_ENABLE_CRASH_REPORTING", ""),
                ("claude_code_question_extended", "1"),
                ("CLAUDE_AGENT_SDK_DERIVED_CLIENT_APP", "outer/1"),
            ]
            .map(|(k, v)| (k.to_string(), v.to_string()))
        };
        let env = build_process_env(
            inherited(),
            &TransportOptions::from(
                &crate::types::ClaudeAgentOptions::builder()
                    .cwd("/tmp")
                    .enable_file_checkpointing(true)
                    .build(),
            ),
        );
        let mut env: Vec<_> = env.into_iter().collect();
        env.sort();
        let expected: Vec<(String, String)> = [
            ("BUN_ENABLE_CRASH_REPORTING", "0"),
            ("CLAUDECODE", "1"),
            ("CLAUDE_AGENT_SDK_DERIVED_CLIENT_APP", "outer/1"),
            ("CLAUDE_AGENT_SDK_VERSION", crate::TS_SDK_PARITY_VERSION),
            ("CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING", "true"),
            ("CLAUDE_CODE_ENTRYPOINT", "sdk-ts"),
            ("CLAUDE_CODE_SDK_READS_SESSION_STATE", "1"),
            ("PATH", "/bin"),
        ]
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .into();
        assert_eq!(env, expected);

        // An explicit env keeps the hidden-option variables; a truthy
        // DEBUG_CLAUDE_AGENT_SDK sets DEBUG; a set crash-report URL keeps
        // the reporting as it is.
        let options = crate::types::ClaudeAgentOptions::builder()
            .env(
                [
                    ("CLAUDE_CODE_QUESTION_EXTENDED", "1"),
                    ("DEBUG_CLAUDE_AGENT_SDK", " Yes "),
                    ("BUN_CRASH_REPORT_URL", "https://x"),
                ]
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .into(),
            )
            .build();
        let env = build_process_env(inherited(), &TransportOptions::from(&options));
        assert_eq!(env["CLAUDE_CODE_QUESTION_EXTENDED"], "1");
        assert_eq!(env["DEBUG"], "1");
        assert!(!env.contains_key("BUN_ENABLE_CRASH_REPORTING"));
        assert!(!env.contains_key("CLAUDECODE"));
    }

    /// TS `vU`: `toolConfig.askUserQuestion` and the auth token callbacks
    /// set variables; an option that is off drops an inherited one.
    #[test]
    fn tool_config_and_auth_callbacks_go_in_env() {
        use crate::types::{GetHostAuthTokenCallback, GetOAuthTokenCallback};
        let mut options = crate::types::ClaudeAgentOptions::builder()
            .tool_config(crate::types::ToolConfig {
                ask_user_question: Some(crate::types::AskUserQuestionConfig {
                    preview_format: Some(crate::types::QuestionPreviewFormat::Html),
                    extended_questions: Some(true),
                    optional_descriptions: Some(false),
                }),
            })
            .build();
        options.get_oauth_token = Some(GetOAuthTokenCallback::new(|_| async {
            Ok(crate::types::OAuthTokenAnswer::NoToken)
        }));
        options.get_host_auth_token = Some(GetHostAuthTokenCallback::new(|_| async {
            Ok(crate::types::HostAuthTokenAnswer::NoToken)
        }));
        let inherited = [(
            "claude_code_question_optional_descriptions".to_string(),
            "1".to_string(),
        )];
        let env = build_process_env(inherited, &TransportOptions::from(&options));
        let mut set: Vec<_> = env
            .iter()
            .filter(|(key, _)| key.to_uppercase().contains("QUESTION") || key.contains("_REFRESH"))
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect();
        set.sort();
        assert_eq!(
            set,
            [
                ("CLAUDE_CODE_QUESTION_EXTENDED", "1"),
                ("CLAUDE_CODE_QUESTION_PREVIEW_FORMAT", "html"),
                ("CLAUDE_CODE_SDK_HAS_HOST_AUTH_REFRESH", "1"),
                ("CLAUDE_CODE_SDK_HAS_OAUTH_REFRESH", "1"),
            ]
        );
    }

    /// TS `Zoe`: the flags move to `CLAUDE_CODE_ARGS_FROM_ENV` unless the
    /// JSON is over 120000 bytes or a flag holds a NUL.
    #[test]
    fn args_in_environment_moves_flags_to_env() {
        let run = |args: Vec<String>| {
            let mut env = HashMap::new();
            (args_from_env(args, &mut env), env)
        };
        let (args, env) = run(vec!["--model".into(), "é".into()]);
        assert_eq!(args, ["--args-from-env"]);
        assert_eq!(env["CLAUDE_CODE_ARGS_FROM_ENV"], r#"["--model","é"]"#);
        // `["…"]` is the flag plus 4 bytes: 120000 bytes still fit.
        let (args, env) = run(vec!["x".repeat(119_996)]);
        assert_eq!((args.len(), env.len()), (1, 1));
        for flag in ["x".repeat(119_997), "a\0b".to_string()] {
            let (args, env) = run(vec![flag.clone()]);
            assert_eq!(args, [flag]);
            assert!(env.is_empty());
        }
    }

    #[test]
    fn process_env_injects_active_otel_context() {
        let options = crate::types::ClaudeAgentOptions::builder().build();
        let transport_options = TransportOptions::from(&options);
        let mut env = build_process_env(
            [
                (
                    "TRACEPARENT".to_string(),
                    "00-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-bbbbbbbbbbbbbbbb-01".to_string(),
                ),
                ("TRACESTATE".to_string(), "vendor=stale".to_string()),
            ],
            &transport_options,
        );

        apply_otel_trace_context(
            &mut env,
            &transport_options.env.clone().unwrap_or_default(),
            HashMap::from([(
                "traceparent".to_string(),
                "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01".to_string(),
            )]),
        );

        assert_eq!(
            env.get("TRACEPARENT").map(String::as_str),
            Some("00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01")
        );
        // Replaced along with TRACEPARENT, though the context has none.
        assert_eq!(env.get("TRACESTATE"), None);
    }

    #[test]
    fn process_env_preserves_explicit_traceparent_over_otel_context() {
        let options = crate::types::ClaudeAgentOptions::builder()
            .env_var("TRACEPARENT", "custom")
            .build();
        let transport_options = TransportOptions::from(&options);
        let mut env = build_process_env(
            [("TRACEPARENT".to_string(), "ambient".to_string())],
            &transport_options,
        );

        apply_otel_trace_context(
            &mut env,
            &transport_options.env.clone().unwrap_or_default(),
            HashMap::from([("traceparent".to_string(), "active".to_string())]),
        );

        assert_eq!(env.get("TRACEPARENT").map(String::as_str), Some("custom"));
    }

    #[test]
    fn process_env_keeps_inherited_w3c_env_without_active_otel_span() {
        let options = crate::types::ClaudeAgentOptions::builder().build();
        let transport_options = TransportOptions::from(&options);
        let mut env = build_process_env(
            [
                ("TRACEPARENT".to_string(), "ambient".to_string()),
                ("TRACESTATE".to_string(), "vendor=abc".to_string()),
            ],
            &transport_options,
        );

        apply_otel_trace_context(
            &mut env,
            &transport_options.env.clone().unwrap_or_default(),
            HashMap::from([("baggage".to_string(), "user.id=123".to_string())]),
        );

        assert_eq!(env.get("TRACEPARENT").map(String::as_str), Some("ambient"));
        assert_eq!(
            env.get("TRACESTATE").map(String::as_str),
            Some("vendor=abc")
        );
        // Injected without a span too.
        assert_eq!(env.get("BAGGAGE").map(String::as_str), Some("user.id=123"));
    }

    #[test]
    fn process_env_sets_client_app() {
        let inherited = || [(EXPLICIT_CLIENT_APP_ENV.to_string(), "ambient".to_string())];

        let options = crate::types::ClaudeAgentOptions::builder()
            .env_var(EXPLICIT_CLIENT_APP_ENV, "from-env")
            .client_app("my-app/1.0.0")
            .build();
        let env = build_process_env(inherited(), &TransportOptions::from(&options));
        assert_eq!(
            env.get(EXPLICIT_CLIENT_APP_ENV).map(String::as_str),
            Some("my-app/1.0.0")
        );

        // An empty value is the opt-out and still counts as set.
        let options = crate::types::ClaudeAgentOptions::builder()
            .client_app("")
            .build();
        let env = build_process_env(inherited(), &TransportOptions::from(&options));
        assert_eq!(
            env.get(EXPLICIT_CLIENT_APP_ENV).map(String::as_str),
            Some("")
        );

        // Without the option, an inherited value passes through.
        let options = crate::types::ClaudeAgentOptions::builder().build();
        let env = build_process_env(inherited(), &TransportOptions::from(&options));
        assert_eq!(
            env.get(EXPLICIT_CLIENT_APP_ENV).map(String::as_str),
            Some("ambient")
        );
    }

    #[test]
    fn process_env_requests_sdk_frames_unless_caller_set_it() {
        let options = crate::types::ClaudeAgentOptions::builder().build();
        let env = build_process_env(Vec::new(), &TransportOptions::from(&options));
        assert_eq!(
            env.get(SDK_READS_SESSION_STATE_ENV).map(String::as_str),
            Some("1")
        );

        let options = crate::types::ClaudeAgentOptions::builder()
            .env_var("claude_code_sdk_reads_session_state", "0")
            .build();
        let env = build_process_env(Vec::new(), &TransportOptions::from(&options));
        assert_eq!(env.get(SDK_READS_SESSION_STATE_ENV), None);
        assert_eq!(
            env.get("claude_code_sdk_reads_session_state")
                .map(String::as_str),
            Some("0")
        );

        // Start-up marks only for `startup`/`prewarm`, unless the caller chose.
        let marks = "CLAUDE_CODE_SDK_READS_STARTUP_MARKS";
        let mut options = TransportOptions::from(&crate::types::ClaudeAgentOptions::default());
        assert_eq!(build_process_env(Vec::new(), &options).get(marks), None);
        options.reads_startup_marks = true;
        let env = build_process_env(Vec::new(), &options);
        assert_eq!(env.get(marks).map(String::as_str), Some("1"));
        let env = build_process_env(
            [("Claude_Code_SDK_Reads_Startup_Marks".into(), "0".into())],
            &options,
        );
        assert_eq!(env.get(marks), None);
    }

    /// TS `i_` and `shownStderrTail`.
    #[test]
    fn stderr_tail_is_cut_on_utf16_units_and_redacted() {
        assert_eq!(js_tail("ab🎉c", 3), "🎉c");
        // The cut would split the emoji's surrogate pair: its half is dropped.
        assert_eq!(js_tail("ab🎉c", 2), "c");
        assert_eq!(js_tail("abc", 0), "");
        assert_eq!(
            shown_stderr_tail(
                "\ncli_exit_cause=oom\nAuthorization: Bearer abcdefghijkl\ncli_exit_cause=x\u{2028} done \n"
            ),
            "Authorization: Bearer <token>\n\u{2028} done"
        );
        let mut tail = StderrTail::default();
        tail.push(&"x".repeat(4096));
        assert_eq!(tail.text.len(), 4096);
        tail.push("ab");
        assert_eq!(tail.text, "x".repeat(2046) + "ab");
        assert_eq!(tail.units, 2048);
    }

    /// Node `StringDecoder` ('utf8'), which TS decodes stderr with.
    #[test]
    fn utf8_decoder_holds_split_characters_and_replaces_bad_bytes() {
        let mut decoder = Utf8Decoder::default();
        let emoji = "🎉".as_bytes();
        assert_eq!(decoder.write(&emoji[..2]), "");
        assert_eq!(decoder.write(&emoji[2..]), "🎉");
        assert_eq!(decoder.write(b"a\xffb\xe2\x82"), "a\u{fffd}b");
        assert_eq!(decoder.write(b"A"), "\u{fffd}A");
        assert_eq!(decoder.write(b"\xe2"), "");
        assert_eq!(decoder.end(), "\u{fffd}");
        assert_eq!(decoder.end(), "");
    }

    fn fake_cli(body: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!(
            "claude-rust-transport-test-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("claude");
        let mut file = std::fs::File::create(&script).unwrap();
        write!(file, "#!/bin/sh\n{body}").unwrap();
        file.sync_all().unwrap();
        drop(file);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = std::fs::metadata(&script).unwrap().permissions();
            permissions.set_mode(0o755);
            std::fs::set_permissions(&script, permissions).unwrap();
        }
        (dir, script)
    }

    fn transport_for(script: &std::path::Path) -> SubprocessCLITransport {
        let options = crate::types::ClaudeAgentOptions::builder()
            .cli_path(script.to_string_lossy().to_string())
            .build();
        SubprocessCLITransport::new(TransportOptions::from(&options))
    }

    const RESULT_LINE: &str = r#"{"type":"result","subtype":"success","duration_ms":1,"duration_api_ms":1,"is_error":false,"num_turns":1,"session_id":"s"}"#;

    /// `io_loop` drops a pending `read()` whenever a command arrives; one
    /// dropped while `finish_read` waits for the stderr reader must not lose
    /// the reader, or the `ProcessError` loses its stderr tail.
    #[cfg(unix)]
    #[tokio::test]
    async fn cancelled_read_during_stderr_drain_keeps_the_stderr_tail() {
        // A background subshell holds only stderr open past the exit and
        // writes to it when the test opens `go`, inside TS's `Sdt` window.
        let (dir, script) = fake_cli(
            "here=\"$(dirname \"$0\")\"; mkfifo \"$here/go\"\n\
             (read _ < \"$here/go\"; echo 'late stderr line' >&2) >/dev/null </dev/null &\n\
             exit 3\n",
        );
        let mut transport = transport_for(&script);
        transport.connect().await.unwrap();

        let mut cancelled = 0;
        let mut released = false;
        let error = loop {
            match tokio::time::timeout(Duration::from_millis(20), transport.read()).await {
                Err(_) => {
                    cancelled += 1;
                    // Once the exit is seen, a dropped read was waiting on the drain.
                    if !released && *transport.exit_watch().borrow() {
                        std::fs::write(dir.join("go"), "go\n").unwrap();
                        released = true;
                    }
                }
                Ok(result) => break result.expect_err("a non-zero exit is an error"),
            }
            assert!(cancelled < 100, "read never finished");
        };
        assert!(released, "the read was never cancelled mid-drain");
        match error {
            ClaudeSDKError::Process(error) => {
                assert_eq!(error.exit_code, Some(3));
                assert_eq!(error.stderr, "late stderr line");
            }
            other => panic!("expected a ProcessError, got {other:?}"),
        }
        transport.close().await.unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Run a fake CLI that dumps its environment; returns the `KEY=VALUE`
    /// lines.
    #[cfg(unix)]
    async fn spawned_env(
        options: crate::types::ClaudeAgentOptions,
        dir: &std::path::Path,
    ) -> Vec<String> {
        let mut transport = SubprocessCLITransport::new(TransportOptions::from(&options));
        transport.connect().await.unwrap();
        while transport.read().await.unwrap().is_some() {}
        transport.close().await.unwrap();
        let env = std::fs::read_to_string(dir.join("env.txt")).unwrap();
        env.lines().map(str::to_string).collect()
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn explicit_env_replaces_the_inherited_environment() {
        // Only this test reads these names.
        std::env::set_var("SEI_SDK_ENV_TEST_PARENT", "inherited");
        std::env::set_var("CLAUDE_CODE_QUESTION_EXTENDED", "1");
        // As an outer SDK session sets it; process_env() drops it for every test.
        std::env::set_var("CLAUDE_AGENT_SDK_VERSION", "0.0.1-outer");
        // No PATH in the child: only absolute paths and shell builtins.
        let (dir, script) = fake_cli(&format!(
            "/usr/bin/env > \"${{0%/*}}/env.txt\"\nprintf '%s\\n' '{RESULT_LINE}'\n"
        ));
        // A bare name is found on this process's PATH before the child's
        // (empty) environment applies.
        let cli = crate::internal::cli_discovery::resolve_bare_cli_name(
            "claude",
            Some(dir.clone().into_os_string()),
            false,
        );
        assert_eq!(cli, script.to_string_lossy());
        let has = |lines: &[String], line: &str| lines.iter().any(|l| l == line);
        let has_key =
            |lines: &[String], key: &str| lines.iter().any(|l| l.starts_with(&format!("{key}=")));

        let builder = || crate::types::ClaudeAgentOptions::builder().cli_path(cli.clone());

        // Omitted: inherits, minus the variables for hidden TS options.
        let lines = spawned_env(builder().build(), &dir).await;
        assert!(
            has(&lines, "SEI_SDK_ENV_TEST_PARENT=inherited"),
            "{lines:?}"
        );
        assert!(has_key(&lines, "PATH"));
        assert!(!has_key(&lines, "CLAUDE_CODE_QUESTION_EXTENDED"));
        assert!(has(
            &lines,
            &format!("CLAUDE_AGENT_SDK_VERSION={}", crate::TS_SDK_PARITY_VERSION)
        ));

        // Explicit: replaces everything; the SDK still adds its own.
        let lines = spawned_env(
            builder()
                .env([("ONLY".to_string(), "1".to_string())].into())
                .build(),
            &dir,
        )
        .await;
        assert!(has(&lines, "ONLY=1"), "{lines:?}");
        assert!(!has_key(&lines, "SEI_SDK_ENV_TEST_PARENT"));
        assert!(!has_key(&lines, "HOME"));
        assert!(has(&lines, "CLAUDE_CODE_ENTRYPOINT=sdk-ts"));
        assert!(has(&lines, "BUN_ENABLE_CRASH_REPORTING=0"));
        assert!(has(
            &lines,
            &format!("CLAUDE_AGENT_SDK_VERSION={}", crate::TS_SDK_PARITY_VERSION)
        ));

        // Explicit and empty: still starts.
        let lines = spawned_env(builder().env(HashMap::new()).build(), &dir).await;
        assert!(!has_key(&lines, "SEI_SDK_ENV_TEST_PARENT"), "{lines:?}");

        // `env_var` starts from the inherited environment, and the caller's
        // values win over the SDK defaults.
        let lines = spawned_env(
            builder()
                .env_var("CLAUDE_CODE_ENTRYPOINT", "mine")
                .env_var("CLAUDE_AGENT_SDK_VERSION", "9")
                .build(),
            &dir,
        )
        .await;
        assert!(
            has(&lines, "SEI_SDK_ENV_TEST_PARENT=inherited"),
            "{lines:?}"
        );
        assert!(has(&lines, "CLAUDE_CODE_ENTRYPOINT=mine"));
        assert!(has(&lines, "CLAUDE_AGENT_SDK_VERSION=9"));
        assert!(!has_key(&lines, "CLAUDE_CODE_QUESTION_EXTENDED"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// TS passes each decoded stderr chunk to `stderr` as it is, and pipes
    /// stderr without a callback too (the CLI's stderr never reaches ours).
    #[cfg(unix)]
    #[tokio::test]
    async fn stderr_callback_receives_the_raw_text() {
        use std::sync::{Arc, Mutex};

        let (dir, script) = fake_cli(&format!(
            "printf 'diagnostic line  \\n\\n' >&2\nprintf '%s\\n' '{RESULT_LINE}'\n"
        ));

        let chunks = Arc::new(Mutex::new(Vec::<String>::new()));
        let captured = chunks.clone();
        let options = crate::types::ClaudeAgentOptions::builder()
            .cli_path(script.to_string_lossy().to_string())
            .stderr(move |chunk| captured.lock().unwrap().push(chunk))
            .build();
        let mut transport = SubprocessCLITransport::new(TransportOptions::from(&options));

        transport.connect().await.unwrap();
        while transport.read().await.unwrap().is_some() {}
        transport.close().await.unwrap();

        assert_eq!(chunks.lock().unwrap().concat(), "diagnostic line  \n\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn stderr_reader_survives_a_panicking_callback() {
        let callback = crate::types::StderrCallback::new(|_| panic!("callback failure"));
        let tail = Arc::new(Mutex::new(StderrTail::default()));
        drain_stderr(&b"boom\n"[..], tail.clone(), Some(callback), false).await;
        assert_eq!(tail.lock().await.text, "boom\n");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn nonzero_exit_errors_as_ts_get_process_exit_error() {
        let (dir, script) = fake_cli("exit 3\n");
        let mut transport = transport_for(&script);
        transport.connect().await.unwrap();
        match transport.read().await.unwrap_err() {
            ClaudeSDKError::Process(process) => {
                assert_eq!(process.message, "Claude Code process exited with code 3");
                assert_eq!(process.exit_code, Some(3));
                assert_eq!(process.stderr, "");
                assert_eq!(
                    process.metadata,
                    ErrorMetadata::new(
                        "Claude Code process exited with code 3",
                        "process_exited_nonzero"
                    )
                    .boxed()
                );
            }
            other => panic!("unexpected error: {other:?}"),
        }
        // The exit made it not ready.
        let err = transport.write(b"{}\n").await.unwrap_err();
        assert_eq!(err.to_string(), "ProcessTransport is not ready for writing");
        transport.close().await.unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        let (dir, script) = fake_cli("printf 'boom\\n' >&2\nexit 4\n");
        let mut transport = transport_for(&script);
        transport.connect().await.unwrap();
        match transport.read().await.unwrap_err() {
            ClaudeSDKError::Process(process) => {
                assert_eq!(
                    process.message,
                    "Claude Code process exited with code 4. stderr: boom"
                );
                assert_eq!(process.stderr, "boom");
            }
            other => panic!("unexpected error: {other:?}"),
        }
        // A second read after the error and close() must not re-poll the
        // finished stderr task.
        let _ = transport.read().await;
        transport.close().await.unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        let (dir, script) = fake_cli("kill -9 $$\n");
        let mut transport = transport_for(&script);
        transport.connect().await.unwrap();
        match transport.read().await.unwrap_err() {
            ClaudeSDKError::Process(process) => {
                assert_eq!(process.exit_code, None);
                assert_eq!(
                    process.message,
                    "Claude Code process terminated by signal SIGKILL"
                );
                assert_eq!(
                    process.metadata,
                    ErrorMetadata::new(
                        "Claude Code process terminated by signal SIGKILL",
                        "process_killed_by_signal"
                    )
                    .boxed()
                );
            }
            other => panic!("unexpected error: {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// TS `shutDown`: a CLI that was sent input gets `_dt` to exit on stdin
    /// EOF; one that was sent nothing is signalled at once.
    #[cfg(unix)]
    #[tokio::test]
    async fn close_signals_at_once_unless_the_cli_was_sent_input() {
        let body = "d=\"$(dirname \"$0\")\"\ntrap 'echo term > \"$d/term\"; exit 0' TERM\nprintf '{}\\n'\ncat > /dev/null\nsleep 0.2\necho eof > \"$d/eof\"\n";
        for wrote in [true, false] {
            let (dir, script) = fake_cli(body);
            let mut transport = transport_for(&script);
            transport.connect().await.unwrap();
            // The trap is set once the CLI has printed.
            transport.read().await.unwrap();
            if wrote {
                transport.write(b"{}\n").await.unwrap();
            }
            transport.close().await.unwrap();
            assert_eq!(dir.join("eof").exists(), wrote);
            assert_eq!(dir.join("term").exists(), !wrote);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn close_escalates_to_sigterm_then_sigkill() {
        // Ignores SIGTERM: SIGKILL ends it.
        let (dir, script) =
            fake_cli("trap '' TERM\nprintf '{}\\n'\nwhile true; do sleep 0.05; done\n");
        let mut transport = transport_for(&script);
        transport.set_kill_after(Duration::from_millis(300));
        transport.connect().await.unwrap();
        transport.read().await.unwrap();
        let started = std::time::Instant::now();
        transport.close().await.unwrap();
        assert!(started.elapsed() >= Duration::from_millis(300));
        assert!(started.elapsed() < Duration::from_secs(3));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// TS `shutDown` and `Query.performCleanup`: close waits at most 2 s for
    /// the exit; SIGTERM (at the 2 s grace) and SIGKILL follow in the
    /// background.
    #[cfg(unix)]
    #[tokio::test]
    async fn close_returns_after_the_exit_wait_and_kills_in_the_background() {
        let (dir, script) =
            fake_cli("trap '' TERM\nprintf '{}\\n'\nwhile true; do sleep 0.05; done\n");
        let mut transport = transport_for(&script);
        transport.set_kill_after(Duration::from_millis(1000));
        transport.connect().await.unwrap();
        transport.read().await.unwrap();
        transport.write(b"{}\n").await.unwrap();
        let exit = transport.exit_watch();
        let started = std::time::Instant::now();
        transport.close().await.unwrap();
        let closed = started.elapsed();
        assert!(
            closed >= Duration::from_millis(1900) && closed < Duration::from_millis(2800),
            "{closed:?}"
        );
        assert!(!*exit.borrow(), "the CLI ignores SIGTERM until SIGKILL");
        tokio::time::timeout(Duration::from_secs(5), cli_exited(exit))
            .await
            .expect("SIGKILL ends it");
        assert!(started.elapsed() >= Duration::from_millis(2900));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn writes_return_before_the_cli_reads_and_are_flushed_in_order_before_eof() {
        // Reads nothing for a while, then copies stdin up to EOF.
        let (dir, script) = fake_cli("sleep 1\ncat > \"$(dirname \"$0\")/stdin.txt\"\n");
        let mut transport = transport_for(&script);
        transport.connect().await.unwrap();

        // Far past the pipe buffer: a synchronous write would block until
        // the CLI starts reading.
        let mut big = vec![b'a'; 3 * 1024 * 1024];
        big.push(b'\n');
        tokio::time::timeout(Duration::from_millis(500), async {
            transport.write(&big).await.unwrap();
            transport.write(b"last\n").await.unwrap();
            transport.close_input().await.unwrap();
            // TS `write` drops data for an ended stdin.
            transport.write(b"dropped\n").await.unwrap();
        })
        .await
        .expect("write and close_input only queue");
        assert!(transport.is_ready());

        assert_eq!(transport.read().await.unwrap(), None);
        transport.close().await.unwrap();
        let written = std::fs::read(dir.join("stdin.txt")).unwrap();
        assert_eq!(written.len(), big.len() + 5);
        assert!(written.starts_with(&big));
        assert!(written.ends_with(b"\nlast\n"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A write that fails after it returned makes the transport not ready
    /// (TS stdin `error` handler); ending input stays quiet.
    #[cfg(unix)]
    #[tokio::test]
    async fn failed_stdin_write_makes_the_transport_not_ready() {
        // Closes stdin but keeps running, so writes fail with EPIPE.
        let (dir, script) = fake_cli("exec 0<&-\nprintf '{\"type\":\"ready\"}\\n'\nexec sleep 5\n");
        let mut transport = transport_for(&script);
        transport.set_kill_after(Duration::from_millis(200));
        transport.connect().await.unwrap();
        assert_eq!(
            transport.read().await.unwrap().unwrap(),
            br#"{"type":"ready"}"#
        );

        // Keep writing: a write can still land while a sibling test's
        // forked child briefly holds a copy of the pipe's read end.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while transport.is_ready() {
            assert!(tokio::time::Instant::now() < deadline, "write never failed");
            // It may fail as "not ready" once the failure has landed.
            let _ = transport.write(b"{}\n").await;
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let err = transport.write(b"{}\n").await.unwrap_err();
        assert_eq!(err.to_string(), "ProcessTransport is not ready for writing");
        transport.close_input().await.unwrap();
        transport.close().await.unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// TS `Cdt`.
    #[tokio::test]
    async fn connect_error_messages() {
        let options = crate::types::ClaudeAgentOptions::builder()
            .cli_path("/definitely/not/a/claude")
            .build();
        let mut transport = SubprocessCLITransport::new(TransportOptions::from(&options));
        // Expected `_n` fields: TS `Cdt` and `tU` run in node on the same
        // spawn failures.
        let error = transport.connect().await.unwrap_err();
        assert_eq!(
            (
                error.error_class(),
                error.telemetry_message(),
                error.error_code()
            ),
            (
                Some("executable_not_found"),
                Some("Claude Code native binary not found at the configured path (ENOENT)"),
                Some("ENOENT")
            )
        );
        match error {
            ClaudeSDKError::CLINotFound(err) => assert_eq!(
                err.to_string(),
                "Claude Code native binary not found at /definitely/not/a/claude. Please ensure Claude Code is installed via native installer or specify a valid path with options.pathToClaudeCodeExecutable."
            ),
            other => panic!("unexpected error: {other:?}"),
        }

        let (dir, script) = fake_cli("exit 0\n");
        let cli = script.to_string_lossy().to_string();
        let options = crate::types::ClaudeAgentOptions::builder()
            .cli_path(cli.clone())
            .cwd("/definitely/not/a/dir")
            .build();
        let mut transport = SubprocessCLITransport::new(TransportOptions::from(&options));
        let error = transport.connect().await.unwrap_err();
        assert_eq!(
            error.to_string(),
            format!("Claude Code native binary at {cli} exists but failed to launch. The spawn failed (ENOENT) because its working directory does not exist: /definitely/not/a/dir. Check options.cwd.")
        );
        assert!(error.is_connection_error());
        assert_eq!(
            (error.error_class(), error.telemetry_message(), error.error_code()),
            (
                Some("executable_launch_failed"),
                Some("Claude Code native binary could not be started in a missing working directory (ENOENT)"),
                Some("ENOENT")
            )
        );

        // A file without the execute bit: EACCES.
        #[cfg(unix)]
        {
            let plain = dir.join("not-executable");
            std::fs::write(&plain, "").unwrap();
            let options = crate::types::ClaudeAgentOptions::builder()
                .cli_path(plain.to_string_lossy().to_string())
                .build();
            let mut transport = SubprocessCLITransport::new(TransportOptions::from(&options));
            let error = transport.connect().await.unwrap_err();
            assert_eq!(
                (error.error_class(), error.telemetry_message(), error.error_code()),
                (
                    Some("executable_launch_failed"),
                    Some("Claude Code native binary exists at the configured path but failed to launch (EACCES)"),
                    Some("EACCES")
                )
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
