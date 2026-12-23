//! Background control-protocol runtime (the TS `Query` internals).
//!
//! Once connected, a session is driven by two tasks:
//!
//! * the **I/O task** owns the [`Transport`]. It reads stdout frames and
//!   executes write / end-input / close commands sent over a channel, so the
//!   SDK can write (prompts, control responses, control requests) while a
//!   read is pending. Commands take priority over reading; a pending
//!   `read()` is dropped when a command arrives, which is why
//!   [`Transport::read`] must be cancel-safe. Nothing is read while a
//!   command runs, so [`Transport::write`] and [`Transport::close_input`]
//!   must only queue their work, never wait for the CLI to consume it: a CLI
//!   blocked writing a full stdout pipe would otherwise never read the stdin
//!   the SDK is blocked writing. The subprocess transport hands stdin to its
//!   own writer task, so stdout keeps draining during a large write.
//! * the **router task** routes every frame: `control_response` frames
//!   complete the matching pending request, each `control_request` is
//!   answered in its own task (so a slow hook or tool never stalls the
//!   reader, and `control_cancel_request` can signal it), `transcript_mirror`
//!   frames go to the session-store batcher, and every other frame is parsed
//!   and queued for the consumer as soon as it arrives.
//!
//! The router also tracks when the *run* is over (results, session state,
//! background tasks, the run-end ceiling), which decides when stdin may be
//! closed for one-shot queries and streamed prompts.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use futures::{FutureExt, Stream, StreamExt};
use serde_json::{Map, Value};
use tokio::sync::{mpsc, oneshot, watch, Notify};
use tokio::task::{AbortHandle, JoinHandle};

use crate::alpha::StartupHooks;
use crate::error::{
    CLIConnectionError, CLIJSONDecodeError, ClaudeSDKError, ErrorResultTracker, MessageParseError,
    Result,
};
use crate::internal::cli_discovery::ClaudeVersionCheck;
use crate::internal::control::{
    control_error_response_payload, control_request_payload, control_request_response,
    control_timeout_error, initialize_request, new_request_id, parse_control_response,
    request_subtype, ControlCallbacks,
};
use crate::internal::parser::parse_message_value;
use crate::internal::transcript_mirror::TranscriptMirrorBatcher;
use crate::internal::transport::Transport;
use crate::types::hooks::check_initialize_response_hook_on_failure;
use crate::types::{AbortSignal, ClaudeAgentOptions, Message, TERMINAL_TASK_STATUSES};
use claude_codes::ClaudeOutput;

type JsonMap = Map<String, Value>;

/// A stream of parsed SDK messages. Errors are yielded in place; a fatal
/// reader error (process failure, [`crate::ResultError`], corrupt stdout) is
/// the last item.
pub type MessageStream = futures::stream::BoxStream<'static, Result<Message>>;

/// Task types whose completion runs a follow-up turn, and which therefore may
/// still need the control channel after the turn's result frame.
const DEFERRING_TASK_TYPES: [&str; 2] = ["local_agent", "local_workflow"];

const RUN_END_CEILING_ENV: &str = "CLAUDE_CODE_PRINT_BG_WAIT_CEILING_MS";
/// The CLI's default wait for background work once stdin is closed.
pub(crate) const DEFAULT_RUN_END_CEILING_MS: u64 = 600_000;
/// The longest ceiling honored (~24.8 days): the largest 32-bit signed millisecond timer.
const MAX_RUN_END_CEILING_MS: u64 = (1 << 31) - 1;

/// Read `CLAUDE_CODE_PRINT_BG_WAIT_CEILING_MS` as the CLI will see it:
/// from `options.env` when set (it replaces the process env), else the
/// process env; `0` means no limit; anything that is not a non-negative
/// integer means the 10-minute default.
pub(crate) fn run_end_ceiling_ms(options_env: Option<&HashMap<String, String>>) -> u64 {
    let raw = match options_env {
        Some(env) => env.get(RUN_END_CEILING_ENV).cloned(),
        None => std::env::var(RUN_END_CEILING_ENV).ok(),
    };
    let Some(raw) = raw else {
        return DEFAULT_RUN_END_CEILING_MS;
    };
    match raw.trim().parse::<i128>() {
        Ok(value) if value >= 0 => u64::try_from(value).unwrap_or(u64::MAX),
        _ => DEFAULT_RUN_END_CEILING_MS,
    }
}

/// What a session runtime is configured with.
pub(crate) struct RuntimeConfig {
    pub callbacks: ControlCallbacks,
    pub transcript_mirror: Option<TranscriptMirrorBatcher>,
    pub version_check: Option<ClaudeVersionCheck>,
    pub run_end_ceiling_ms: u64,
    pub verbatim_prompts: bool,
    /// TS `allowsCredentialFrames`: `update_environment_variables` items of
    /// a prompt stream are written, not skipped.
    pub allows_credential_frames: bool,
    /// SDK MCP servers, hooks, `can_use_tool`, `on_elicitation`,
    /// `on_user_dialog` or an auth token callback are configured: the CLI
    /// may send control requests that need a reply, so stdin stays open
    /// until the run ends.
    pub bidirectional: bool,
    /// Fed the SessionStart/Setup hooks the CLI reports while it has a
    /// receiver (`startup`'s timeout accounting).
    pub startup_hooks: Option<Arc<watch::Sender<StartupHooks>>>,
    /// The first initialize's `sdkMcpServerManifests` (see
    /// [`RuntimeConfig::capture_sdk_mcp_manifests`]).
    pub sdk_mcp_server_manifests: Option<JsonMap>,
}

impl RuntimeConfig {
    /// `default_transport` enables the version check the subprocess
    /// transport performs (it does not apply to custom transports).
    /// `cli_version`: from [`resolve_deliveries`](crate::internal::delivery::resolve_deliveries).
    pub(crate) fn from_options(
        options: &ClaudeAgentOptions,
        default_transport: bool,
        cli_version: Option<crate::internal::delivery::Version>,
    ) -> Self {
        // TS `vU` warns for `sessionStore` with `spawnClaudeCodeProcess`.
        if !default_transport && options.session_store.is_some() {
            tracing::warn!(
                "sessionStore with custom spawnClaudeCodeProcess: ensure the subprocess \
                 CLAUDE_CONFIG_DIR matches the parent (same path, same separators) or \
                 transcript_mirror frames will be dropped."
            );
        }
        let mut callbacks = ControlCallbacks::from_options(options);
        callbacks.allow_without_updated_input = cli_version
            .is_some_and(|v| v >= crate::internal::delivery::ALLOW_WITHOUT_UPDATED_INPUT_MIN);
        Self {
            callbacks,
            transcript_mirror: TranscriptMirrorBatcher::from_options(options),
            version_check: default_transport.then(|| ClaudeVersionCheck::from_options(options)),
            run_end_ceiling_ms: run_end_ceiling_ms(options.env.as_ref()),
            verbatim_prompts: options.verbatim_prompts,
            // TS `vU`: only an explicit `env` naming Claude Desktop.
            allows_credential_frames: options
                .env
                .as_ref()
                .and_then(|env| env.get("CLAUDE_CODE_ENTRYPOINT"))
                .is_some_and(|entry| entry == "claude-desktop" || entry == "claude-desktop-3p"),
            // TS `hasBidirectionalNeeds`.
            bidirectional: !options.sdk_mcp_servers.is_empty()
                || !options.hooks.is_empty()
                || options.can_use_tool.is_some()
                || options.on_elicitation.is_some()
                || options.on_user_dialog.is_some()
                || options.get_oauth_token.is_some()
                || options.get_host_auth_token.is_some(),
            startup_hooks: None,
            sdk_mcp_server_manifests: None,
        }
    }

    /// TS `ph.initialize({first: true})`: capture the in-process servers'
    /// handshakes for the first initialize, as TS does before writing it.
    pub(crate) async fn capture_sdk_mcp_manifests(&mut self) {
        self.sdk_mcp_server_manifests =
            crate::internal::sdk_mcp::capture_manifests(&self.callbacks.sdk_mcp_servers).await;
    }
}

/// Items queued for the message consumer.
#[allow(clippy::large_enum_variant)] // moved through a channel, never copied
enum StreamItem {
    Message(Message),
    /// A known message type that failed to parse; the stream goes on
    /// (a response stream ends after a malformed `result`).
    ParseError {
        error: ClaudeSDKError,
        is_result: bool,
    },
    /// The reader failed; nothing follows.
    Fatal(ClaudeSDKError),
}

