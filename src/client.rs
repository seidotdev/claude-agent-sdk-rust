//! Main client for interactive sessions with the Claude CLI (the TS SDK's
//! `Query` handle).
//!
//! [`ClaudeAgentClient::connect`] starts a background runtime that reads the
//! CLI's stdout for the rest of the session: control requests (`can_use_tool`,
//! hooks, SDK MCP tools) are answered as they arrive, even while the caller is
//! not reading, and messages are queued for [`ClaudeAgentClient::receive_messages`]
//! / [`ClaudeAgentClient::receive_response`], which stream them as they come.
//! The receive streams do not borrow the client, so control methods such as
//! [`ClaudeAgentClient::interrupt`] can be called while a turn is streaming.

use futures::{Stream, StreamExt, TryStreamExt};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

use crate::client_stream::json_map;
use crate::client_stream::stream_events_from_message;
use crate::client_types::{MessageResponse, StreamEvent};
use crate::error::{CLIConnectionError, Result};
use crate::internal::control::{initialize_deadline, initialize_holds_prompt};
use crate::internal::runtime::{MessageStream, Runtime, RuntimeConfig, Shared};
use crate::internal::session_resume::{
    apply_materialized_options, materialize_resume_session, MaterializedResume,
};
use crate::internal::session_store_validation::validate_session_store_options;
use crate::internal::transport::{SubprocessCLITransport, Transport, TransportOptions};
use crate::types::config::warn_if_can_use_tool_shadowed;
use crate::types::{
    AccountInfo, AgentInfo, ClaudeAgentOptions, ContextUsageDetail, ContextUsageResponse,
    InitializationResult, InterruptReceipt, MCPServerStatus, MCPStatusResponse,
    McpPermissionModeOverride, McpReadResourceResponse, McpSetServersResult, Message, ModelInfo,
    PermissionMode, ReadFileEncoding, ReadFileResponse, ReloadOutputStylesResponse,
    ReloadPluginsOptions, ReloadPluginsResponse, ReloadSkillsResponse, RewindFilesResult,
    SetMcpServersOptions, SettingsUpdateSource, SlashCommand, ThinkingDisplayOverride,
    UserMessageInput,
};
use claude_codes::{ClaudeOutput, ContentBlock};

type JsonMap = serde_json::Map<String, serde_json::Value>;

/// The `session_id` stamped on prompts unless told otherwise; TS `query()`
/// writes `""` for a string prompt.
const DEFAULT_SESSION_ID: &str = "";

#[non_exhaustive]
pub struct ClaudeAgentClient {
    options: ClaudeAgentOptions,
    /// A caller-supplied transport: CLI-flag options and store-backed resume
    /// do not apply to it.
    custom_transport: bool,
    /// The transport while disconnected (a custom one is kept for reconnects;
    /// the subprocess transport is rebuilt on every connect).
    transport: Option<Box<dyn Transport>>,
    runtime: Option<Runtime>,
    /// The last session's state after a disconnect: TS keeps answering
    /// `initializationResult()` and the getters built on it after `close`.
    closed: Option<Arc<Shared>>,
    history: Arc<Mutex<Vec<Message>>>,
    /// Fallback session id for [`StreamEvent`]s whose message carries none.
    session_id: String,
    materialized_resume: Option<MaterializedResume>,
    /// The subprocess CLI's exit, for work that must follow it.
    cli_exit: Option<tokio::sync::watch::Receiver<bool>>,
    /// Set by `startup`/`prewarm` for one connect: their own clock bounds
    /// its initialize.
    startup_hooks: Option<Arc<tokio::sync::watch::Sender<crate::alpha::StartupHooks>>>,
}

impl std::fmt::Debug for ClaudeAgentClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClaudeAgentClient")
            .field("session_id", &self.session_id)
            .field("connected", &self.runtime.is_some())
            .finish_non_exhaustive()
    }
}

/// A spawned single-prompt stream: the event receiver plus a handle for
/// awaiting the SDK-owned task's cleanup (see
/// [`ClaudeAgentClient::spawn_stream_message_supervised`]).
#[non_exhaustive]
pub struct SpawnedStream {
    pub events: mpsc::UnboundedReceiver<StreamEvent>,
    pub cleanup: SpawnedStreamCleanup,
}

/// Awaits the cleanup of a [`SpawnedStream`]'s background task. Cloneable;
/// the first waiter joins the task and later waits return `Ok(())`.
#[derive(Clone)]
#[non_exhaustive]
pub struct SpawnedStreamCleanup {
    task: Arc<tokio::sync::Mutex<Option<tokio::task::JoinHandle<Result<()>>>>>,
}

impl std::fmt::Debug for SpawnedStreamCleanup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpawnedStreamCleanup")
            .finish_non_exhaustive()
    }
}

impl SpawnedStreamCleanup {
    /// Waits until the stream task has disconnected its client. The task
    /// notices a dropped receiver, disconnects, and waits for the subprocess
    /// CLI child to exit before this resolves. Returns the task's result (a
    /// connect or stream error, if any).
    pub async fn wait_for_cleanup(&self) -> Result<()> {
        let Some(task) = self.task.lock().await.take() else {
            return Ok(());
        };
        match task.await {
            Ok(result) => result,
            Err(error) => Err(crate::error::ClaudeSDKError::Other(format!(
                "spawned Claude stream task did not finish cleanly: {error}"
            ))),
        }
    }
}