enum ReadEvent {
    Frame(Vec<u8>),
    Eof,
    Error(ClaudeSDKError),
}

enum IoCommand {
    Write {
        data: Vec<u8>,
        reply: oneshot::Sender<Result<()>>,
    },
    EndInput {
        reply: oneshot::Sender<Result<()>>,
    },
    Close {
        /// `false` when the consumer abandoned the session: the transport
        /// is aborted instead of closed gracefully.
        graceful: bool,
        reply: oneshot::Sender<Result<()>>,
    },
}

/// An `anyio.Event`: once set, every current and future waiter wakes.
#[derive(Default)]
struct Event {
    set: AtomicBool,
    notify: Notify,
}

impl Event {
    fn set(&self) {
        self.set.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    fn is_set(&self) -> bool {
        self.set.load(Ordering::SeqCst)
    }

    async fn wait(&self) {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.is_set() {
                return;
            }
            notified.await;
        }
    }
}

/// When the run is over.
struct RunState {
    result_received: bool,
    /// The CLI's latest `session_state_changed` state; `None` while it sends
    /// none (or sends `null`).
    session_state: Option<Value>,
    turn_in_progress: bool,
    /// stdin is closed or the reader is gone: the run stays ended.
    run_final: bool,
    /// Started-but-not-finished deferring tasks.
    inflight_tasks: HashSet<String>,
    /// Replaced by a fresh event when work reopens an ended run; a waiter
    /// woken by the old one still proceeds.
    run_ended: Arc<Event>,
    ceiling_generation: u64,
    ceiling_task: Option<AbortHandle>,
}

impl RunState {
    fn new() -> Self {
        Self {
            result_received: false,
            session_state: None,
            turn_in_progress: false,
            run_final: false,
            inflight_tasks: HashSet::new(),
            run_ended: Arc::new(Event::default()),
            ceiling_generation: 0,
            ceiling_task: None,
        }
    }

    fn state_is(&self, state: &str) -> bool {
        self.session_state.as_ref().and_then(Value::as_str) == Some(state)
    }

    fn state_is_none_or_idle(&self) -> bool {
        self.session_state.is_none() || self.state_is("idle")
    }

    fn clear_ceiling(&mut self) {
        self.ceiling_generation += 1;
        if let Some(task) = self.ceiling_task.take() {
            task.abort();
        }
    }

    fn end_run(&mut self) {
        self.clear_ceiling();
        self.run_ended.set();
    }

    fn maybe_end_run(&mut self) {
        if !self.inflight_tasks.is_empty() {
            tracing::debug!(
                "Turn ended with {} task(s) in flight; keeping stdin open",
                self.inflight_tasks.len()
            );
            return;
        }
        self.end_run();
    }

    fn reopen_run(&mut self) {
        if self.run_ended.is_set() && !self.run_final {
            self.run_ended = Arc::new(Event::default());
        }
    }

    /// Track background task start and end from task messages.
    fn track_task_lifecycle(&mut self, message: &Value) {
        let Some(task_id) = message.get("task_id").and_then(truthy_key) else {
            return;
        };
        match message.get("subtype").and_then(Value::as_str) {
            Some("task_started") => {
                let task_type = message.get("task_type").and_then(Value::as_str);
                if task_type.is_some_and(|t| DEFERRING_TASK_TYPES.contains(&t)) {
                    self.inflight_tasks.insert(task_id);
                }
            }
            Some("task_notification") => {
                self.inflight_tasks.remove(&task_id);
            }
            Some("task_updated") => {
                let status = message
                    .get("patch")
                    .and_then(Value::as_object)
                    .and_then(|patch| patch.get("status"))
                    .and_then(Value::as_str);
                if status.is_some_and(|s| TERMINAL_TASK_STATUSES.contains(&s)) {
                    self.inflight_tasks.remove(&task_id);
                }
            }
            _ => {}
        }
    }
}

/// A truthy JSON value as a set key (task ids are strings in practice).
fn truthy_key(value: &Value) -> Option<String> {
    match value {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Null | Value::Bool(false) | Value::String(_) => None,
        Value::Number(n) if n.as_f64() == Some(0.0) => None,
        Value::Array(a) if a.is_empty() => None,
        Value::Object(o) if o.is_empty() => None,
        other => Some(other.to_string()),
    }
}

struct PendingRequest {
    subtype: String,
    tx: oneshot::Sender<Result<JsonMap>>,
}

/// A control request from the CLI that is being answered (TS
/// `cancelControllers`). A second delivery of an id in this table (a
/// `reinitialize` replay) is skipped. Entries leave on completion,
/// cancellation and close.
struct InflightRequest {
    task: AbortHandle,
    /// Fires the handler's [`AbortSignal`].
    abort: watch::Sender<bool>,
}

impl InflightRequest {
    /// Fire the handler's signal (TS `AbortController.abort()`), then stop it.
    fn abort(self) {
        self.abort.send_replace(true);
        self.task.abort();
    }

    /// TS `handleControlCancelRequest`: fire the handler's signal only. The
    /// handler keeps running and its answer is still written; close stops it.
    fn cancel(self, shared: &Shared) {
        self.abort.send_replace(true);
        shared.keep_until_close(self.task);
    }
}

/// State shared by the runtime handle, the router and the handler tasks.
pub(crate) struct Shared {
    callbacks: Arc<ControlCallbacks>,
    cmd_tx: mpsc::UnboundedSender<IoCommand>,
    pending: Mutex<HashMap<String, PendingRequest>>,
    /// Set (before `pending` is drained) once the router exits, so a request
    /// registered afterwards fails at once instead of timing out.
    reader_done: AtomicBool,
    inflight_requests: Mutex<HashMap<String, InflightRequest>>,
    background: Mutex<Vec<AbortHandle>>,
    /// The `commands` of the latest `commands_changed` system message.
    latest_commands: Mutex<Option<Value>>,
    run: Mutex<RunState>,
    closed: AtomicBool,
    /// Set once the CLI process has exited (or the transport is closed).
    exited: Arc<Event>,
    bidirectional: bool,
    ceiling_ms: u64,
    verbatim_prompts: bool,
    allows_credential_frames: bool,
    /// TS `hasWarnedOfSkippedUpdate`, `warnedOfHistoryItem`.
    warned_of_skipped_update: AtomicBool,
    warned_of_history_item: AtomicBool,
    /// TS `refusal`: ends the message stream in place of its own end.
    refusal: Mutex<Option<ClaudeSDKError>>,
    startup_hooks: Option<Arc<watch::Sender<StartupHooks>>>,
    /// TS `cleanupCause`: the error the session ended with, if any.
    cleanup_cause: Mutex<Option<ClaudeSDKError>>,
    /// TS `this.initialization`: the initialize outcome, `None` while owed.
    initialization: watch::Sender<Option<Result<JsonMap>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn not_ready_error() -> ClaudeSDKError {
    CLIConnectionError::new("ProcessTransport is not ready for writing").into()
}

impl Shared {
    /// The live in-process MCP server table (`set_mcp_servers`).
    pub(crate) fn sdk_mcp_servers(&self) -> &crate::internal::sdk_mcp::SdkMcpTable {
        &self.callbacks.sdk_mcp_servers
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// Apply `verbatim_prompts` to an outgoing user message.
    pub(crate) fn stamp(&self, mut message: Value) -> Value {
        if self.verbatim_prompts {
            if let Value::Object(map) = &mut message {
                map.insert("client_composed".to_string(), Value::Bool(true));
            }
        }
        message
    }

    fn enqueue_write(&self, data: Vec<u8>) -> Result<oneshot::Receiver<Result<()>>> {
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(IoCommand::Write { data, reply })
            .map_err(|_| not_ready_error())?;
        Ok(rx)
    }

    /// Write one JSON value as a line.
    pub(crate) async fn write_json(&self, value: &Value) -> Result<()> {
        let mut data = serde_json::to_vec(value)?;
        data.push(b'\n');
        let rx = self.enqueue_write(data)?;
        rx.await.map_err(|_| not_ready_error())?
    }

    /// Close stdin.
    pub(crate) async fn end_input(&self) -> Result<()> {
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(IoCommand::EndInput { reply })
            .map_err(|_| not_ready_error())?;
        rx.await.map_err(|_| not_ready_error())?
    }

    fn begin_control_request(&self, request: Value) -> Result<PendingCall> {
        let subtype = request_subtype(&request);
        let request_id = new_request_id();
        let (tx, response) = oneshot::channel();
        lock(&self.pending).insert(
            request_id.clone(),
            PendingRequest {
                subtype: subtype.clone(),
                tx,
            },
        );
        let fail = |error| {
            lock(&self.pending).remove(&request_id);
            error
        };
        if self.reader_done.load(Ordering::SeqCst) {
            return Err(fail(query_closed_error()));
        }
        let mut data = serde_json::to_vec(&control_request_payload(&request_id, request))
            .map_err(|e| fail(e.into()))?;
        data.push(b'\n');
        let written = self.enqueue_write(data).map_err(fail)?;
        Ok(PendingCall {
            request_id,
            subtype,
            written,
            response,
        })
    }

    /// Wait for the response, up to `timeout` (`None`: until it comes or the
    /// session ends, as TS). A wait that stops early (a timeout, or the
    /// caller dropping the future) forgets the request and sends
    /// `control_cancel_request` for it, as TS does on abort.
    async fn finish_control_request(
        &self,
        call: PendingCall,
        timeout: Option<Duration>,
    ) -> Result<JsonMap> {
        let PendingCall {
            request_id,
            subtype,
            written,
            response,
        } = call;
        let _cancel = CancelOnDrop {
            shared: self,
            request_id: &request_id,
        };
        let wait = async {
            match written.await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => return Err(error),
                Err(_) => return Err(not_ready_error()),
            }
            match response.await {
                Ok(result) => result,
                Err(_) => Err(query_closed_error()),
            }
        };
        match timeout {
            Some(timeout) => tokio::time::timeout(timeout, wait)
                .await
                .unwrap_or_else(|_| Err(control_timeout_error(&subtype))),
            None => wait.await,
        }
    }

    /// Send a control request and wait for its response (see
    /// [`Self::finish_control_request`] for `timeout`).
    pub(crate) async fn send_control_request(
        &self,
        request: Value,
        timeout: Option<Duration>,
    ) -> Result<JsonMap> {
        let call = self.begin_control_request(request)?;
        self.finish_control_request(call, timeout).await
    }

    /// Write a control request now; the returned future waits for its
    /// response without borrowing the runtime. Dropped unpolled, it leaves
    /// the request unanswered and sends no cancel.
    pub(crate) fn start_control_request(
        self: &Arc<Self>,
        request: Value,
    ) -> impl Future<Output = Result<JsonMap>> + Send + 'static {
        let call = self.begin_control_request(request);
        let shared = Arc::clone(self);
        async move { shared.finish_control_request(call?, None).await }
    }

    /// Resolves once the CLI process has exited, or the transport is closed.
    pub(crate) fn exited(&self) -> impl Future<Output = ()> + Send + 'static {
        let exited = Arc::clone(&self.exited);
        async move { exited.wait().await }
    }

    /// Close the transport (stdin EOF, then SIGTERM/SIGKILL) from a holder
    /// that does not own the runtime; a later runtime close is a no-op.
    pub(crate) async fn close_transport(&self) -> Result<()> {
        let (reply, rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(IoCommand::Close {
                graceful: true,
                reply,
            })
            .is_err()
        {
            return Ok(());
        }
        rx.await.unwrap_or(Ok(()))
    }

    /// Restart the run-end ceiling.
    fn arm_ceiling(self: &Arc<Self>, run: &mut RunState) {
        run.clear_ceiling();
        if self.ceiling_ms == 0
            || run.run_ended.is_set()
            || run.run_final
            || self.is_closed()
            || run.turn_in_progress
            || !self.bidirectional
        {
            return;
        }
        let generation = run.ceiling_generation;
        let millis = self.ceiling_ms.min(MAX_RUN_END_CEILING_MS);
        let shared = Arc::clone(self);
        let task = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(millis)).await;
            let mut run = lock(&shared.run);
            if run.ceiling_generation != generation {
                return;
            }
            run.ceiling_task = None;
            if !run.inflight_tasks.is_empty() {
                tracing::debug!(
                    "No 'idle' {millis}ms after the last result, but {} tracked task(s) \
                     still in flight; keeping stdin open",
                    run.inflight_tasks.len()
                );
                return;
            }
            tracing::debug!("No 'idle' {millis}ms after the last result; ending the run");
            run.end_run();
        });
        run.ceiling_task = Some(task.abort_handle());
    }

    /// Re-arm the run-end ceiling between turns.
    fn rearm_ceiling_between_turns(self: &Arc<Self>, run: &mut RunState) {
        if run.result_received && !run.state_is_none_or_idle() && !run.state_is("requires_action") {
            self.arm_ceiling(run);
        }
    }

    /// Record a `session_state_changed` state.
    fn on_session_state(self: &Arc<Self>, run: &mut RunState, state: Option<&Value>) {
        run.session_state = state.filter(|state| !state.is_null()).cloned();
        if run.state_is("idle") {
            if run.result_received {
                run.maybe_end_run();
            }
            return;
        }
        run.reopen_run();
        if run.state_is("requires_action") {
            run.clear_ceiling();
        } else {
            self.rearm_ceiling_between_turns(run);
        }
    }

    /// Wait for the end of the run (when bidirectional), then close stdin.
    pub(crate) async fn wait_for_result_and_end_input(&self) -> Result<()> {
        if self.bidirectional {
            let event = Arc::clone(&lock(&self.run).run_ended);
            event.wait().await;
        }
        {
            let mut run = lock(&self.run);
            run.run_final = true;
            run.clear_ceiling();
        }
        self.end_input().await
    }

    /// Run `future` as a background task, aborted when the runtime closes.
    pub(crate) fn spawn_background<F>(&self, future: F)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        self.keep_until_close(tokio::spawn(future).abort_handle());
    }

    /// Abort `task` when the runtime closes.
    fn keep_until_close(&self, task: AbortHandle) {
        let mut background = lock(&self.background);
        background.retain(|task| !task.is_finished());
        background.push(task);
    }

    /// TS `sendStream`'s checks of one item: the one-time `Sse` history
    /// warning, then `gse`. `Ok(false)` skips an `update_environment_variables`
    /// item (TS `warnOfSkippedUpdate`); a control item is TS's `TypeError`.
    pub(crate) fn check_prompt_item(&self, message: &Value) -> Result<bool> {
        self.warn_of_history_item(message);
        let skip = prompt_item_check(message, self.allows_credential_frames)?;
        if skip {
            self.warn_of_skipped_update();
        }
        Ok(!skip)
    }

    /// TS `initialize`'s check before it writes: a closed session fails with
    /// the error it ended with, else `Query closed before initialize was sent`.
    pub(crate) fn check_open_for_initialize(&self) -> Result<()> {
        if !self.reader_done.load(Ordering::SeqCst) && !self.is_closed() {
            return Ok(());
        }
        Err(lock(&self.cleanup_cause)
            .as_ref()
            .map(clone_error)
            .unwrap_or_else(|| {
                ClaudeSDKError::Other("Query closed before initialize was sent".to_string())
            }))
    }

    /// Write every prompt from `stream`, then close stdin once the run ends,
    /// or at once if the stream was empty (TS `streamInput`, `sendStream`
    /// with `t = false`). An item TS refuses (`gse`), a failed write or a
    /// panicking stream (TS: a throwing iterator) fails it and leaves stdin
    /// open, as TS rethrows before `endInput`.
    pub(crate) async fn stream_input<S>(&self, stream: S) -> Result<()>
    where
        S: Stream<Item = Value>,
    {
        self.send_stream(stream, false).await
    }

    /// TS `streamPrompt` as `DU` runs it: a refused item ends the session
    /// with that error (TS `endForRefusal`); any other failure aborts the
    /// query (TS `abortController.abort`), which ends the message stream
    /// with TS `ch()`'s text. TS's `AbortError` class is the approved
    /// `skip-ts-only` exception (parity/CHECKLIST.md `AbortError`), so the
    /// error is `Other`.
    pub(crate) async fn stream_prompt<S>(&self, stream: S)
    where
        S: Stream<Item = Value>,
    {
        if let Err(error) = self.send_stream(stream, true).await {
            tracing::debug!("prompt stream failed: {error}");
            self.refuse(ClaudeSDKError::Other(
                "Claude Code process aborted by user".to_string(),
            ))
            .await;
        }
    }

    /// TS `sendStream(stream, refuses)`.
    async fn send_stream<S>(&self, stream: S, refuses: bool) -> Result<()>
    where
        S: Stream<Item = Value>,
    {
        futures::pin_mut!(stream);
        let mut written = 0usize;
        loop {
            let message = match AssertUnwindSafe(stream.next()).catch_unwind().await {
                Ok(Some(message)) => message,
                Ok(None) => break,
                Err(panic) => {
                    return Err(ClaudeSDKError::Other(format!(
                        "prompt stream panicked: {}",
                        panic_text(&panic).unwrap_or_default()
                    )));
                }
            };
            if self.is_closed() {
                break;
            }
            written += 1;
            let write = match self.check_prompt_item(&message) {
                Ok(write) => write,
                Err(error) if refuses => {
                    self.refuse(error).await;
                    return Ok(());
                }
                Err(error) => return Err(error),
            };
            {
                let mut run = lock(&self.run);
                run.reopen_run();
                run.result_received = false;
                run.clear_ceiling();
            }
            if write {
                self.write_json(&self.stamp(message)).await?;
            }
        }
        // TS: with no prompt, a session that resumes a deferred tool still
        // runs, so stdin waits for its end too.
        let result = if written > 0
            || (self.bidirectional
                && self.initialization().await.is_ok_and(|answer| {
                    answer.get("resumes_deferred_tool") == Some(&Value::Bool(true))
                })) {
            self.wait_for_result_and_end_input().await
        } else {
            lock(&self.run).run_final = true;
            self.end_input().await
        };
        if let Err(error) = result {
            tracing::debug!("Error closing input stream: {error}");
        }
        Ok(())
    }

    /// TS `cleanup(error, {refused: true})`: `error` ends the message stream
    /// and the transport is closed at once (TS `closeNow`).
    async fn refuse(&self, error: ClaudeSDKError) {
        *lock(&self.refusal) = Some(error);
        let (reply, rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(IoCommand::Close {
                graceful: false,
                reply,
            })
            .is_ok()
        {
            let _ = rx.await;
        }
    }

    /// TS `warnOfSkippedUpdate`.
    fn warn_of_skipped_update(&self) {
        if !self.warned_of_skipped_update.swap(true, Ordering::SeqCst) {
            tracing::warn!(
                "An update_environment_variables item in a prompt stream was skipped, so no \
                 variable changed in Claude Code. Later ones in this query are skipped too. To \
                 change a variable, start a new query with it in options.env, along with the \
                 rest of the environment, because options.env replaces it. Set options.resume \
                 to continue the same session."
            );
        }
    }

    /// TS `Sse`, once per session.
    fn warn_of_history_item(&self, message: &Value) {
        let Some(kind) = history_item_kind(message) else {
            return;
        };
        if !self.warned_of_history_item.swap(true, Ordering::SeqCst) {
            tracing::warn!(
                "The messages given to query() or streamInput() included {kind}. Sending \
                 conversation history this way is deprecated, and a later release will refuse \
                 it with a TypeError. To continue an earlier conversation, pass its session ID \
                 in the resume option, and pass only user messages."
            );
        }
    }

    fn fail_pending(&self, error: Option<&ClaudeSDKError>) {
        if let Some(error) = error {
            *lock(&self.cleanup_cause) = Some(clone_error(error));
        }
        self.reader_done.store(true, Ordering::SeqCst);
        let pending: Vec<_> = lock(&self.pending).drain().collect();
        for (_, request) in pending {
            if let Some(error) = error {
                let _ = request.tx.send(Err(clone_error(error)));
            }
            // Dropping the sender fails the request with TS `uU`.
        }
    }

    fn abort_children(&self) {
        for (_, request) in lock(&self.inflight_requests).drain() {
            request.abort();
        }
        self.callbacks.mcp_routing.abort_tasks();
        for task in lock(&self.background).drain(..) {
            task.abort();
        }
        lock(&self.run).clear_ceiling();
    }
}