impl ClaudeAgentClient {
    /// Fire-and-forget streaming for a single prompt.
    ///
    /// Spawns a background task that creates a fresh client from `options`,
    /// connects, sends `content` and forwards each [`StreamEvent`] of the turn
    /// to the returned receiver, then disconnects. The spawned task owns the
    /// client, so the caller only needs to hold the receiver. Connection or
    /// streaming failures are surfaced as [`StreamEvent::Error`].
    ///
    /// Accepts any [`UserMessageInput`]: a plain `String`/`&str` for text-only
    /// prompts, or a `Vec<InputContentBlock>` to deliver text plus images.
    ///
    /// Must be called from within a Tokio runtime.
    pub fn spawn_stream_message(
        options: ClaudeAgentOptions,
        content: impl Into<UserMessageInput>,
    ) -> mpsc::UnboundedReceiver<StreamEvent> {
        Self::spawn_stream_message_supervised(options, content).events
    }

    /// Like [`Self::spawn_stream_message`], but also returns a
    /// [`SpawnedStreamCleanup`] handle. After dropping the event receiver the
    /// caller can await [`SpawnedStreamCleanup::wait_for_cleanup`] to know the
    /// SDK has disconnected and reaped the CLI child.
    pub fn spawn_stream_message_supervised(
        options: ClaudeAgentOptions,
        content: impl Into<UserMessageInput>,
    ) -> SpawnedStream {
        let content = content.into();
        let (tx, rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            let result = match Self::new(options) {
                Ok(client) => Self::run_client_stream(client, content, tx.clone()).await,
                Err(err) => Err(err),
            };
            if let Err(ref err) = result {
                let _ = tx.send(StreamEvent::Error(err.to_string()));
            }
            result
        });
        SpawnedStream {
            events: rx,
            cleanup: SpawnedStreamCleanup {
                task: Arc::new(tokio::sync::Mutex::new(Some(task))),
            },
        }
    }

    /// Runs one prompt on an already constructed client, forwarding each
    /// [`StreamEvent`] of the turn to `tx`, and always disconnects the client
    /// before returning: when the turn's result arrives, when an error occurs,
    /// or as soon as the receiver for `tx` is dropped (even while the CLI is
    /// idle). Hosts use this to own the stream task's lifecycle themselves.
    pub async fn run_client_stream(
        mut client: Self,
        content: UserMessageInput,
        tx: mpsc::UnboundedSender<StreamEvent>,
    ) -> Result<()> {
        let result = async {
            client.connect().await?;
            client.query(content).await?;
            let session_id = client.session_id.clone();
            let abandoned = tokio::select! {
                _ = tx.closed() => true,
                _ = forward_events(client.receive_response(), session_id, &tx) => false,
            };
            Ok(abandoned)
        }
        .await;
        // The turn is over or the consumer left: end the receiver, then close
        // the transport, which ends and reaps the CLI child. An abandoned
        // turn (receiver dropped, e.g. the host interrupted it) ends the CLI
        // at once instead of waiting for it to exit on stdin EOF.
        let abandoned = matches!(result, Ok(true)) || tx.is_closed();
        drop(tx);
        let exit = client.cli_exit.clone();
        let close_result = client.disconnect_with(!abandoned).await;
        // This Rust-only host API (no TS counterpart) promises the CLI child
        // is gone when it returns, so hosts can own the process lifecycle.
        if let Some(exit) = exit {
            crate::internal::transport::cli_exited(exit).await;
        }
        result.map(|_| ()).and(close_result)
    }

    /// A client for the default subprocess transport.
    pub fn new(options: ClaudeAgentOptions) -> Result<Self> {
        Self::build(options, None)
    }

    /// A client for a caller-supplied transport.
    ///
    /// The SDK calls its `connect()`, writes prompts and control messages to
    /// it and reads the CLI's output from it; options that become CLI flags
    /// are not applied to it, and store-backed resume is skipped.
    pub fn with_transport(
        options: ClaudeAgentOptions,
        transport: Box<dyn Transport>,
    ) -> Result<Self> {
        Self::build(options, Some(transport))
    }

    fn build(options: ClaudeAgentOptions, transport: Option<Box<dyn Transport>>) -> Result<Self> {
        validate_session_store_options(&options)?;
        let session_id = options
            .session_id
            .clone()
            .or_else(|| options.resume.clone())
            .unwrap_or_else(|| DEFAULT_SESSION_ID.to_string());
        Ok(Self {
            custom_transport: transport.is_some(),
            transport,
            options,
            runtime: None,
            closed: None,
            history: Arc::new(Mutex::new(Vec::new())),
            session_id,
            materialized_resume: None,
            cli_exit: None,
            startup_hooks: None,
        })
    }

    /// Connect to the CLI and send `initialize` (TS `query()` with a
    /// streaming prompt).
    ///
    /// Returns once `initialize` is written; prompts and control requests
    /// follow it at once, and [`Self::initialization_result`] waits for its
    /// answer. An error answer does not end the session: only
    /// `initialization_result` and the getters built on it fail with it.
    /// When initialize holds the prompt (TS `promptHold`: a hook set to
    /// `on_failure="block"`, or settings or MCP servers sent in initialize),
    /// `connect` instead waits for the answer and its confirmation, and on
    /// failure (an error answer, the time limit, an unconfirmed field) the
    /// session is torn down before the error is returned. Calling `connect`
    /// on a connected client is a no-op.
    ///
    /// Cancel-safe: if the future is dropped before it completes (say, under
    /// `tokio::time::timeout`), the half-started session is closed in the
    /// background and the client stays disconnected. A custom transport is
    /// consumed by that close, so reconnecting then needs a new client.
    pub async fn connect(&mut self) -> Result<()> {
        if self.runtime.is_some() {
            return Ok(());
        }
        validate_session_store_options(&self.options)?;
        warn_if_can_use_tool_shadowed(&self.options);
        crate::internal::delivery::warn_if_settings_on_argv(&self.options, self.custom_transport);
        let result = self.connect_inner().await;
        if result.is_err() {
            let _ = self.disconnect().await;
        }
        result
    }

    async fn connect_inner(&mut self) -> Result<()> {
        let mut options = self.options.clone();
        let cli_version =
            crate::internal::delivery::resolve_deliveries(&mut options, self.custom_transport)
                .await?;
        if !self.custom_transport {
            // A directory left by a connect that was cancelled midway.
            if let Some(stale) = self.materialized_resume.take() {
                stale.spawn_cleanup_after_exit(self.cli_exit.take());
            }
            self.materialized_resume = materialize_resume_session(&options).await?;
            if let Some(materialized) = &self.materialized_resume {
                options = apply_materialized_options(&options, materialized);
            }
            let mut transport_options = TransportOptions::from(&options);
            // TS `vie`'s `readsStartupMarks`: only `startup` and `prewarm`.
            transport_options.reads_startup_marks = self.startup_hooks.is_some();
            let transport = SubprocessCLITransport::new(transport_options);
            self.cli_exit = Some(transport.exit_watch());
            self.transport = Some(Box::new(transport));
        }
        let mut transport = self.transport.take().ok_or_else(|| {
            CLIConnectionError::new("The transport is gone; create a new client to reconnect.")
        })?;
        if let Err(error) = transport.connect().await {
            let _ = transport.close().await;
            self.transport = Some(transport);
            return Err(error);
        }

        let mut config = RuntimeConfig::from_options(&options, !self.custom_transport, cli_version);
        config.capture_sdk_mcp_manifests().await;
        // Only this connect: a later reconnect has the usual timeout.
        config.startup_hooks = self.startup_hooks.take();
        // As TS `query()`: no limit unless initialize holds the prompt.
        let fields = &config.callbacks.initialize_fields;
        let deadline = config
            .startup_hooks
            .is_none()
            .then(|| initialize_deadline(&options, fields))
            .flatten();
        let holds = initialize_holds_prompt(&options, fields);
        let (runtime, init) = Runtime::start(transport, config);
        // TS `promptHold`: only then does `connect` wait for the answer.
        if !holds {
            runtime.spawn_initialize(init);
            self.runtime = Some(runtime);
            return Ok(());
        }
        // The runtime is kept local until initialize succeeds: if this future
        // is dropped while waiting, dropping the runtime closes the session,
        // instead of leaving a half-initialized runtime that makes the next
        // `connect()` a no-op.
        let initialized = runtime.finish_initialize(init, deadline).await;
        self.runtime = Some(runtime);
        initialized.map(drop)
    }

    /// Connect and send `content` as the first prompt.
    pub async fn connect_with_prompt(
        &mut self,
        content: impl Into<UserMessageInput>,
    ) -> Result<()> {
        self.connect().await?;
        self.query(content).await
    }

    /// Connect and stream `stream` as the prompt.
    ///
    /// The messages are written by a background task, as given (apart from
    /// the `verbatim_prompts` stamp), and checked as TS `streamPrompt` does
    /// (see [`crate::QueryPrompt::Messages`]). Once the stream ends stdin is
    /// closed:
    /// when the run ends if SDK MCP servers, hooks or `can_use_tool` need the
    /// control channel, otherwise at once.
    pub async fn connect_with_stream<S>(&mut self, stream: S) -> Result<()>
    where
        S: Stream<Item = serde_json::Value> + Send + 'static,
    {
        self.connect().await?;
        self.runtime()?.spawn_stream_input(stream);
        Ok(())
    }

    fn runtime(&self) -> Result<&Runtime> {
        self.runtime
            .as_ref()
            .ok_or_else(|| CLIConnectionError::new("Not connected. Call connect() first.").into())
    }

    /// The runtime state, for work that outlives a borrow of the client.
    pub(crate) fn shared(&self) -> Result<Arc<Shared>> {
        Ok(Arc::clone(self.runtime()?.shared()))
    }

    /// Send `content` and collect the turn into a [`MessageResponse`].
    pub async fn send_message(
        &self,
        content: impl Into<UserMessageInput>,
    ) -> Result<MessageResponse> {
        self.query(content).await?;
        let messages = self.collect_response().await?;
        let mut content_parts: Vec<String> = Vec::new();
        let mut blocks: Vec<ContentBlock> = Vec::new();
        let mut usage: Option<HashMap<String, serde_json::Value>> = None;
        let mut stop_reason: Option<String> = None;
        let mut model = String::new();
        let mut session_id: Option<String> = None;

        for message in messages {
            match message {
                Message::Output(ClaudeOutput::Assistant(assistant)) => {
                    if model.is_empty() {
                        model.clone_from(&assistant.message.model);
                    }
                    if session_id.is_none() && !assistant.session_id.is_empty() {
                        session_id = Some(assistant.session_id);
                    }
                    for block in assistant.message.content {
                        match &block {
                            ContentBlock::Text(text) => content_parts.push(text.text.clone()),
                            ContentBlock::Thinking(thinking) => {
                                content_parts.push(thinking.thinking.clone())
                            }
                            _ => {}
                        }
                        blocks.push(block);
                    }
                }
                Message::Output(ClaudeOutput::Result(result)) => {
                    stop_reason = result.stop_reason;
                    if let Some(u) = result.usage.as_ref().and_then(json_map) {
                        usage = Some(u);
                    }
                    session_id = Some(result.session_id);
                }
                _ => {}
            }
        }

        Ok(MessageResponse {
            content: content_parts.join(""),
            blocks,
            model,
            stop_reason,
            session_id: session_id.unwrap_or_else(|| self.session_id.clone()),
            usage,
        })
    }

    /// Send a prompt with an empty `session_id`, as TS `query()` does for a
    /// string prompt.
    pub async fn query(&self, content: impl Into<UserMessageInput>) -> Result<()> {
        self.query_with_session_id(content, DEFAULT_SESSION_ID)
            .await
    }

    /// Send a prompt for `session_id`.
    pub async fn query_with_session_id(
        &self,
        content: impl Into<UserMessageInput>,
        session_id: impl Into<String>,
    ) -> Result<()> {
        let runtime = self.runtime()?;
        let message = user_message(&content.into(), &session_id.into());
        let shared = runtime.shared();
        shared.write_json(&shared.stamp(message)).await
    }

    /// Write every message of `stream` as given (apart from the
    /// `verbatim_prompts` stamp), then close stdin (TS `streamInput`): once
    /// the run ends when SDK MCP servers, hooks or `can_use_tool` need the
    /// control channel, otherwise at once. The session takes no prompt after
    /// this; use [`Self::query_stream`] to keep it open. Items are checked as
    /// TS does: an `update_environment_variables` item is skipped (with a
    /// warning), and a control message fails the call before stdin closes.
    pub async fn stream_input<S>(&self, stream: S) -> Result<()>
    where
        S: Stream<Item = serde_json::Value>,
    {
        let shared = Arc::clone(self.runtime()?.shared());
        shared.stream_input(stream).await
    }

    /// Stream prompt messages, filling in an empty `session_id` where a
    /// message has none. Unlike [`Self::stream_input`] (TS `streamInput`),
    /// stdin stays open for later prompts.
    pub async fn query_stream<S>(&self, stream: S) -> Result<()>
    where
        S: Stream<Item = serde_json::Value>,
    {
        self.query_stream_with_session_id(stream, DEFAULT_SESSION_ID)
            .await
    }

    /// [`Self::query_stream`] with an explicit default `session_id`.
    pub async fn query_stream_with_session_id<S>(
        &self,
        stream: S,
        session_id: impl Into<String>,
    ) -> Result<()>
    where
        S: Stream<Item = serde_json::Value>,
    {
        let shared = Arc::clone(self.runtime()?.shared());
        let session_id = session_id.into();
        futures::pin_mut!(stream);
        while let Some(mut message) = stream.next().await {
            if let Some(object) = message.as_object_mut() {
                object
                    .entry("session_id")
                    .or_insert_with(|| serde_json::Value::String(session_id.clone()));
            }
            let message = shared.stamp(message);
            // TS `streamInput`: a refused item fails this call, the session
            // goes on.
            if shared.check_prompt_item(&message)? {
                shared.write_json(&message).await?;
            }
        }
        Ok(())
    }

    /// Stream every message as it arrives until the CLI's output ends.
    ///
    /// Unknown message types are skipped; a malformed known message is
    /// yielded as an `Err` and the stream goes on. A fatal reader error (the
    /// CLI failing, or a [`crate::ResultError`] after an error result) is the
    /// last item. The stream does not borrow the client.
    pub fn receive_messages(&self) -> MessageStream {
        self.message_stream(false, false)
    }

    /// Stream messages up to and including the next `ResultMessage`.
    pub fn receive_response(&self) -> MessageStream {
        self.message_stream(true, false)
    }

    /// Collect [`Self::receive_response`] into a `Vec`, failing on the first
    /// error.
    pub async fn collect_response(&self) -> Result<Vec<Message>> {
        self.receive_response().try_collect().await
    }

    /// Collect [`Self::receive_messages`] into a `Vec` (until the CLI's
    /// output ends), failing on the first error.
    pub async fn collect_messages(&self) -> Result<Vec<Message>> {
        self.receive_messages().try_collect().await
    }

    fn message_stream(&self, stop_at_result: bool, exclusive: bool) -> MessageStream {
        let runtime = match self.runtime() {
            Ok(runtime) => runtime,
            Err(error) => return futures::stream::once(async move { Err(error) }).boxed(),
        };
        let history = Arc::clone(&self.history);
        let messages = if exclusive {
            runtime.exclusive_messages(stop_at_result)
        } else {
            runtime.messages(stop_at_result)
        };
        messages
            .inspect(move |item| {
                if let Ok(message) = item {
                    history
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(message.clone());
                }
            })
            .boxed()
    }

    /// Send `content` and stream the turn as [`StreamEvent`]s.
    ///
    /// Returns once the prompt is written; a background task forwards events
    /// as the messages arrive, until the turn's result. Errors (including a
    /// malformed message) arrive as [`StreamEvent::Error`].
    pub async fn stream_message(
        &self,
        content: impl Into<UserMessageInput>,
    ) -> Result<mpsc::UnboundedReceiver<StreamEvent>> {
        self.query(content).await?;
        let (tx, rx) = mpsc::unbounded_channel();
        // The forwarder owns the queue for the whole turn, so back-to-back
        // stream_message calls each get their own turn, in order.
        let messages = self.message_stream(true, true);
        let session_id = self.session_id.clone();
        tokio::spawn(async move { forward_events(messages, session_id, &tx).await });
        Ok(rx)
    }

    /// The messages received through the receive streams so far.
    pub async fn get_conversation_history(&self) -> Result<Vec<Message>> {
        Ok(self
            .history
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone())
    }

    /// Disconnect (alias of [`Self::disconnect`]).
    pub async fn abort(&mut self) -> Result<()> {
        self.disconnect().await
    }

    /// Close the session (TS `close`, awaited as TS `Query.cleanup`): flush
    /// the transcript mirror, cancel in-flight control handlers and close the
    /// transport. The subprocess CLI gets stdin EOF, then SIGTERM and SIGKILL
    /// in the background if it does not exit; this returns once it has
    /// exited or after 2 s. A materialized resume directory is removed in
    /// the background once the CLI has exited (TS `ift`).
    pub async fn disconnect(&mut self) -> Result<()> {
        self.disconnect_with(true).await
    }

    /// `disconnect`, or with `graceful == false` an abandoned session: the
    /// transport is aborted (the CLI is signalled without a stdin-EOF grace).
    async fn disconnect_with(&mut self, graceful: bool) -> Result<()> {
        let mut result = Ok(());
        if let Some(runtime) = self.runtime.take() {
            let shared = Arc::clone(runtime.shared());
            let (closed, transport) = if graceful {
                runtime.close().await
            } else {
                runtime.abort_close().await
            };
            result = closed;
            if self.custom_transport {
                self.transport = transport;
            }
            shared.settle_initialization_on_close();
            self.closed = Some(shared);
        }
        let exit = self.cli_exit.take();
        if let Some(materialized) = self.materialized_resume.take() {
            materialized.spawn_cleanup_after_exit(exit);
        }
        result
    }

    /// Disconnect and drop the client.
    pub async fn close(mut self) -> Result<()> {
        self.disconnect().await
    }

    /// Send a control request and wait for its response. There is no
    /// timeout, as in TS: the wait ends with the response, the end of the
    /// session, or the caller dropping the future (which sends
    /// `control_cancel_request`). A `subtype: "error"` answer is a
    /// [`ClaudeSDKError::ControlRequest`] with the CLI's message.
    pub(crate) async fn control(&self, request: serde_json::Value) -> Result<JsonMap> {
        self.runtime()?
            .shared()
            .send_control_request(request, None)
            .await
    }

    async fn control_as<T: serde::de::DeserializeOwned>(
        &self,
        request: serde_json::Value,
    ) -> Result<T> {
        let response = self.control(request).await?;
        Ok(serde_json::from_value(serde_json::Value::Object(response))?)
    }

    /// Interrupt the current turn (TS `interrupt()`). On CLIs with the
    /// `interrupt_receipt_v1` capability the result is the receipt of the
    /// queued messages that will still run; older CLIs give `None`.
    pub async fn interrupt(&self) -> Result<Option<InterruptReceipt>> {
        let response = self
            .control(serde_json::json!({"subtype": "interrupt"}))
            .await?;
        let strings = |key: &str| {
            response.get(key).and_then(|v| v.as_array()).map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(String::from))
                    .collect::<Vec<_>>()
            })
        };
        Ok(
            strings("still_queued").map(|still_queued| InterruptReceipt {
                still_queued,
                cancelled: strings("cancelled"),
            }),
        )
    }

    /// Change the permission mode (TS `setPermissionMode`). Returns the mode
    /// now in effect, which can differ from the one asked for; `None` when
    /// the answer names no known mode (`"manual"` reads as `Default`).
    pub async fn set_permission_mode(
        &self,
        mode: PermissionMode,
    ) -> Result<Option<PermissionMode>> {
        let response = self
            .control(serde_json::json!({
                "subtype": "set_permission_mode",
                "mode": mode,
            }))
            .await?;
        Ok(match response.get("mode").and_then(|v| v.as_str()) {
            Some("manual") => Some(PermissionMode::Default),
            Some(mode) => PermissionMode::from_wire(mode),
            None => None,
        })
    }

    /// Pin (`Some`) or clear (`None`) a per-MCP-server permission-mode
    /// override (TS `setMcpPermissionModeOverride`). Returns the CLI's
    /// `warning`, set when `server_name` matches no known server.
    pub async fn set_mcp_permission_mode_override(
        &self,
        server_name: impl Into<String>,
        mode: Option<McpPermissionModeOverride>,
    ) -> Result<Option<String>> {
        let response = self
            .control(serde_json::json!({
                "subtype": "set_mcp_permission_mode_override",
                "serverName": server_name.into(),
                "mode": mode,
            }))
            .await?;
        Ok(response
            .get("warning")
            .and_then(|v| v.as_str())
            .map(String::from))
    }

    /// Change the model (TS `setModel`); `None` leaves `model` out, as TS
    /// `setModel()` does.
    pub async fn set_model(&self, model: Option<String>) -> Result<()> {
        let mut request = serde_json::json!({"subtype": "set_model"});
        if let Some(model) = model {
            request["model"] = serde_json::Value::String(model);
        }
        self.control(request).await?;
        Ok(())
    }

    /// Set (or clear, with `None`) the thinking-token limit (TS
    /// `setMaxThinkingTokens`, deprecated there in favor of the `thinking`
    /// option). `thinking_display`: `None` keeps the session's display mode,
    /// `Some(None)` clears the override, `Some(Some(mode))` replaces it.
    pub async fn set_max_thinking_tokens(
        &self,
        max_thinking_tokens: Option<u64>,
        thinking_display: Option<Option<ThinkingDisplayOverride>>,
    ) -> Result<()> {
        let mut request = serde_json::json!({
            "subtype": "set_max_thinking_tokens",
            "max_thinking_tokens": max_thinking_tokens,
        });
        if let Some(display) = thinking_display {
            request["thinking_display"] = serde_json::json!(display);
        }
        self.control(request).await?;
        Ok(())
    }

    /// Merge `settings` into the flag settings layer (TS
    /// `applyFlagSettings`). A `null` value clears that key.
    pub async fn apply_flag_settings(&self, settings: JsonMap) -> Result<()> {
        self.control(serde_json::json!({
            "subtype": "apply_flag_settings",
            "settings": settings,
        }))
        .await?;
        Ok(())
    }

    /// Merge `settings` into a settings file through the CLI's own writer
    /// (TS `updateSettings`).
    pub async fn update_settings(
        &self,
        source: SettingsUpdateSource,
        settings: JsonMap,
    ) -> Result<()> {
        self.control(serde_json::json!({
            "subtype": "update_settings",
            "source": source,
            "settings": settings,
        }))
        .await?;
        Ok(())
    }

    /// Re-send `initialize` to the running CLI (TS `reinitialize`), for
    /// example after a transport gap. Permission and dialog requests the
    /// CLI is still blocked on come back in the response and are answered
    /// again; one still being answered is skipped, as TS, so callbacks should
    /// still be idempotent per request for one whose answer was lost.
    ///
    /// Returns the fresh response; [`Self::initialization_result`] keeps
    /// the first one. A response that does not confirm a fail-closed hook
    /// configuration or the delivered fields ends the session, as in TS.
    pub async fn reinitialize(&mut self) -> Result<InitializationResult> {
        let shared = Arc::clone(self.runtime()?.shared());
        shared.check_open_for_initialize()?;
        let response = shared
            .send_control_request(shared.initialize_request(), None)
            .await?;
        if let Err(error) = shared.check_initialize(&response, false) {
            let _ = self.disconnect().await;
            return Err(error);
        }
        Ok(serde_json::from_value(serde_json::Value::Object(response))?)
    }

    /// The available slash commands and skills (TS `supportedCommands`):
    /// once the initialize answer is in, the latest `commands_changed` list,
    /// else the answer's. Fails as [`Self::initialization_result`] does.
    pub async fn supported_commands(&self) -> Result<Vec<SlashCommand>> {
        let response = self.initialization().await?;
        if let Some(commands) = self.session_state()?.latest_commands() {
            return Ok(serde_json::from_value(commands)?);
        }
        Ok(
            serde_json::from_value::<InitializationResult>(serde_json::Value::Object(response))?
                .commands,
        )
    }

    /// The available models (TS `supportedModels`), from the initialize
    /// answer; fails as [`Self::initialization_result`] does.
    pub async fn supported_models(&self) -> Result<Vec<ModelInfo>> {
        Ok(self.initialization_result().await?.models)
    }

    /// The available subagents (TS `supportedAgents`), from the initialize
    /// answer; fails as [`Self::initialization_result`] does.
    pub async fn supported_agents(&self) -> Result<Vec<AgentInfo>> {
        Ok(self.initialization_result().await?.agents)
    }

    /// The authenticated account (TS `accountInfo`), from the initialize
    /// answer; fails as [`Self::initialization_result`] does.
    pub async fn account_info(&self) -> Result<AccountInfo> {
        Ok(self.initialization_result().await?.account)
    }

    /// Rewind tracked files to their state at `user_message_id` (TS
    /// `rewindFiles`; needs `enable_file_checkpointing`). With
    /// `dry_run: Some(true)` nothing changes and the result previews the
    /// rewind; `None` leaves `dry_run` out, as TS `rewindFiles(id)`.
    pub async fn rewind_files(
        &self,
        user_message_id: impl Into<String>,
        dry_run: Option<bool>,
    ) -> Result<RewindFilesResult> {
        let mut request = serde_json::json!({
            "subtype": "rewind_files",
            "user_message_id": user_message_id.into(),
        });
        if let Some(dry_run) = dry_run {
            request["dry_run"] = serde_json::Value::Bool(dry_run);
        }
        self.control_as(request).await
    }

    /// Seed the CLI's read-file cache with `path` read at `mtime` (floored
    /// milliseconds), so a later Edit does not need a fresh Read (TS
    /// `seedReadState`).
    pub async fn seed_read_state(&self, path: impl Into<String>, mtime: u64) -> Result<()> {
        self.control(serde_json::json!({
            "subtype": "seed_read_state",
            "path": path.into(),
            "mtime": mtime,
        }))
        .await?;
        Ok(())
    }

    /// Reconnect one MCP server (TS `reconnectMcpServer`).
    pub async fn reconnect_mcp_server(&self, server_name: impl Into<String>) -> Result<()> {
        self.control(serde_json::json!({
            "subtype": "mcp_reconnect",
            "serverName": server_name.into(),
        }))
        .await?;
        Ok(())
    }

    /// Enable or disable one MCP server (TS `toggleMcpServer`).
    pub async fn toggle_mcp_server(
        &self,
        server_name: impl Into<String>,
        enabled: bool,
    ) -> Result<()> {
        self.control(serde_json::json!({
            "subtype": "mcp_toggle",
            "serverName": server_name.into(),
            "enabled": enabled,
        }))
        .await?;
        Ok(())
    }

    /// Replace the session's dynamic MCP servers (TS `setMcpServers`): the
    /// stdio/SSE/HTTP `servers` the CLI runs and the in-process
    /// `sdk_servers` this client serves, keyed by name (an in-process server
    /// wins a name in both maps).
    ///
    /// As TS, the in-process table changes before the request is sent and
    /// stays changed if the request fails: a name missing from `sdk_servers`
    /// is removed, a new name is added, and a name already registered keeps
    /// its current server and timeout (remove it in one call and add it in
    /// the next to swap it) but takes the new per-tool policy when one is
    /// given (TS `setMcpServers`). Each in-process entry is sent as
    /// `{type: "sdk", name, timeout?, tools?}`. A tool call that is already running finishes on the server
    /// it started on. See TS `setMcpServers` for which CLI-side servers an
    /// omitted name leaves running.
    pub async fn set_mcp_servers(
        &self,
        servers: HashMap<String, crate::types::MCPServerConfig>,
        sdk_servers: HashMap<String, crate::mcp::SimpleMCPServer>,
    ) -> Result<McpSetServersResult> {
        self.set_mcp_servers_with_options(servers, sdk_servers, SetMcpServersOptions::default())
            .await
    }

    /// [`Self::set_mcp_servers`] with TS `setMcpServers`'s options.
    pub async fn set_mcp_servers_with_options(
        &self,
        servers: HashMap<String, crate::types::MCPServerConfig>,
        sdk_servers: HashMap<String, crate::mcp::SimpleMCPServer>,
        options: SetMcpServersOptions,
    ) -> Result<McpSetServersResult> {
        let shared = self.runtime()?.shared();
        let mut wire: std::collections::BTreeMap<String, serde_json::Value> = servers
            .into_iter()
            .map(|(name, config)| Ok((name, serde_json::to_value(config)?)))
            .collect::<Result<_>>()?;
        {
            let mut table = shared
                .sdk_mcp_servers()
                .write()
                .unwrap_or_else(|e| e.into_inner());
            table.retain(|name, _| sdk_servers.contains_key(name));
            for (name, server) in sdk_servers {
                let server = match table.entry(name.clone()) {
                    std::collections::hash_map::Entry::Occupied(registered) => {
                        registered.get().update_from(&server);
                        registered.into_mut()
                    }
                    std::collections::hash_map::Entry::Vacant(slot) => {
                        slot.insert(Arc::new(server))
                    }
                };
                let mut entry = serde_json::Map::new();
                entry.insert("type".to_string(), "sdk".into());
                entry.insert("name".to_string(), name.clone().into());
                entry.extend(server.wire_settings());
                wire.insert(name, serde_json::Value::Object(entry));
            }
        }
        let mut request = serde_json::json!({
            "subtype": "mcp_set_servers",
            "servers": wire,
        });
        if options.connect_in_background {
            request["connect_in_background"] = true.into();
        }
        self.control_as(request).await
    }

    /// Read one `ui://` resource from an MCP server the CLI connected (TS
    /// `readMcpResource`, alpha). The contents are untrusted.
    pub async fn read_mcp_resource(
        &self,
        server_name: impl Into<String>,
        uri: impl Into<String>,
    ) -> Result<McpReadResourceResponse> {
        self.control_as(serde_json::json!({
            "subtype": "mcp_read_resource",
            "serverName": server_name.into(),
            "uri": uri.into(),
        }))
        .await
    }

    /// Stop a running task (TS `stopTask`).
    pub async fn stop_task(&self, task_id: impl Into<String>) -> Result<()> {
        self.control(serde_json::json!({
            "subtype": "stop_task",
            "task_id": task_id.into(),
        }))
        .await?;
        Ok(())
    }

    /// Move foreground tasks to the background (TS `backgroundTasks`): the
    /// one started by `tool_use_id`, or all of them. `false` only when
    /// `tool_use_id` matched no foreground task.
    pub async fn background_tasks(&self, tool_use_id: Option<String>) -> Result<bool> {
        let mut request = serde_json::json!({"subtype": "background_tasks"});
        if let Some(id) = tool_use_id {
            request["tool_use_id"] = serde_json::Value::String(id);
        }
        let response = self.control(request).await?;
        Ok(response
            .get("backgrounded")
            .and_then(|v| v.as_bool())
            .unwrap_or(true))
    }

    /// The MCP servers' status (TS `mcpServerStatus`): the `mcpServers`
    /// list of [`Self::get_mcp_status`].
    pub async fn mcp_server_status(&self) -> Result<Vec<MCPServerStatus>> {
        Ok(self.get_mcp_status().await?.mcp_servers)
    }

    /// The whole `mcp_status` answer (TS `getMcpStatus`, which `sdk.d.ts`
    /// does not declare).
    pub async fn get_mcp_status(&self) -> Result<MCPStatusResponse> {
        self.control_as(serde_json::json!({"subtype": "mcp_status"}))
            .await
    }

    /// The context-window usage by category (TS `getContextUsage`).
    /// `detail`: `Summary` skips the per-category token counts; the CLI
    /// defaults to `Full`.
    pub async fn get_context_usage(
        &self,
        detail: Option<ContextUsageDetail>,
    ) -> Result<ContextUsageResponse> {
        let mut request = serde_json::json!({"subtype": "get_context_usage"});
        if let Some(detail) = detail {
            request["detail"] = serde_json::json!(detail);
        }
        self.control_as(request).await
    }

    /// The data behind `/usage` (TS
    /// `usage_EXPERIMENTAL_MAY_CHANGE_DO_NOT_RELY_ON_THIS_API_YET`,
    /// `SDKControlGetUsageResponse`), untyped because TS marks it unstable.
    pub async fn usage_experimental_may_change_do_not_rely_on_this_api_yet(
        &self,
        skip_behaviors: bool,
    ) -> Result<JsonMap> {
        let mut request = serde_json::json!({"subtype": "get_usage"});
        if skip_behaviors {
            request["skip_behaviors"] = serde_json::Value::Bool(true);
        }
        self.control(request).await
    }

    /// Read a file from the session's filesystem, under the Read tool's
    /// permission rules (TS `readFile`). `None` on any failure: permission
    /// denied, missing file, transport error or not connected. An answer
    /// that does not decode is still returned, as TS returns it unchecked:
    /// its keys are in [`ReadFileResponse::extra`].
    pub async fn read_file(
        &self,
        path: impl Into<String>,
        max_bytes: Option<u64>,
        encoding: Option<ReadFileEncoding>,
    ) -> Option<ReadFileResponse> {
        let mut request = serde_json::json!({"subtype": "read_file", "path": path.into()});
        if let Some(max_bytes) = max_bytes {
            request["max_bytes"] = serde_json::json!(max_bytes);
        }
        if let Some(encoding) = encoding {
            request["encoding"] = serde_json::json!(encoding);
        }
        let response = self.control(request).await.ok()?;
        Some(
            serde_json::from_value(serde_json::Value::Object(response.clone())).unwrap_or(
                ReadFileResponse {
                    extra: response,
                    ..Default::default()
                },
            ),
        )
    }

    /// Reload plugins from disk (TS `reloadPlugins`). With
    /// `refuse_if_busy`, a busy session fails the call with
    /// `error_code() == Some("reload_plugins_busy")`.
    pub async fn reload_plugins(
        &self,
        options: ReloadPluginsOptions,
    ) -> Result<ReloadPluginsResponse> {
        let mut request = serde_json::json!({"subtype": "reload_plugins"});
        if options.hold_on_cache_impact {
            request["hold_on_cache_impact"] = serde_json::Value::Bool(true);
        }
        if !options.add_plugins.is_empty() {
            request["add_plugins"] = serde_json::to_value(&options.add_plugins)?;
        }
        if options.refuse_if_busy {
            request["refuse_if_busy"] = serde_json::Value::Bool(true);
        }
        self.control_as(request).await
    }

    /// Reload skills from disk (TS `reloadSkills`).
    pub async fn reload_skills(&self) -> Result<ReloadSkillsResponse> {
        self.control_as(serde_json::json!({"subtype": "reload_skills"}))
            .await
    }

    /// Re-read the output-style directories (TS `reloadOutputStyles`).
    pub async fn reload_output_styles(&self) -> Result<ReloadOutputStylesResponse> {
        self.control_as(serde_json::json!({"subtype": "reload_output_styles"}))
            .await
    }

    /// Report the SessionStart/Setup hooks the CLI runs during the next
    /// `connect`, which then has no initialize timeout of its own.
    pub(crate) fn observe_startup_hooks(
        &mut self,
    ) -> tokio::sync::watch::Receiver<crate::alpha::StartupHooks> {
        let (tx, rx) = tokio::sync::watch::channel(Default::default());
        self.startup_hooks = Some(Arc::new(tx));
        rx
    }

    /// Wait for the initialize answer (TS `await this.initialization`).
    pub(crate) async fn initialization(&self) -> Result<JsonMap> {
        self.session_state()?.initialization().await
    }

    /// The connected session's state, else the last one's after a
    /// disconnect.
    fn session_state(&self) -> Result<&Arc<Shared>> {
        match (&self.runtime, &self.closed) {
            (Some(runtime), _) => Ok(runtime.shared()),
            (None, Some(closed)) => Ok(closed),
            (None, None) => {
                Err(CLIConnectionError::new("Not connected. Call connect() first.").into())
            }
        }
    }

    /// The first initialize response: commands, models, agents, account and
    /// output styles (TS `initializationResult()`).
    ///
    /// Waits for the answer, without a limit, as TS. Fails with the error
    /// initialize ended with (the CLI's error answer, or the error the
    /// session ended with before the answer), and with `CLIConnectionError`
    /// when not connected.
    pub async fn initialization_result(&self) -> Result<InitializationResult> {
        let response = self.initialization().await?;
        Ok(serde_json::from_value(serde_json::Value::Object(response))?)
    }
}