impl Shared {
    /// Check an initialize response as TS does: a fail-closed hook
    /// configuration must be honored, and delivered fields confirmed.
    /// `first`: the connect-time initialize, not a `reinitialize`.
    pub(crate) fn check_initialize(&self, response: &JsonMap, first: bool) -> Result<()> {
        let value = Value::Object(response.clone());
        check_initialize_response_hook_on_failure(
            self.callbacks.hooks_block_on_failure,
            first,
            &value,
        )?;
        crate::internal::delivery::Delivered::of(&self.callbacks.initialize_fields)
            .check(&value, first)
    }

    /// The initialize request this session sends.
    pub(crate) fn initialize_request(&self) -> Value {
        initialize_request(&self.callbacks)
    }

    /// The `commands` of the latest `commands_changed` message, if any.
    pub(crate) fn latest_commands(&self) -> Option<Value> {
        lock(&self.latest_commands).clone()
    }

    /// Wait for the initialize outcome (TS `await this.initialization`);
    /// each caller gets its own copy of an error.
    pub(crate) async fn initialization(&self) -> Result<JsonMap> {
        let mut outcome = self.initialization.subscribe();
        let outcome = outcome
            .wait_for(Option::is_some)
            .await
            .map_err(|_| query_closed_error())?;
        match &*outcome {
            Some(Ok(answer)) => Ok(answer.clone()),
            Some(Err(error)) => Err(clone_error(error)),
            None => unreachable!("waited for an outcome"),
        }
    }

    /// TS `cleanup` rejects a pending initialize with the error the
    /// session ended with, else `uU`; a settled answer stays readable.
    pub(crate) fn settle_initialization_on_close(&self) {
        self.initialization.send_if_modified(|outcome| {
            if outcome.is_some() {
                return false;
            }
            *outcome = Some(Err(lock(&self.cleanup_cause)
                .as_ref()
                .map(clone_error)
                .unwrap_or_else(query_closed_error)));
            true
        });
    }

    /// Replace the initialize outcome (a `prewarm` claim), returning the
    /// previous one.
    pub(crate) fn replace_initialization(
        &self,
        outcome: Option<Result<JsonMap>>,
    ) -> Option<Result<JsonMap>> {
        self.initialization.send_replace(outcome)
    }

    /// Wait for the initialize response and check it as TS
    /// `initialize({first: true})` does, then record the outcome for
    /// [`Self::initialization`]. A `deadline` (see `initialize_deadline`)
    /// ends the wait with its error. A failed check or the deadline closes
    /// the transport at once, as TS `cleanup(error, {refused: true})`; an
    /// error answer changes nothing else.
    async fn finish_initialize(
        &self,
        call: Result<PendingCall>,
        deadline: Option<(Duration, &'static str)>,
    ) -> Result<JsonMap> {
        let outcome = async {
            let answer = self.finish_control_request(call?, None);
            let response = match deadline {
                Some((limit, message)) => match tokio::time::timeout(limit, answer).await {
                    Ok(answer) => answer?,
                    Err(_) => {
                        let error = ClaudeSDKError::Other(message.to_string());
                        self.refuse(clone_error(&error)).await;
                        return Err(error);
                    }
                },
                None => answer.await?,
            };
            if let Err(error) = self.check_initialize(&response, true) {
                self.refuse(clone_error(&error)).await;
                return Err(error);
            }
            Ok(response)
        }
        .await;
        self.initialization.send_replace(Some(
            outcome.as_ref().map(JsonMap::clone).map_err(clone_error),
        ));
        outcome
    }
}

/// Forgets a control request whose wait stopped early (see
/// [`Shared::finish_control_request`]).
struct CancelOnDrop<'a> {
    shared: &'a Shared,
    request_id: &'a str,
}

impl Drop for CancelOnDrop<'_> {
    fn drop(&mut self) {
        // Still pending: no response came (an answered request was removed
        // by the router).
        if lock(&self.shared.pending).remove(self.request_id).is_none() {
            return;
        }
        let cancel = serde_json::json!({
            "type": "control_cancel_request",
            "request_id": self.request_id,
        });
        if let Ok(mut data) = serde_json::to_vec(&cancel) {
            data.push(b'\n');
            let _ = self.shared.enqueue_write(data);
        }
    }
}

/// TS `uU`: a control request that the closed session never answered.
pub(crate) fn query_closed_error() -> ClaudeSDKError {
    CLIConnectionError::new("Query closed before response received").into()
}

/// A control request written (or queued) whose response is still owed.
pub(crate) struct PendingCall {
    request_id: String,
    subtype: String,
    written: oneshot::Receiver<Result<()>>,
    response: oneshot::Receiver<Result<JsonMap>>,
}

/// The running session: owns the I/O and router tasks.
pub(crate) struct Runtime {
    inner: Option<RuntimeInner>,
}

struct RuntimeInner {
    shared: Arc<Shared>,
    messages: Arc<tokio::sync::Mutex<mpsc::UnboundedReceiver<StreamItem>>>,
    router: JoinHandle<()>,
    router_shutdown: Option<oneshot::Sender<()>>,
    io: JoinHandle<Box<dyn Transport>>,
}

impl Runtime {
    /// Start the I/O and router tasks on a connected transport and send the
    /// `initialize` request; finish it with [`Runtime::finish_initialize`].
    ///
    /// The initialize write is queued before the I/O task starts, so the
    /// transport sees it before its first `read()`.
    pub(crate) fn start(transport: Box<dyn Transport>, config: RuntimeConfig) -> (Self, InitCall) {
        let RuntimeConfig {
            callbacks,
            transcript_mirror,
            version_check,
            run_end_ceiling_ms,
            verbatim_prompts,
            allows_credential_frames,
            bidirectional,
            startup_hooks,
            sdk_mcp_server_manifests,
        } = config;
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (frame_tx, frame_rx) = mpsc::unbounded_channel();
        let (msg_tx, msg_rx) = mpsc::unbounded_channel();
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let mut transcript_mirror = transcript_mirror;
        if let Some(mirror) = &mut transcript_mirror {
            // The drain task reports straight to the consumer. A weak sender:
            // the message stream still ends when the router exits.
            let errors = msg_tx.downgrade();
            mirror.set_error_sink(Arc::new(move |message| {
                if let Some(errors) = errors.upgrade() {
                    let _ = errors.send(StreamItem::Message(message));
                }
            }));
        }
        let mut init_request = initialize_request(&callbacks);
        if let Some(manifests) = sdk_mcp_server_manifests {
            init_request["sdkMcpServerManifests"] = Value::Object(manifests);
        }
        let writes = cmd_tx.clone();
        callbacks.mcp_routing.set_writer(move |frame| {
            let mut data = serde_json::to_vec(&frame).expect("JSON values always serialize");
            data.push(b'\n');
            let (reply, _) = oneshot::channel();
            let _ = writes.send(IoCommand::Write { data, reply });
        });
        let shared = Arc::new(Shared {
            callbacks: Arc::new(callbacks),
            cmd_tx,
            pending: Mutex::new(HashMap::new()),
            reader_done: AtomicBool::new(false),
            inflight_requests: Mutex::new(HashMap::new()),
            background: Mutex::new(Vec::new()),
            latest_commands: Mutex::new(None),
            run: Mutex::new(RunState::new()),
            closed: AtomicBool::new(false),
            exited: Arc::new(Event::default()),
            bidirectional,
            ceiling_ms: run_end_ceiling_ms,
            verbatim_prompts,
            allows_credential_frames,
            warned_of_skipped_update: AtomicBool::new(false),
            warned_of_history_item: AtomicBool::new(false),
            refusal: Mutex::new(None),
            startup_hooks,
            cleanup_cause: Mutex::new(None),
            initialization: watch::Sender::new(None),
        });
        let init = InitCall {
            call: shared.begin_control_request(init_request),
        };
        let io = tokio::spawn(io_loop(
            transport,
            cmd_rx,
            frame_tx,
            Arc::clone(&shared.exited),
        ));
        let router = tokio::spawn(router_loop(
            Arc::clone(&shared),
            frame_rx,
            shutdown_rx,
            msg_tx,
            RouterState {
                mirror: transcript_mirror,
                version_check,
                tracker: ErrorResultTracker::new(),
            },
        ));
        let runtime = Self {
            inner: Some(RuntimeInner {
                shared,
                messages: Arc::new(tokio::sync::Mutex::new(msg_rx)),
                router,
                router_shutdown: Some(shutdown_tx),
                io,
            }),
        };
        (runtime, init)
    }

    fn inner(&self) -> &RuntimeInner {
        self.inner.as_ref().expect("runtime used after close")
    }

    pub(crate) fn shared(&self) -> &Arc<Shared> {
        &self.inner().shared
    }

    /// Wait for the initialize response and check that a fail-closed hook
    /// configuration and the delivered fields are honored (TS
    /// `initialize({first: true})`; see [`Shared::finish_initialize`]).
    /// Failures other than a failed check or the deadline leave the close to
    /// the caller.
    pub(crate) async fn finish_initialize(
        &self,
        init: InitCall,
        deadline: Option<(Duration, &'static str)>,
    ) -> Result<JsonMap> {
        self.shared().finish_initialize(init.call, deadline).await
    }

    /// TS `initialize` when no prompt waits for it: the answer is checked in
    /// the background, a failed check ends the session (TS `cleanup(error,
    /// {refused: true})`), and an error answer changes nothing.
    pub(crate) fn spawn_initialize(&self, init: InitCall) {
        let shared = Arc::clone(self.shared());
        self.spawn_background(async move {
            if let Err(error) = shared.finish_initialize(init.call, None).await {
                tracing::debug!("initialize failed: {error}");
            }
        });
    }

    /// Stream the parsed messages as they arrive. With `stop_at_result` the
    /// stream ends after (and including) the next `ResultMessage`.
    pub(crate) fn messages(&self, stop_at_result: bool) -> MessageStream {
        message_stream(Arc::clone(&self.inner().messages), stop_at_result, false)
    }

    /// Like [`Runtime::messages`], but the stream keeps the queue to itself
    /// from its first poll until it ends, so a turn is not split with
    /// another consumer. Only for streams that are polled to the end (a
    /// background forwarder), never for streams handed to the caller.
    pub(crate) fn exclusive_messages(&self, stop_at_result: bool) -> MessageStream {
        message_stream(Arc::clone(&self.inner().messages), stop_at_result, true)
    }

    /// Run `stream_input` for `stream` as a background task, aborted when
    /// the runtime closes.
    pub(crate) fn spawn_stream_input<S>(&self, stream: S)
    where
        S: Stream<Item = Value> + Send + 'static,
    {
        let shared = Arc::clone(self.shared());
        self.spawn_background(async move { shared.stream_prompt(stream).await });
    }

    /// Run `wait_for_result_and_end_input` as a background task.
    pub(crate) fn spawn_end_input_after_run(&self) {
        let shared = Arc::clone(self.shared());
        self.spawn_background(async move {
            if let Err(error) = shared.wait_for_result_and_end_input().await {
                tracing::debug!("Error closing input stream: {error}");
            }
        });
    }

    fn spawn_background<F>(&self, future: F)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        self.shared().spawn_background(future);
    }

    /// Close the session: stop the router (final
    /// transcript-mirror flush), cancel in-flight handlers and background
    /// tasks, then close the transport. Returns the transport.
    ///
    /// The close runs in its own task: a
    /// caller that stops waiting, for example under a timeout, must not
    /// leave the handlers, the ceiling and the CLI process half torn down.
    pub(crate) async fn close(self) -> (Result<()>, Option<Box<dyn Transport>>) {
        self.close_with(true).await
    }

    /// Like [`Self::close`], but the consumer abandoned the session, so the
    /// transport is aborted ([`Transport::abort`]): the CLI is ended without
    /// the stdin-EOF grace period.
    pub(crate) async fn abort_close(self) -> (Result<()>, Option<Box<dyn Transport>>) {
        self.close_with(false).await
    }

    async fn close_with(mut self, graceful: bool) -> (Result<()>, Option<Box<dyn Transport>>) {
        let Some(inner) = self.inner.take() else {
            return (Ok(()), None);
        };
        match tokio::spawn(inner.close(graceful)).await {
            Ok(closed) => closed,
            Err(error) => (
                Err(ClaudeSDKError::Other(format!(
                    "closing the session failed: {error}"
                ))),
                None,
            ),
        }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        let Some(inner) = self.inner.take() else {
            return;
        };
        match tokio::runtime::Handle::try_current() {
            Ok(handle) => {
                handle.spawn(async move {
                    let _ = inner.close(true).await;
                });
            }
            Err(_) => inner.abort(),
        }
    }
}