impl Drop for ClaudeAgentClient {
    /// A client dropped while connected is closed in the background (the CLI
    /// is killed outright if no Tokio runtime is available).
    fn drop(&mut self) {
        let runtime = self.runtime.take();
        let materialized = self.materialized_resume.take();
        let exit = self.cli_exit.take();
        if runtime.is_none() && materialized.is_none() {
            return;
        }
        match tokio::runtime::Handle::try_current() {
            Ok(handle) => {
                handle.spawn(async move {
                    if let Some(runtime) = runtime {
                        let _ = runtime.close().await;
                    }
                    if let Some(materialized) = materialized {
                        materialized.spawn_cleanup_after_exit(exit);
                    }
                });
            }
            Err(_) => {
                drop(runtime);
                if let Some(materialized) = materialized {
                    materialized.cleanup_blocking();
                }
            }
        }
    }
}

/// The user message written for a prompt. Text goes as one text block, as
/// TS `DU` writes a string prompt.
pub(crate) fn user_message(content: &UserMessageInput, session_id: &str) -> serde_json::Value {
    let content = match content {
        UserMessageInput::Text(text) => serde_json::json!([{"type": "text", "text": text}]),
        blocks => blocks.to_content_value(),
    };
    serde_json::json!({
        "type": "user",
        "session_id": session_id,
        "message": {"role": "user", "content": content},
        "parent_tool_use_id": null,
    })
}

/// Map a message stream to [`StreamEvent`]s until it ends or the receiver
/// is dropped.
async fn forward_events(
    mut messages: MessageStream,
    session_id: String,
    tx: &mpsc::UnboundedSender<StreamEvent>,
) {
    while let Some(item) = messages.next().await {
        let events = match item {
            Ok(message) => stream_events_from_message(&message, &session_id),
            Err(error) => vec![StreamEvent::Error(error.to_string())],
        };
        for event in events {
            if tx.send(event).is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_send_sync<T: Send + Sync>() {}
    fn assert_send<T: Send>() {}

    #[test]
    fn client_and_streams_are_thread_safe() {
        assert_send_sync::<ClaudeAgentClient>();
        assert_send::<MessageStream>();
    }
}