impl RuntimeInner {
    async fn close(mut self, graceful: bool) -> (Result<()>, Option<Box<dyn Transport>>) {
        self.shared.closed.store(true, Ordering::SeqCst);
        if let Some(shutdown) = self.router_shutdown.take() {
            let _ = shutdown.send(());
        }
        let _ = (&mut self.router).await;
        self.shared.abort_children();
        let (reply, rx) = oneshot::channel();
        let result = if self
            .shared
            .cmd_tx
            .send(IoCommand::Close { graceful, reply })
            .is_ok()
        {
            rx.await.unwrap_or(Ok(()))
        } else {
            Ok(())
        };
        let transport = (&mut self.io).await.ok();
        (result, transport)
    }

    fn abort(self) {
        self.shared.closed.store(true, Ordering::SeqCst);
        self.shared.abort_children();
        self.router.abort();
        self.io.abort();
    }
}

/// The initialize request started by [`Runtime::start`].
pub(crate) struct InitCall {
    call: Result<PendingCall>,
}

/// Unless `exclusive`, the receiver is locked only while an item is
/// awaited, never between items: a stream that is kept alive but no longer
/// polled (say, a `receive_response()` loop the caller broke out of to
/// interrupt) must not block a later receive. Streams polled concurrently
/// share the queue.
fn message_stream(
    messages: Arc<tokio::sync::Mutex<mpsc::UnboundedReceiver<StreamItem>>>,
    stop_at_result: bool,
    exclusive: bool,
) -> MessageStream {
    type Receiver = mpsc::UnboundedReceiver<StreamItem>;
    enum State {
        Shared(Arc<tokio::sync::Mutex<Receiver>>),
        Held(tokio::sync::OwnedMutexGuard<Receiver>),
    }
    futures::stream::unfold(Some(State::Shared(messages)), move |state| async move {
        let item = match state? {
            State::Shared(messages) if !exclusive => {
                let item = messages.lock().await.recv().await?;
                (item, State::Shared(messages))
            }
            State::Shared(messages) => {
                let mut receiver = messages.lock_owned().await;
                (receiver.recv().await?, State::Held(receiver))
            }
            State::Held(mut receiver) => (receiver.recv().await?, State::Held(receiver)),
        };
        let (item, next) = item;
        match item {
            StreamItem::Message(message) => {
                let done = stop_at_result
                    && matches!(
                        message,
                        Message::Output(
                            ClaudeOutput::Result(_) | ClaudeOutput::TranscriptResult(_)
                        )
                    );
                Some((Ok(message), (!done).then_some(next)))
            }
            StreamItem::ParseError { error, is_result } => {
                // A malformed result still ends the turn.
                let done = stop_at_result && is_result;
                Some((Err(error), (!done).then_some(next)))
            }
            StreamItem::Fatal(error) => Some((Err(error), None)),
        }
    })
    .boxed()
}

/// Sets the exit event when the I/O task ends, however it ends.
struct SetOnDrop(Arc<Event>);

impl Drop for SetOnDrop {
    fn drop(&mut self) {
        self.0.set();
    }
}

async fn io_loop(
    mut transport: Box<dyn Transport>,
    mut commands: mpsc::UnboundedReceiver<IoCommand>,
    frames: mpsc::UnboundedSender<ReadEvent>,
    exited: Arc<Event>,
) -> Box<dyn Transport> {
    let exited = SetOnDrop(exited);
    let mut reading = true;
    loop {
        let command = if reading {
            tokio::select! {
                biased;
                command = commands.recv() => command,
                read = transport.read() => {
                    let event = match read {
                        Ok(Some(frame)) => ReadEvent::Frame(frame),
                        Ok(None) => ReadEvent::Eof,
                        Err(error) => ReadEvent::Error(error),
                    };
                    // The subprocess transport reports end of output and a
                    // failed exit only after reaping the CLI.
                    if matches!(
                        event,
                        ReadEvent::Eof | ReadEvent::Error(ClaudeSDKError::Process(_))
                    ) {
                        exited.0.set();
                    }
                    let keep_reading = matches!(event, ReadEvent::Frame(_));
                    if frames.send(event).is_err() || !keep_reading {
                        reading = false;
                    }
                    continue;
                }
            }
        } else {
            commands.recv().await
        };
        match command {
            Some(IoCommand::Write { data, reply }) => {
                let _ = reply.send(transport.write(&data).await);
            }
            Some(IoCommand::EndInput { reply }) => {
                let _ = reply.send(transport.close_input().await);
            }
            Some(IoCommand::Close { graceful, reply }) => {
                let closed = if graceful {
                    transport.close().await
                } else {
                    transport.abort().await
                };
                let _ = reply.send(closed);
                return transport;
            }
            None => {
                let _ = transport.close().await;
                return transport;
            }
        }
    }
}

struct RouterState {
    mirror: Option<TranscriptMirrorBatcher>,
    version_check: Option<ClaudeVersionCheck>,
    tracker: ErrorResultTracker,
}

async fn router_loop(
    shared: Arc<Shared>,
    mut frames: mpsc::UnboundedReceiver<ReadEvent>,
    mut shutdown: oneshot::Receiver<()>,
    messages: mpsc::UnboundedSender<StreamItem>,
    mut state: RouterState,
) {
    // If the router unwinds or is dropped before its teardown below, still
    // end the run and fail pending requests, so no waiter hangs.
    let mut teardown = RouterTeardown {
        shared: &shared,
        messages: &messages,
        armed: true,
    };
    let outcome: Result<()> = loop {
        let event = tokio::select! {
            biased;
            _ = &mut shutdown => break Ok(()),
            event = frames.recv() => event,
        };
        match event {
            None | Some(ReadEvent::Eof) => break Ok(()),
            Some(ReadEvent::Error(error)) => break Err(error),
            Some(ReadEvent::Frame(bytes)) => {
                if shared.is_closed() {
                    break Ok(());
                }
                // TS `JSON.parse`; serde_json, whose grammar is the same, only
                // words the error.
                let text = String::from_utf8_lossy(&bytes);
                let value = match crate::sessions::js::json_parse(&text) {
                    Some(value) => value,
                    None => match serde_json::from_str::<Value>(&text) {
                        Ok(value) => value,
                        Err(error) => {
                            break Err(CLIJSONDecodeError::new(text.into_owned(), error).into())
                        }
                    },
                };
                let routed = AssertUnwindSafe(route_frame(&shared, &mut state, &messages, value))
                    .catch_unwind()
                    .await;
                match routed {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => break Err(error),
                    Err(panic) => {
                        break Err(ClaudeSDKError::Other(format!(
                            "message router panicked: {}",
                            panic_text(&panic).unwrap_or_default()
                        )))
                    }
                }
            }
        }
    };

    // Reader teardown: flush what the mirror still holds (its
    // errors reach the consumer before any fatal error), end the run for
    // good, and close the message stream.
    if AssertUnwindSafe(flush_mirror(&mut state))
        .catch_unwind()
        .await
        .is_err()
    {
        tracing::error!("transcript mirror final flush panicked");
    }
    teardown.armed = false;
    {
        let mut run = lock(&shared.run);
        run.run_final = true;
        run.end_run();
    }
    // TS `setError`: a refusal wins over how the reader ended.
    let refusal = lock(&shared.refusal).take();
    match (refusal, outcome) {
        (Some(refusal), _) => {
            let refusal = state.tracker.mark(refusal);
            shared.fail_pending(Some(&refusal));
            let _ = messages.send(StreamItem::Fatal(refusal));
        }
        (None, Ok(())) => shared.fail_pending(None),
        (None, Err(error)) => {
            // A non-zero exit after an `is_error` result is that result's
            // failure, not a crash.
            let error = state.tracker.replace(error);
            if !matches!(error, ClaudeSDKError::Result(_)) {
                tracing::error!("Fatal error in message reader: {error}");
            }
            shared.fail_pending(Some(&error));
            let _ = messages.send(StreamItem::Fatal(error));
        }
    }
}

/// Wait until everything the mirror holds, including batches already being
/// drained in the background, has reached the store; its `mirror_error`
/// messages are queued before this returns.
async fn flush_mirror(state: &mut RouterState) {
    if let Some(mirror) = &mut state.mirror {
        mirror.flush().await;
    }
}

/// TS `gse`: whether a prompt-stream item is skipped
/// (`update_environment_variables`, unless `allows_credential_frames`), or
/// the error for a control message, which a prompt stream may not carry.
fn prompt_item_check(message: &Value, allows_credential_frames: bool) -> Result<bool> {
    // TS `xdt`.
    const REFUSED: [&str; 7] = [
        "bash_command",
        "control_request",
        "control_response",
        "control_cancel_request",
        "queued_notification",
        "session_notice",
        "workflow_launch",
    ];
    match message.get("type").and_then(Value::as_str) {
        Some("update_environment_variables") => Ok(!allows_credential_frames),
        Some(kind) if REFUSED.contains(&kind) => Err(ClaudeSDKError::type_error(
            "A prompt stream may not carry control messages. Send SDKUserMessage items.",
        )),
        _ => Ok(false),
    }
}

/// TS `Sse`: the conversation-history item a prompt stream carries, if any.
fn history_item_kind(message: &Value) -> Option<&'static str> {
    match (
        message.get("type").and_then(Value::as_str),
        message.get("subtype").and_then(Value::as_str),
    ) {
        (Some("assistant"), _) => Some("an assistant message"),
        (Some("system"), Some("compact_boundary")) => Some("a compact_boundary system message"),
        _ => None,
    }
}

/// The router's teardown for an exit that skips the normal one (a panic
/// outside `route_frame`, or the task being dropped).
struct RouterTeardown<'a> {
    shared: &'a Shared,
    messages: &'a mpsc::UnboundedSender<StreamItem>,
    armed: bool,
}

impl Drop for RouterTeardown<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        {
            let mut run = lock(&self.shared.run);
            run.run_final = true;
            run.end_run();
        }
        let error = ClaudeSDKError::Other("message router stopped unexpectedly".to_string());
        self.shared.fail_pending(Some(&error));
        let _ = self.messages.send(StreamItem::Fatal(error));
    }
}

/// Route one stdout frame.
async fn route_frame(
    shared: &Arc<Shared>,
    state: &mut RouterState,
    messages: &mpsc::UnboundedSender<StreamItem>,
    value: Value,
) -> Result<()> {
    if let Some(check) = &mut state.version_check {
        check.observe(&value);
    }
    let msg_type = value.get("type").and_then(Value::as_str).map(str::to_owned);
    match msg_type.as_deref() {
        Some("control_response") => {
            route_control_response(shared, &value);
            return Ok(());
        }
        Some("control_request") => {
            spawn_control_handler(shared, value);
            return Ok(());
        }
        // TS consumes keep-alives; they never reach the caller. It keeps the
        // last `startup_mark` for `startup`'s `initialize_timeout`.
        Some("keep_alive") => {
            if let (Some(hooks), Some(mark)) =
                (&shared.startup_hooks, keep_alive_startup_mark(&value))
            {
                let mark = (mark.to_string(), tokio::time::Instant::now());
                hooks.send_if_modified(|hooks| {
                    hooks.mark = Some(mark);
                    false
                });
            }
            return Ok(());
        }
        Some("control_cancel_request") => {
            let key = inflight_key(value.get("request_id"));
            let request = lock(&shared.inflight_requests).remove(&key);
            if let Some(request) = request {
                request.cancel(shared);
            }
            return Ok(());
        }
        Some("transcript_mirror") => {
            // Never waits on the store: a flush it triggers runs in the
            // mirror's drain task, so routing goes on meanwhile.
            if let Some(mirror) = &mut state.mirror {
                if let Err(error) = mirror.enqueue_value(&value) {
                    tracing::warn!("transcript mirror enqueue failed: {error}");
                }
            }
            return Ok(());
        }
        _ => {}
    }

    let subtype = value.get("subtype").and_then(Value::as_str);
    if msg_type.as_deref() == Some("system") {
        if let Some(hooks) = shared
            .startup_hooks
            .as_ref()
            .filter(|h| h.receiver_count() > 0)
        {
            hooks.send_if_modified(|hooks| hooks.note(&value));
        }
        let mut run = lock(&shared.run);
        let had_tasks_in_flight = !run.inflight_tasks.is_empty();
        run.track_task_lifecycle(&value);
        if had_tasks_in_flight && run.inflight_tasks.is_empty() {
            shared.rearm_ceiling_between_turns(&mut run);
        }
        if subtype == Some("commands_changed") {
            if let Some(commands) = value.get("commands").filter(|c| c.is_array()) {
                *lock(&shared.latest_commands) = Some(commands.clone());
            }
        }
        if subtype == Some("session_state_changed") {
            shared.on_session_state(&mut run, value.get("state"));
            // Frames sent only because the SDK asked for them
            // (CLAUDE_CODE_SDK_READS_SESSION_STATE); the caller did not opt in.
            if value.get("sdk_host_only") == Some(&Value::Bool(true)) {
                return Ok(());
            }
        }
    }

    // TS throws here, before its result bookkeeping, on a malformed
    // `errors`; the frame is not delivered.
    state.tracker.observe(&value)?;
    if msg_type.as_deref() == Some("result") {
        // Consumers observing the result can rely on the store being up to
        // date for this turn.
        flush_mirror(state).await;
        let mut run = lock(&shared.run);
        run.result_received = true;
        run.turn_in_progress = false;
        if run.state_is_none_or_idle() || !shared.bidirectional {
            run.maybe_end_run();
        } else if !run.state_is("requires_action") {
            shared.arm_ceiling(&mut run);
        }
    } else if matches!(msg_type.as_deref(), Some("assistant" | "stream_event"))
        && value.get("parent_tool_use_id").is_none_or(Value::is_null)
    {
        // A main-thread turn is under way.
        let mut run = lock(&shared.run);
        run.turn_in_progress = true;
        run.reopen_run();
        run.clear_ceiling();
    }
    let is_result = msg_type.as_deref() == Some("result");
    let item = match parse_message_value(value) {
        Ok(message) => StreamItem::Message(message),
        Err(error) => StreamItem::ParseError { error, is_result },
    };
    let _ = messages.send(item);
    Ok(())
}

/// TS `ph.readMessages`: a `keep_alive` frame's `startup_mark` (TS `sU`)
/// counts when it is a string of at most 64 UTF-16 units (TS `Rse`).
fn keep_alive_startup_mark(frame: &Value) -> Option<&str> {
    frame
        .get("startup_mark")
        .and_then(Value::as_str)
        .filter(|mark| mark.encode_utf16().count() <= 64)
}

fn route_control_response(shared: &Arc<Shared>, value: &Value) {
    let Some(response) = value.get("response").and_then(Value::as_object) else {
        return;
    };
    let Some(request_id) = response.get("request_id").and_then(Value::as_str) else {
        return;
    };
    let Some(pending) = lock(&shared.pending).remove(request_id) else {
        return;
    };
    // An initialize response carries the permission and dialog requests
    // the CLI is still blocked on; they are answered again, as TS
    // `processPendingPermissionRequests` / `processPendingUserDialogRequests`
    // do (one still in flight is skipped by `spawn_control_handler`).
    if pending.subtype == "initialize" {
        for (key, subtype) in [
            ("pending_permission_requests", "can_use_tool"),
            ("pending_user_dialog_requests", "request_user_dialog"),
        ] {
            let replays = response.get(key).and_then(Value::as_array);
            for request in replays.into_iter().flatten() {
                if request.pointer("/request/subtype").and_then(Value::as_str) != Some(subtype) {
                    continue;
                }
                let mut request = request.clone();
                if subtype == "can_use_tool" {
                    if let Some(fields) = request.get_mut("request").and_then(Value::as_object_mut)
                    {
                        for key in REPLAY_DROPPED_PERMISSION_FIELDS {
                            fields.remove(key);
                        }
                    }
                }
                spawn_control_handler(shared, request);
            }
        }
    }
    let _ = pending
        .tx
        .send(parse_control_response(response, &pending.subtype));
}

/// The `can_use_tool` keys TS `processPendingPermissionRequests` clears
/// from a replayed request.
const REPLAY_DROPPED_PERMISSION_FIELDS: [&str; 8] = [
    "server_policy_ask_only",
    "plan_floor_ask_only",
    "org_ceiling_ask_only",
    "checked_call_ask_only",
    "ask_only_false_cause",
    "no_sandbox",
    "turn_in_own_words",
    "call_token",
];

/// Answer one `control_request` in its own task, tracked by request id so a
/// `control_cancel_request` can fire its signal. As TS
/// `handleControlRequest`, nothing runs once the session is closed or while a
/// request with the same id is in flight, and nothing is written once it is
/// closed.
fn spawn_control_handler(shared: &Arc<Shared>, value: Value) {
    let key = inflight_key(value.get("request_id"));
    let subtype = value.pointer("/request/subtype").and_then(Value::as_str);
    if shared.is_closed() {
        tracing::debug!("control request {key} ({subtype:?}) arrived after close; skipping");
        return;
    }
    // Hold the table lock across the spawn so the task's own removal cannot
    // run before its entry exists.
    let mut inflight = lock(&shared.inflight_requests);
    if inflight.contains_key(&key) {
        tracing::debug!(
            "duplicate delivery of in-flight control request {key} ({subtype:?}); skipping"
        );
        return;
    }
    let (abort, signal) = AbortSignal::new();
    let task_shared = Arc::clone(shared);
    let id = key.clone();
    let task = tokio::spawn(async move {
        let callbacks = Arc::clone(&task_shared.callbacks);
        let response = AssertUnwindSafe(control_request_response(&callbacks, &value, signal))
            .catch_unwind()
            .await
            .unwrap_or_else(|panic| {
                Some(control_error_response_payload(
                    value.get("request_id"),
                    &panic_message(&panic),
                ))
            });
        if let Some(response) = response.filter(|_| !task_shared.is_closed()) {
            if let Err(error) = task_shared.write_json(&response).await {
                tracing::debug!("could not write control response for {id}: {error}");
            }
        }
        // Only this delivery's entry: after a cancel, the id may be in
        // flight again.
        let me = tokio::task::id();
        let mut inflight = lock(&task_shared.inflight_requests);
        if inflight.get(&id).is_some_and(|entry| entry.task.id() == me) {
            inflight.remove(&id);
        }
    });
    inflight.insert(
        key,
        InflightRequest {
            task: task.abort_handle(),
            abort,
        },
    );
}

/// The in-flight table key of a `request_id` as TS's `cancelControllers` map
/// compares it (SameValueZero): a string by its text, a number by value,
/// `null`, `true`, `false` and absent (`undefined`) as themselves. An object
/// or array id gets a fresh key: TS compares it by identity, so no other
/// frame matches it.
fn inflight_key(id: Option<&Value>) -> String {
    match id {
        None => "undefined".to_string(),
        Some(Value::Object(_) | Value::Array(_)) => format!("#{}", uuid::Uuid::new_v4()),
        // Unquoted, so no number collides with a string's JSON text.
        Some(number @ Value::Number(_)) => crate::sessions::js::to_string(Some(number)),
        Some(other) => other.to_string(),
    }
}

fn panic_message(panic: &Box<dyn std::any::Any + Send>) -> String {
    panic_text(panic).unwrap_or_else(|| "control request handler panicked".to_string())
}

/// A panic payload's message, when it is a string.
fn panic_text(panic: &Box<dyn std::any::Any + Send>) -> Option<String> {
    if let Some(message) = panic.downcast_ref::<&str>() {
        Some((*message).to_string())
    } else {
        panic.downcast_ref::<String>().cloned()
    }
}

/// Duplicate an error for each pending request (the SDK error type is not
/// `Clone`). Variants keep their kind, text and TS fields.
pub(crate) fn clone_error(error: &ClaudeSDKError) -> ClaudeSDKError {
    match error {
        ClaudeSDKError::CLIConnection(e) => e.clone().into(),
        ClaudeSDKError::CLINotFound(e) => e.clone().into(),
        ClaudeSDKError::Process(e) => e.clone().into(),
        ClaudeSDKError::Result(e) => ClaudeSDKError::Result(e.clone()),
        ClaudeSDKError::CLIJSONDecode(e) => {
            CLIJSONDecodeError::new(e.line.clone(), e.original_error.to_string()).into()
        }
        ClaudeSDKError::MessageParse(e) => ClaudeSDKError::MessageParse(MessageParseError {
            message: e.message.clone(),
            data: e.data.clone(),
        }),
        ClaudeSDKError::IO(e) => std::io::Error::new(e.kind(), e.to_string()).into(),
        ClaudeSDKError::Serialization(e) => {
            ClaudeSDKError::Serialization(<serde_json::Error as serde::de::Error>::custom(e))
        }
        ClaudeSDKError::Session(m) => ClaudeSDKError::Session(m.clone()),
        ClaudeSDKError::MCP(m) => ClaudeSDKError::MCP(m.clone()),
        ClaudeSDKError::ControlRequest {
            subtype,
            message,
            error_code,
            refusal_cause,
            metadata,
        } => ClaudeSDKError::ControlRequest {
            subtype: subtype.clone(),
            message: message.clone(),
            error_code: error_code.clone(),
            refusal_cause: refusal_cause.clone(),
            metadata: metadata.clone(),
        },
        ClaudeSDKError::TelemetrySafe {
            message,
            telemetry_message,
        } => ClaudeSDKError::TelemetrySafe {
            message: message.clone(),
            telemetry_message: telemetry_message.clone(),
        },
        ClaudeSDKError::TypeError {
            message,
            resume_failed,
            session_stopped,
        } => ClaudeSDKError::TypeError {
            message: message.clone(),
            resume_failed: *resume_failed,
            session_stopped: *session_stopped,
        },
        ClaudeSDKError::Other(m) => ClaudeSDKError::Other(m.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ProcessError;

    #[test]
    fn run_end_ceiling_reads_options_env_then_default() {
        let mut env = HashMap::new();
        env.insert(RUN_END_CEILING_ENV.to_string(), "0".to_string());
        assert_eq!(run_end_ceiling_ms(Some(&env)), 0);
        env.insert(RUN_END_CEILING_ENV.to_string(), "1500".to_string());
        assert_eq!(run_end_ceiling_ms(Some(&env)), 1500);
        for bad in ["-1", "1e6", "abc", ""] {
            env.insert(RUN_END_CEILING_ENV.to_string(), bad.to_string());
            assert_eq!(
                run_end_ceiling_ms(Some(&env)),
                DEFAULT_RUN_END_CEILING_MS,
                "{bad}"
            );
        }
    }

    #[test]
    fn task_lifecycle_tracks_only_deferring_tasks() {
        let mut run = RunState::new();
        run.track_task_lifecycle(&serde_json::json!({
            "subtype": "task_started", "task_id": "a", "task_type": "local_agent"
        }));
        run.track_task_lifecycle(&serde_json::json!({
            "subtype": "task_started", "task_id": "shell", "task_type": "local_bash"
        }));
        run.track_task_lifecycle(&serde_json::json!({
            "subtype": "task_started", "task_id": "w", "task_type": "local_workflow"
        }));
        assert_eq!(run.inflight_tasks.len(), 2);
        run.track_task_lifecycle(&serde_json::json!({
            "subtype": "task_updated", "task_id": "a", "patch": {"status": "running"}
        }));
        assert_eq!(run.inflight_tasks.len(), 2);
        run.track_task_lifecycle(&serde_json::json!({
            "subtype": "task_updated", "task_id": "a", "patch": {"status": "completed"}
        }));
        run.track_task_lifecycle(&serde_json::json!({
            "subtype": "task_notification", "task_id": "w"
        }));
        assert!(run.inflight_tasks.is_empty());
    }

    #[test]
    fn reopen_only_replaces_an_ended_non_final_run() {
        let mut run = RunState::new();
        let first = Arc::clone(&run.run_ended);
        run.reopen_run();
        assert!(Arc::ptr_eq(&first, &run.run_ended));
        run.end_run();
        assert!(first.is_set());
        run.reopen_run();
        assert!(!run.run_ended.is_set());
        run.end_run();
        run.run_final = true;
        run.reopen_run();
        assert!(run.run_ended.is_set());
    }

    #[test]
    fn clone_error_keeps_kind_and_text() {
        let error: ClaudeSDKError = ProcessError::new("boom", Some(2), "err").into();
        let cloned = clone_error(&error);
        assert_eq!(cloned.to_string(), error.to_string());
        assert_eq!(cloned.exit_code(), Some(2));
    }
}
