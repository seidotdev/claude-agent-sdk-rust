//! In-process (SDK) MCP servers: the JSON-RPC side of the CLI's `mcp_message`
//! control requests.
//!
//! Answers the CLI's `mcp_message` requests for in-process servers (TS
//! `processControlRequest` and `createSdkMcpServer`, whose `McpServer` this
//! follows): `initialize` (with protocol-version negotiation), `ping`,
//! `tools/list`, `tools/call` (input-schema validation, `isError` results),
//! notification acks and `notifications/cancelled`. A request id already in
//! flight is run again, as TS's `Protocol` (`pI`) does, and answers are
//! routed to control requests by server and id as TS `Query` does
//! (`pendingMcpResponses`, `sendMcpServerMessageToCli`).

use std::cell::Cell;
use std::collections::HashMap;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use crate::mcp::{MCPContent, MCPTool, SdkMcpToolHandler, SdkMcpToolResult, SimpleMCPServer};
use futures::future::{AbortHandle, Abortable};
use futures::FutureExt;
use serde_json::{json, Map, Value};

/// Protocol revisions `initialize` accepts (TS `fq`).
pub const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &[
    "2025-11-25",
    "2025-06-18",
    "2025-03-26",
    "2024-11-05",
    "2024-10-07",
];

/// What `initialize` answers when the client asks for a revision it does not
/// support (TS `yD`).
pub const LATEST_PROTOCOL_VERSION: &str = "2025-11-25";

/// JSON-RPC "method not found".
pub const METHOD_NOT_FOUND: i64 = -32601;
/// JSON-RPC "invalid params".
pub const INVALID_PARAMS: i64 = -32602;
/// JSON-RPC "internal error".
pub const INTERNAL_ERROR: i64 = -32603;

/// Error text of an `mcp_message` for a server that is not registered (TS
/// `Ese`), followed by `: <server_name>`.
pub const SDK_MCP_SERVER_NOT_FOUND: &str = "SDK MCP server not found";

// ---------------------------------------------------------------------------
// In-flight requests
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub(crate) struct InFlightEntry {
    token: u64,
    method: String,
    abort: AbortHandle,
}

/// Requests a server is currently answering, keyed by JSON-encoded id.
pub(crate) type InFlightTable = Arc<Mutex<HashMap<String, InFlightEntry>>>;

static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

/// TS `$d`: the id prefix of TS's own manifest-capture requests.
const MANIFEST_CAPTURE_PREFIX: &str = "sdk-manifest-capture:";

/// A session's routing of in-process server answers (TS `Query`'s
/// `pendingMcpResponses` and `sendMcpServerMessageToCli`): an `mcp_message`
/// request waits under `<server>:<String(id)>`, a later request with the
/// same key takes the slot over (the earlier one is never answered), and
/// an answer with no waiting request goes to the CLI as a new
/// `mcp_message` control request.
#[derive(Default)]
#[non_exhaustive]
pub struct McpRouting {
    pending: Mutex<HashMap<String, tokio::sync::oneshot::Sender<Value>>>,
    /// Writes a frame to the CLI; set by the session runtime. Without it
    /// (a bare control-request answer) requests are answered inline.
    write: std::sync::OnceLock<Box<dyn Fn(Value) + Send + Sync>>,
    /// Server calls still running, stopped when the session closes (TS
    /// `Protocol._onclose` aborts them).
    tasks: Mutex<Vec<tokio::task::AbortHandle>>,
}

impl std::fmt::Debug for McpRouting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpRouting").finish_non_exhaustive()
    }
}

impl McpRouting {
    /// Route server answers that wait for no request to `write`.
    pub(crate) fn set_writer(&self, write: impl Fn(Value) + Send + Sync + 'static) {
        let _ = self.write.set(Box::new(write));
    }

    /// Stop every server call still running.
    pub(crate) fn abort_tasks(&self) {
        for task in self
            .tasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
        {
            task.abort();
        }
    }

    /// TS `sendMcpServerMessageToCli`.
    fn deliver(&self, server_name: &str, message: Value) {
        let id = message.get("id").filter(|id| !id.is_null());
        if let (false, Some(id)) = (message.get("method").is_some(), id) {
            let key = format!("{server_name}:{}", js_string(Some(id)));
            let waiting = self
                .pending
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&key);
            if let Some(waiting) = waiting {
                let _ = waiting.send(message);
                return;
            }
            if id
                .as_str()
                .is_some_and(|id| id.starts_with(MANIFEST_CAPTURE_PREFIX))
            {
                tracing::debug!(
                    "[Query.sendMcpServerMessageToCli] Dropping late manifest-capture reply from '{server_name}' ({})",
                    js_string(Some(id))
                );
                return;
            }
        }
        if let Some(write) = self.write.get() {
            write(json!({
                "type": "control_request",
                "request_id": uuid::Uuid::new_v4().to_string(),
                "request": {"subtype": "mcp_message", "server_name": server_name, "message": message},
            }));
        }
    }
}

struct InFlightGuard {
    table: InFlightTable,
    key: String,
    token: u64,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        let mut table = self.table.lock().unwrap_or_else(|e| e.into_inner());
        if table.get(&self.key).map(|entry| entry.token) == Some(self.token) {
            table.remove(&self.key);
        }
    }
}

fn id_key(id: &Value) -> String {
    serde_json::to_string(id).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Control-request entry points
// ---------------------------------------------------------------------------

/// The replaceable table of in-process servers (`set_mcp_servers`,
/// DECISIONS Q9). Readers clone a server's `Arc` under a short read lock and
/// release it before any await, so a replacement never waits on a tool call
/// and a call already running finishes on the server it started on.
pub type SdkMcpTable = Arc<RwLock<HashMap<String, Arc<SimpleMCPServer>>>>;

/// Answer an `mcp_message` control request (`request` is the inner
/// `request` object), as TS `processControlRequest` does. `Ok(None)`: TS
/// leaves the request unanswered (a cancelled or unanswered JSON-RPC
/// request). `Err`: the control error text.
pub async fn answer_mcp_control_request(
    servers: &HashMap<String, SimpleMCPServer>,
    request: &Map<String, Value>,
) -> Result<Option<Value>, String> {
    let server = request
        .get("server_name")
        .and_then(Value::as_str)
        .and_then(|name| servers.get(name));
    let routing = Arc::new(McpRouting::default());
    answer_control(server.map(Served::Borrowed), request, &routing).await
}

/// [`answer_mcp_control_request`] against the live, replaceable table.
pub(crate) async fn answer_mcp_control_request_in(
    servers: &SdkMcpTable,
    request: &Map<String, Value>,
    routing: &Arc<McpRouting>,
) -> Result<Option<Value>, String> {
    let server = request
        .get("server_name")
        .and_then(Value::as_str)
        .and_then(|name| {
            servers
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .get(name)
                .cloned()
        });
    answer_control(server.map(Served::Shared), request, routing).await
}

/// The server an `mcp_message` is for.
enum Served<'a> {
    Borrowed(&'a SimpleMCPServer),
    Shared(Arc<SimpleMCPServer>),
}

impl Served<'_> {
    fn get(&self) -> &SimpleMCPServer {
        match self {
            Served::Borrowed(server) => server,
            Served::Shared(server) => server,
        }
    }
}

async fn answer_control(
    server: Option<Served<'_>>,
    request: &Map<String, Value>,
    routing: &Arc<McpRouting>,
) -> Result<Option<Value>, String> {
    let Some(served) = server else {
        return Err(format!(
            "{SDK_MCP_SERVER_NOT_FOUND}: {}",
            js_string(request.get("server_name"))
        ));
    };
    let message = request.get("message");
    // TS `Ose`: `"method" in m && "id" in m && m.id !== null`; `in` throws on
    // a primitive.
    let object = match message {
        Some(Value::Object(object)) => Some(object),
        Some(Value::Array(_)) => None,
        other => {
            return Err(format!(
                "Cannot use 'in' operator to search for 'method' in {}",
                js_string(other)
            ))
        }
    };
    let is_request = object.is_some_and(|object| {
        object.contains_key("method") && object.get("id").is_some_and(|id| !id.is_null())
    });
    let message = message.expect("checked above");
    let server = served.get();
    if is_request {
        // TS `handleMcpControlRequest`, then the server's answer through
        // `sendMcpServerMessageToCli`.
        let name = js_string(request.get("server_name"));
        let id = object.and_then(|object| object.get("id"));
        let key = format!("{name}:{}", js_string(id));
        let (slot, mut answer) = tokio::sync::oneshot::channel();
        routing
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key.clone(), slot);
        match (&served, routing.write.get()) {
            // In a session the call runs on its own, as TS's server does:
            // its answer may settle another request, or none.
            (Served::Shared(server), Some(_)) => {
                let (server, message) = (Arc::clone(server), message.clone());
                let task_routing = Arc::clone(routing);
                let task = tokio::spawn(async move {
                    if let Some(response) = handle_message(&server, &message).await {
                        task_routing.deliver(&name, response);
                    }
                });
                let mut tasks = routing.tasks.lock().unwrap_or_else(|e| e.into_inner());
                tasks.retain(|task| !task.is_finished());
                tasks.push(task.abort_handle());
            }
            // Answered inline, nothing else can settle the request later.
            _ => {
                if let Some(response) = handle_message(server, message).await {
                    routing.deliver(&name, response);
                }
                routing
                    .pending
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&key);
                return Ok(answer
                    .try_recv()
                    .ok()
                    .map(|response| json!({ "mcp_response": response })));
            }
        }
        return Ok(answer
            .await
            .ok()
            .map(|response| json!({ "mcp_response": response })));
    }
    // TS hands it to the server's `onmessage`, which runs it only as a
    // notification.
    if kind(message) == Kind::Notification {
        handle_notification(
            server,
            message["method"].as_str().unwrap_or_default(),
            message,
        )
        .await;
    }
    Ok(Some(
        json!({"mcp_response": {"jsonrpc": "2.0", "result": {}, "id": 0}}),
    ))
}

/// TS `Nse`: how long the manifest capture may hold the first initialize.
const MANIFEST_CAPTURE_MS: u64 = 250;

/// TS `ph.initialize` / `captureSdkMcpServerManifests`: before the first
/// initialize, hand each in-process server `initialize`,
/// `notifications/initialized` and, when it declares tools, `tools/list`,
/// and return their results (initialize `sdkMcpServerManifests`) so the CLI
/// skips those round trips. Servers that answer with an error, or not
/// within 250 ms, are left to the CLI. `None`: no server, nothing
/// captured, or `CLAUDE_AGENT_SDK_DISABLE_MCP_MANIFESTS` set in this
/// process.
pub(crate) async fn capture_manifests(servers: &SdkMcpTable) -> Option<Map<String, Value>> {
    use futures::stream::{FuturesUnordered, StreamExt};
    if crate::internal::transport::env_flag(
        std::env::var("CLAUDE_AGENT_SDK_DISABLE_MCP_MANIFESTS")
            .ok()
            .as_ref(),
    ) {
        return None;
    }
    let mut servers: Vec<(String, Arc<SimpleMCPServer>)> = servers
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|(name, server)| (name.clone(), Arc::clone(server)))
        .collect();
    if servers.is_empty() {
        return None;
    }
    servers.sort_by(|a, b| a.0.cmp(&b.0));
    let started = std::time::Instant::now();
    let total = servers.len();
    let mut pending: FuturesUnordered<_> = servers
        .iter()
        .map(|(name, server)| async move { (name, capture_manifest(name, server).await) })
        .collect();
    let mut manifests = Map::new();
    let deadline = tokio::time::sleep(std::time::Duration::from_millis(MANIFEST_CAPTURE_MS));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            next = pending.next() => match next {
                Some((name, Some(manifest))) => {
                    manifests.insert(name.clone(), manifest);
                }
                Some((_, None)) => {}
                None => break,
            },
            () = &mut deadline => {
                tracing::warn!(
                    "[Query.captureSdkMcpServerManifests] {}/{total} in-process MCP servers captured within {MANIFEST_CAPTURE_MS} ms; the rest will handshake over the control channel",
                    manifests.len()
                );
                break;
            }
        }
    }
    if manifests.is_empty() {
        return None;
    }
    tracing::debug!(
        "[Query.captureSdkMcpServerManifests] manifests for [{}] captured in {} ms",
        manifests.keys().cloned().collect::<Vec<_>>().join(", "),
        started.elapsed().as_millis()
    );
    Some(manifests)
}

/// One server's handshake for [`capture_manifests`] (TS `r` in
/// `captureSdkMcpServerManifests`).
async fn capture_manifest(name: &str, server: &SimpleMCPServer) -> Option<Value> {
    let ask = |id: &str, method: &str, params: Option<Value>| {
        let mut message = json!({
            "jsonrpc": "2.0",
            "id": format!("{MANIFEST_CAPTURE_PREFIX}{id}"),
            "method": method,
        });
        if let Some(params) = params {
            message["params"] = params;
        }
        async move {
            match handle_message(server, &message).await {
                Some(answer) => answer,
                // TS waits for an answer that never comes: the deadline ends it.
                None => std::future::pending().await,
            }
        }
    };
    let leave = |step: &str, answer: &Value| {
        tracing::warn!(
            "[Query.captureSdkMcpServerManifests] '{name}' answered {step} with an error; leaving it to the CLI: {}",
            crate::sessions::js::json_stringify(answer)
        );
    };
    let null_result = || {
        tracing::warn!(
            "[Query.captureSdkMcpServerManifests] '{name}': TypeError: Cannot read properties of null (reading 'capabilities'); the CLI will handshake it over the control channel"
        );
    };
    let initialize = ask(
        "initialize",
        "initialize",
        Some(json!({
            "protocolVersion": LATEST_PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": {
                "name": "claude-code",
                "title": "Claude Code",
                "description": "Anthropic's agentic coding tool",
                "websiteUrl": "https://claude.com/claude-code",
                "version": crate::TS_SDK_PARITY_VERSION,
            },
        })),
    )
    .await;
    let Some(initialize_result) = initialize.get("result").cloned() else {
        leave("initialize", &initialize);
        return None;
    };
    handle_message(
        server,
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    )
    .await;
    if initialize_result.is_null() {
        null_result();
        return None;
    }
    let lists_tools = initialize_result
        .get("capabilities")
        .and_then(Value::as_object)
        .and_then(|capabilities| capabilities.get("tools"))
        .is_some_and(|tools| !tools.is_null());
    let mut manifest = json!({"initializeResult": initialize_result});
    if lists_tools {
        let listed = ask("tools-list", "tools/list", None).await;
        let Some(tools_result) = listed.get("result") else {
            leave("tools/list", &listed);
            return None;
        };
        if tools_result.is_null() {
            tracing::warn!(
                "[Query.captureSdkMcpServerManifests] '{name}': TypeError: Cannot read properties of null (reading 'nextCursor'); the CLI will handshake it over the control channel"
            );
            return None;
        }
        // A paginated listing is left to the CLI.
        if tools_result.get("nextCursor").is_none() {
            manifest["toolsListResult"] = tools_result.clone();
        }
    }
    Some(manifest)
}

/// JS `String(value)` for a JSON value (`undefined` when absent).
fn js_string(value: Option<&Value>) -> String {
    match value {
        None => "undefined".to_string(),
        Some(Value::Null) => "null".to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => {
            crate::sessions::js::number_to_string(n.as_f64().unwrap_or(f64::NAN))
        }
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| match item {
                Value::Null => String::new(),
                item => js_string(Some(item)),
            })
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Object(_)) => "[object Object]".to_string(),
    }
}

/// Handle one raw JSON-RPC message for `server`. `None` for notifications and
/// responses.
pub(crate) async fn handle_message(server: &SimpleMCPServer, message: &Value) -> Option<Value> {
    let method = || message["method"].as_str().unwrap_or_default();
    match kind(message) {
        Kind::Request => handle_request(server, message["id"].clone(), method(), message).await,
        Kind::Notification => {
            handle_notification(server, method(), message).await;
            None
        }
        // TS `_onresponse` (no request of ours waits) or `onerror`: no
        // answer.
        Kind::Response | Kind::Unknown => None,
    }
}

/// What TS `Protocol` (`pI.connect`'s `onmessage`) takes a message for.
#[derive(PartialEq)]
enum Kind {
    Response,
    Request,
    Notification,
    Unknown,
}

/// The MCP JSON-RPC schemas TS checks with zod 4: `RD`/`OD` (a response or
/// an error), `_q` (a request), `Sq` (a notification). Each is strict (no
/// other keys) and needs `jsonrpc: "2.0"`; an id is a string or a safe
/// integer; `params`, `result` and `_meta` are objects (`bD`: a
/// `progressToken` id and a related task with a string `taskId`).
fn kind(message: &Value) -> Kind {
    let Some(object) = message.as_object() else {
        return Kind::Unknown;
    };
    let only = |keys: &[&str]| object.keys().all(|key| keys.contains(&key.as_str()));
    let is_id = |id: &Value| {
        id.is_string()
            || id
                .as_f64()
                .is_some_and(|n| n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.0)
    };
    let meta_ok = |holder: &Map<String, Value>| match holder.get("_meta") {
        None => true,
        Some(Value::Object(meta)) => {
            meta.get("progressToken").is_none_or(is_id)
                && meta
                    .get("io.modelcontextprotocol/related-task")
                    .is_none_or(|task| task.get("taskId").is_some_and(Value::is_string))
        }
        Some(_) => false,
    };
    let params_ok = || match object.get("params") {
        None => true,
        Some(Value::Object(params)) => meta_ok(params),
        Some(_) => false,
    };
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Kind::Unknown;
    }
    let id = object.get("id");
    let response = only(&["jsonrpc", "id", "result"])
        && id.is_some_and(is_id)
        && matches!(object.get("result"), Some(Value::Object(result)) if meta_ok(result));
    let error = only(&["jsonrpc", "id", "error"])
        && id.is_none_or(is_id)
        && object.get("error").is_some_and(|error| {
            error.is_object()
                && error
                    .get("code")
                    .is_some_and(|code| is_id(code) && !code.is_string())
                && error.get("message").is_some_and(Value::is_string)
        });
    let method = object.get("method").is_some_and(Value::is_string);
    if response || error {
        Kind::Response
    } else if only(&["jsonrpc", "id", "method", "params"])
        && id.is_some_and(is_id)
        && method
        && params_ok()
    {
        Kind::Request
    } else if only(&["jsonrpc", "method", "params"]) && method && params_ok() {
        Kind::Notification
    } else {
        Kind::Unknown
    }
}

async fn handle_notification(server: &SimpleMCPServer, method: &str, message: &Value) {
    if method == "notifications/cancelled" {
        if let Some(request_id) = message.pointer("/params/requestId") {
            let table = server.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = table.get(&id_key(request_id)) {
                // The handshake itself is never cancelled.
                if entry.method != "initialize" {
                    entry.abort.abort();
                }
            }
        }
    }
    if let Some(custom) = &server.custom {
        let forwarded = AssertUnwindSafe(custom.handle_message(message.clone()))
            .catch_unwind()
            .await;
        match forwarded {
            Ok(Ok(_)) => {}
            Ok(Err(error)) => tracing::debug!(
                server = %server.name,
                method,
                %error,
                "SDK MCP server failed to handle a notification"
            ),
            Err(_) => tracing::debug!(
                server = %server.name,
                method,
                "SDK MCP server panicked handling a notification"
            ),
        }
    }
}

async fn handle_request(
    server: &SimpleMCPServer,
    id: Value,
    method: &str,
    message: &Value,
) -> Option<Value> {
    let key = id_key(&id);
    let token = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
    let (abort, registration) = AbortHandle::new_pair();
    {
        // TS `_onrequest`: a reused id takes over the id's cancellation;
        // the earlier request still runs and answers.
        let mut table = server.in_flight.lock().unwrap_or_else(|e| e.into_inner());
        table.insert(
            key.clone(),
            InFlightEntry {
                token,
                method: method.to_string(),
                abort,
            },
        );
    }
    let _guard = InFlightGuard {
        table: Arc::clone(&server.in_flight),
        key,
        token,
    };

    let dispatch = async {
        match &server.custom {
            Some(custom) => match custom.handle_message(message.clone()).await {
                Ok(Some(response)) => Some(response),
                // TS leaves a request the server never answers unanswered.
                Ok(None) => None,
                Err(error) => Some(jsonrpc_error(id.clone(), INTERNAL_ERROR, &error)),
            },
            None => Some(match dispatch_builtin(server, method, message).await {
                Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
                Err((code, text)) => jsonrpc_error(id.clone(), code, &text),
            }),
        }
    };
    match Abortable::new(AssertUnwindSafe(dispatch).catch_unwind(), registration).await {
        Ok(Ok(response)) => response,
        Ok(Err(panic)) => Some(jsonrpc_error(
            id.clone(),
            INTERNAL_ERROR,
            &panic_message(panic.as_ref()),
        )),
        // TS `Protocol` drops the answer of a cancelled request.
        Err(_aborted) => None,
    }
}

async fn dispatch_builtin(
    server: &SimpleMCPServer,
    method: &str,
    message: &Value,
) -> Result<Value, (i64, String)> {
    match method {
        "initialize" => {
            let requested = message
                .pointer("/params/protocolVersion")
                .and_then(|v| v.as_str());
            let protocol_version = requested
                .filter(|version| SUPPORTED_PROTOCOL_VERSIONS.contains(version))
                .unwrap_or(LATEST_PROTOCOL_VERSION);
            // TS `k8e` declares `tools: {}`; registering a tool adds
            // `listChanged: true`.
            let tools = if server.tools.is_empty() {
                json!({})
            } else {
                json!({"listChanged": true})
            };
            let mut result = json!({
                "protocolVersion": protocol_version,
                "capabilities": {"tools": tools},
                "serverInfo": {
                    "name": server.name(),
                    "version": server.version(),
                },
            });
            if let Some(instructions) = &server.instructions {
                result["instructions"] = json!(instructions);
            }
            Ok(result)
        }
        "ping" => Ok(json!({})),
        // TS registers the tools handlers with the first tool.
        "tools/list" | "tools/call" if server.tools.is_empty() => {
            Err((METHOD_NOT_FOUND, "Method not found".to_string()))
        }
        "tools/list" => Ok(json!({
            "tools": server
                .tools
                .iter()
                .map(|entry| listed_tool(server, entry))
                .collect::<Vec<_>>(),
        })),
        "tools/call" => {
            let params = message.get("params").and_then(|v| v.as_object());
            let name = params
                .and_then(|params| params.get("name"))
                .and_then(|v| v.as_str());
            let arguments = params.and_then(|params| params.get("arguments"));
            let arguments = match arguments {
                None | Some(Value::Null) => Value::Object(Map::new()),
                Some(Value::Object(arguments)) => Value::Object(arguments.clone()),
                Some(_) => {
                    return Err((INVALID_PARAMS, "Invalid request parameters".to_string()));
                }
            };
            let Some(name) = name else {
                return Err((INVALID_PARAMS, "Invalid request parameters".to_string()));
            };
            let result = run_tool(server, name, arguments).await;
            Ok(result_to_wire(result))
        }
        _ => Err((METHOD_NOT_FOUND, "Method not found".to_string())),
    }
}

// ---------------------------------------------------------------------------
// Tools
// ---------------------------------------------------------------------------

/// Run a tool the way `tools/call` does: unknown tools,
/// invalid arguments, handler errors and panics are all `isError` results.
pub(crate) async fn run_tool(
    server: &SimpleMCPServer,
    name: &str,
    arguments: Value,
) -> SdkMcpToolResult {
    let Some(entry) = server.tools.iter().find(|entry| entry.tool.name == name) else {
        return SdkMcpToolResult::error(format!(
            "MCP error {INVALID_PARAMS}: Tool {name} not found"
        ));
    };
    if entry.validate_input {
        match validate_arguments(&arguments, &entry.tool.input_schema) {
            Ok(()) => {}
            Err(ValidationFailure::Schema(message)) => return SdkMcpToolResult::error(message),
            Err(ValidationFailure::Instance(message)) => {
                return SdkMcpToolResult::error(format!(
                    "MCP error {INVALID_PARAMS}: Input validation error: Invalid arguments for \
                     tool {name}: {message}"
                ));
            }
        }
    }
    run_handler(&entry.handler, arguments).await
}

/// Await a tool handler, turning a panic into an `isError` result.
pub(crate) async fn run_handler(
    handler: &Arc<SdkMcpToolHandler>,
    input: Value,
) -> SdkMcpToolResult {
    let future = match std::panic::catch_unwind(AssertUnwindSafe(|| handler(input))) {
        Ok(future) => future,
        Err(panic) => return SdkMcpToolResult::error(panic_message(panic.as_ref())),
    };
    match AssertUnwindSafe(future).catch_unwind().await {
        Ok(result) => result,
        Err(panic) => SdkMcpToolResult::error(panic_message(panic.as_ref())),
    }
}

fn panic_message(panic: &(dyn std::any::Any + Send)) -> String {
    if let Some(text) = panic.downcast_ref::<&str>() {
        (*text).to_string()
    } else if let Some(text) = panic.downcast_ref::<String>() {
        text.clone()
    } else {
        "tool handler panicked".to_string()
    }
}

/// The `CallToolResult` sent to the CLI: `{"content": [...], "isError": bool}`.
pub fn result_to_wire(result: SdkMcpToolResult) -> Value {
    json!({
        "content": convert_tool_content(result.content),
        "isError": result.is_error,
    })
}

/// A tool's content as MCP content blocks. TS returns the handler's
/// `CallToolResult` as is, so each block keeps its MCP shape; an embedded
/// resource nests its fields under `resource`.
pub fn convert_tool_content(content: Vec<MCPContent>) -> Vec<Value> {
    content
        .into_iter()
        .map(|item| match item {
            MCPContent::Resource {
                uri,
                mime_type,
                text,
            } => {
                let mut resource = json!({ "uri": uri });
                if let Some(mime_type) = mime_type {
                    resource["mimeType"] = json!(mime_type);
                }
                if let Some(text) = text {
                    resource["text"] = json!(text);
                }
                json!({"type": "resource", "resource": resource})
            }
            item => serde_json::to_value(item).expect("JSON values always serialize"),
        })
        .collect()
}

/// A tool as listed in `tools/list`: only the annotation hints that were set,
/// with `maxResultSizeChars` carried in `_meta`.
pub fn tool_to_wire(tool: &MCPTool) -> Value {
    let mut value = json!({
        "name": tool.name,
        "description": tool.description,
        "inputSchema": tool.input_schema,
    });
    if let Some(annotations) = &tool.annotations {
        let mut listed = annotations.clone();
        let max_size = listed.max_result_size_chars.take();
        value["annotations"] = serde_json::to_value(&listed).unwrap_or_else(|_| json!({}));
        if let Some(max_size) = max_size {
            value["_meta"] = json!({"anthropic/maxResultSizeChars": max_size});
        }
    }
    value
}

/// [`tool_to_wire`] with the tool's `_meta` and, for an `always_load`
/// server, `anthropic/alwaysLoad` under it (TS `{alwaysLoad, ...tool._meta}`).
fn listed_tool(server: &SimpleMCPServer, entry: &crate::mcp::RegisteredTool) -> Value {
    let mut value = tool_to_wire(&entry.tool);
    let mut meta = Map::new();
    if server.always_load {
        meta.insert("anthropic/alwaysLoad".to_string(), Value::Bool(true));
    }
    meta.extend(entry.meta.clone());
    if let Some(Value::Object(size)) = value.get("_meta") {
        meta.extend(size.clone());
    }
    if !meta.is_empty() {
        value["_meta"] = Value::Object(meta);
    }
    value
}

/// Turn a tool's declared input schema into the JSON Schema sent on the wire.
///
/// - A JSON Schema (an object with a string `type` and `properties`) is sent
///   verbatim. As a Rust-side allowance, `{"type": "object", ...}` without
///   `properties` is also treated as a JSON Schema, with `properties: {}`
///   added (not read as a one-parameter map).
/// - Any other object is a `{param: type}` map: each value is a JSON type name
///   (`"string"`, `"integer"`, `"number"`, `"boolean"`, `"array"`,
///   `"object"`, `"null"`) or a JSON Schema object for that parameter, and
///   every parameter is required. `{}` becomes
///   `{"type": "object", "properties": {}, "required": []}`.
/// - A non-object becomes `{"type": "object", "properties": {}}`.
pub fn build_input_schema(input_schema: &Value) -> Value {
    let Some(schema) = input_schema.as_object() else {
        return json!({"type": "object", "properties": {}});
    };
    let schema_type = schema.get("type").and_then(|v| v.as_str());
    if schema_type.is_some() && schema.contains_key("properties") {
        return input_schema.clone();
    }
    if schema_type == Some("object") {
        let mut schema = schema.clone();
        schema.insert("properties".to_string(), json!({}));
        return Value::Object(schema);
    }
    let mut properties = Map::new();
    let mut required = Vec::new();
    for (param, param_type) in schema {
        let property = match param_type {
            Value::String(name) if JSON_TYPES.contains(&name.as_str()) => json!({"type": name}),
            Value::Object(_) => param_type.clone(),
            _ => json!({"type": "string"}),
        };
        properties.insert(param.clone(), property);
        required.push(Value::String(param.clone()));
    }
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
    })
}

fn jsonrpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message,
        },
    })
}

// ---------------------------------------------------------------------------
// Argument validation (a JSON Schema subset, `jsonschema`-style messages)
// ---------------------------------------------------------------------------

const JSON_TYPES: &[&str] = &[
    "array", "boolean", "integer", "null", "number", "object", "string",
];

/// Why a tool's arguments were not accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ValidationFailure {
    /// The tool's own schema is unusable.
    Schema(String),
    /// The arguments do not match the schema.
    Instance(String),
}

/// Validate tool arguments against an input schema, reporting the most
/// relevant error with jsonschema's wording (values quoted as JSON).
///
/// Supported keywords: `type`, `enum`, `const`, `properties`, `required`,
/// `additionalProperties`, `minProperties`, `maxProperties`,
/// `dependentRequired`, `items`, `prefixItems`, `minItems`, `maxItems`,
/// `uniqueItems`, `minLength`, `maxLength`, `minimum`, `maximum`,
/// `exclusiveMinimum`, `exclusiveMaximum`, `multipleOf`, `allOf`, `anyOf`,
/// `oneOf`, `not`, `if`/`then`/`else`, `pattern`, `patternProperties`,
/// local `$ref`s and boolean schemas. `format` is not checked.
///
/// Patterns use `re.search` semantics (unanchored). They are compiled with
/// the `regex` crate; a pattern it cannot compile (for example one using
/// look-around or backreferences) is a [`ValidationFailure::Schema`], so the
/// tool never runs with unchecked input.
pub fn validate_arguments(instance: &Value, schema: &Value) -> Result<(), ValidationFailure> {
    check_schema(schema).map_err(ValidationFailure::Schema)?;
    let mut errors = Vec::new();
    let validator = Validator {
        root: schema,
        nesting: Cell::new(0),
        overflowed: Cell::new(false),
    };
    validator.validate(instance, schema, 0, &mut errors);
    if validator.overflowed.get() {
        // A `$ref` cycle that never consumes the instance (e.g. `{"$ref":
        // "#"}`) would otherwise recurse until the stack overflows and the
        // process aborts; report it as an error result instead.
        return Err(ValidationFailure::Schema(
            "maximum recursion depth exceeded".to_string(),
        ));
    }
    // jsonschema's best_match: the shallowest error, preferring strong
    // (non anyOf/oneOf) ones.
    let best = errors
        .into_iter()
        .enumerate()
        .min_by_key(|(index, error)| (error.depth, error.weak, *index))
        .map(|(_, error)| error.message);
    match best {
        Some(message) => Err(ValidationFailure::Instance(message)),
        None => Ok(()),
    }
}

fn check_schema(schema: &Value) -> Result<(), String> {
    let Some(object) = schema.as_object() else {
        if schema.is_boolean() {
            return Ok(());
        }
        return Err(format!("{} is not of type 'object', 'boolean'", schema));
    };
    if let Some(schema_type) = object.get("type") {
        let valid = match schema_type {
            Value::String(name) => JSON_TYPES.contains(&name.as_str()),
            Value::Array(names) => names
                .iter()
                .all(|name| name.as_str().is_some_and(|name| JSON_TYPES.contains(&name))),
            _ => false,
        };
        if !valid {
            return Err(format!(
                "{} is not valid under any of the given schemas",
                schema_type
            ));
        }
    }
    if let Some(required) = object.get("required") {
        let valid = required
            .as_array()
            .is_some_and(|items| items.iter().all(Value::is_string));
        if !valid {
            return Err(format!("{} is not of type 'array'", required));
        }
    }
    for keyword in [
        "minimum",
        "maximum",
        "minLength",
        "maxLength",
        "minItems",
        "maxItems",
        "minProperties",
        "maxProperties",
        "multipleOf",
    ] {
        if let Some(value) = object.get(keyword) {
            if !value.is_number() {
                return Err(format!("{} is not of type 'number'", value));
            }
        }
    }
    if let Some(pattern) = object.get("pattern") {
        let Some(pattern) = pattern.as_str() else {
            return Err(format!("{} is not of type 'string'", pattern));
        };
        compile_pattern(pattern)?;
    }
    if let Some(value) = object.get("patternProperties") {
        let Some(map) = value.as_object() else {
            return Err(format!("{} is not of type 'object'", value));
        };
        for (pattern, sub) in map {
            compile_pattern(pattern)?;
            check_schema(sub)?;
        }
    }
    for keyword in ["properties", "$defs", "definitions"] {
        if let Some(value) = object.get(keyword) {
            let Some(map) = value.as_object() else {
                return Err(format!("{} is not of type 'object'", value));
            };
            for sub in map.values() {
                check_schema(sub)?;
            }
        }
    }
    for keyword in ["allOf", "anyOf", "oneOf", "prefixItems"] {
        if let Some(value) = object.get(keyword) {
            let Some(items) = value.as_array() else {
                return Err(format!("{} is not of type 'array'", value));
            };
            for sub in items {
                check_schema(sub)?;
            }
        }
    }
    for keyword in ["items", "additionalProperties", "not", "if", "then", "else"] {
        if let Some(value) = object.get(keyword) {
            if let Some(items) = value.as_array() {
                for sub in items {
                    check_schema(sub)?;
                }
            } else {
                check_schema(value)?;
            }
        }
    }
    Ok(())
}

/// Compile a JSON Schema pattern, reporting an unusable one the way
/// jsonschema's schema check does.
fn compile_pattern(pattern: &str) -> Result<regex::Regex, String> {
    regex::Regex::new(pattern)
        .map_err(|_| format!("{} is not a 'regex'", Value::from(pattern.to_string())))
}

/// `re.search(pattern, text)`; patterns were already checked by
/// `check_schema`, so a compile failure here only means "no match".
fn pattern_matches(pattern: &str, text: &str) -> bool {
    compile_pattern(pattern).is_ok_and(|regex| regex.is_match(text))
}

struct SchemaError {
    depth: usize,
    weak: bool,
    message: String,
}

/// How deeply `validate` may nest (subschemas, `$ref`s and instance levels
/// together) before validation gives up.
const MAX_VALIDATION_NESTING: usize = 128;

struct Validator<'a> {
    root: &'a Value,
    nesting: Cell<usize>,
    overflowed: Cell<bool>,
}

impl<'a> Validator<'a> {
    fn is_valid(&self, instance: &Value, schema: &Value) -> bool {
        let mut errors = Vec::new();
        self.validate(instance, schema, 0, &mut errors);
        errors.is_empty()
    }

    fn resolve_ref(&self, reference: &str) -> Option<&'a Value> {
        let pointer = reference.strip_prefix('#')?;
        if pointer.is_empty() {
            return Some(self.root);
        }
        self.root.pointer(pointer)
    }

    fn validate(
        &self,
        instance: &Value,
        schema: &Value,
        depth: usize,
        errors: &mut Vec<SchemaError>,
    ) {
        if self.overflowed.get() {
            return;
        }
        if self.nesting.get() >= MAX_VALIDATION_NESTING {
            self.overflowed.set(true);
            return;
        }
        self.nesting.set(self.nesting.get() + 1);
        self.validate_inner(instance, schema, depth, errors);
        self.nesting.set(self.nesting.get() - 1);
    }

    fn validate_inner(
        &self,
        instance: &Value,
        schema: &Value,
        depth: usize,
        errors: &mut Vec<SchemaError>,
    ) {
        let push = |errors: &mut Vec<SchemaError>, message: String| {
            errors.push(SchemaError {
                depth,
                weak: false,
                message,
            });
        };
        let object = match schema {
            Value::Bool(true) => return,
            Value::Bool(false) => {
                push(errors, format!("False schema does not allow {}", instance));
                return;
            }
            Value::Object(object) => object,
            _ => return,
        };

        if let Some(reference) = object.get("$ref").and_then(|v| v.as_str()) {
            if let Some(target) = self.resolve_ref(reference) {
                self.validate(instance, target, depth, errors);
            }
        }

        if let Some(schema_type) = object.get("type") {
            let types: Vec<&str> = match schema_type {
                Value::String(name) => vec![name.as_str()],
                Value::Array(names) => names.iter().filter_map(|n| n.as_str()).collect(),
                _ => Vec::new(),
            };
            if !types.is_empty() && !types.iter().any(|t| is_type(instance, t)) {
                let names = types
                    .iter()
                    .map(|t| Value::from((*t).to_string()).to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                push(errors, format!("{} is not of type {names}", instance));
            }
        }

        if let Some(Value::Array(options)) = object.get("enum") {
            if !options.iter().any(|option| json_equal(option, instance)) {
                push(
                    errors,
                    format!(
                        "{} is not one of {}",
                        instance,
                        Value::Array(options.clone())
                    ),
                );
            }
        }
        if let Some(expected) = object.get("const") {
            if !json_equal(expected, instance) {
                push(errors, format!("{} was expected", expected));
            }
        }

        match instance {
            Value::Object(map) => self.validate_object(map, instance, object, depth, errors),
            Value::Array(items) => self.validate_array(items, instance, object, depth, errors),
            Value::String(text) => {
                let length = text.chars().count() as f64;
                if let Some(min) = number(object, "minLength") {
                    if length < min {
                        let message = if min == 1.0 {
                            "should be non-empty"
                        } else {
                            "is too short"
                        };
                        push(errors, format!("{} {message}", instance));
                    }
                }
                if let Some(max) = number(object, "maxLength") {
                    if length > max {
                        let message = if max == 0.0 {
                            "is expected to be empty"
                        } else {
                            "is too long"
                        };
                        push(errors, format!("{} {message}", instance));
                    }
                }
                if let Some(pattern) = object.get("pattern").and_then(|v| v.as_str()) {
                    if !pattern_matches(pattern, text) {
                        push(
                            errors,
                            format!(
                                "{} does not match {}",
                                instance,
                                Value::from(pattern.to_string())
                            ),
                        );
                    }
                }
            }
            Value::Number(value) => {
                let value = value.as_f64().unwrap_or_default();
                let repr = instance.to_string();
                if let Some(min) = object.get("minimum").filter(|v| v.is_number()) {
                    if value < min.as_f64().unwrap_or_default() {
                        push(
                            errors,
                            format!("{repr} is less than the minimum of {}", min),
                        );
                    }
                }
                if let Some(max) = object.get("maximum").filter(|v| v.is_number()) {
                    if value > max.as_f64().unwrap_or_default() {
                        push(
                            errors,
                            format!("{repr} is greater than the maximum of {}", max),
                        );
                    }
                }
                if let Some(min) = object.get("exclusiveMinimum").filter(|v| v.is_number()) {
                    if value <= min.as_f64().unwrap_or_default() {
                        push(
                            errors,
                            format!("{repr} is less than or equal to the minimum of {}", min),
                        );
                    }
                }
                if let Some(max) = object.get("exclusiveMaximum").filter(|v| v.is_number()) {
                    if value >= max.as_f64().unwrap_or_default() {
                        push(
                            errors,
                            format!("{repr} is greater than or equal to the maximum of {}", max),
                        );
                    }
                }
                if let Some(divisor) = object.get("multipleOf").filter(|v| v.is_number()) {
                    let d = divisor.as_f64().unwrap_or_default();
                    if d != 0.0 {
                        let quotient = value / d;
                        if (quotient - quotient.round()).abs() > 1e-9 {
                            push(errors, format!("{repr} is not a multiple of {}", divisor));
                        }
                    }
                }
            }
            _ => {}
        }

        if let Some(Value::Array(subschemas)) = object.get("allOf") {
            for sub in subschemas {
                self.validate(instance, sub, depth, errors);
            }
        }
        if let Some(Value::Array(subschemas)) = object.get("anyOf") {
            if !subschemas.iter().any(|sub| self.is_valid(instance, sub)) {
                errors.push(SchemaError {
                    depth,
                    weak: true,
                    message: format!("{} is not valid under any of the given schemas", instance),
                });
            }
        }
        if let Some(Value::Array(subschemas)) = object.get("oneOf") {
            let matching: Vec<&Value> = subschemas
                .iter()
                .filter(|sub| self.is_valid(instance, sub))
                .collect();
            if matching.is_empty() {
                errors.push(SchemaError {
                    depth,
                    weak: true,
                    message: format!("{} is not valid under any of the given schemas", instance),
                });
            } else if matching.len() > 1 {
                let reprs = matching
                    .iter()
                    .take(2)
                    .map(|sub| sub.to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                errors.push(SchemaError {
                    depth,
                    weak: true,
                    message: format!("{} is valid under each of {reprs}", instance),
                });
            }
        }
        if let Some(not_schema) = object.get("not") {
            if self.is_valid(instance, not_schema) {
                push(
                    errors,
                    format!("{} should not be valid under {}", instance, not_schema),
                );
            }
        }
        if let Some(condition) = object.get("if") {
            let branch = if self.is_valid(instance, condition) {
                object.get("then")
            } else {
                object.get("else")
            };
            if let Some(branch) = branch {
                self.validate(instance, branch, depth, errors);
            }
        }
    }

    fn validate_object(
        &self,
        map: &Map<String, Value>,
        instance: &Value,
        object: &Map<String, Value>,
        depth: usize,
        errors: &mut Vec<SchemaError>,
    ) {
        let push = |errors: &mut Vec<SchemaError>, message: String| {
            errors.push(SchemaError {
                depth,
                weak: false,
                message,
            });
        };
        let properties = object.get("properties").and_then(|v| v.as_object());
        if let Some(properties) = properties {
            for (name, sub) in properties {
                if let Some(value) = map.get(name) {
                    self.validate(value, sub, depth + 1, errors);
                }
            }
        }
        if let Some(Value::Array(required)) = object.get("required") {
            for name in required.iter().filter_map(|v| v.as_str()) {
                if !map.contains_key(name) {
                    push(
                        errors,
                        format!("{} is a required property", Value::from(name.to_string())),
                    );
                }
            }
        }
        let pattern_properties = object.get("patternProperties").and_then(|v| v.as_object());
        if let Some(pattern_properties) = pattern_properties {
            for (pattern, sub) in pattern_properties {
                for (key, value) in map {
                    if pattern_matches(pattern, key) {
                        self.validate(value, sub, depth + 1, errors);
                    }
                }
            }
        }
        if let Some(additional) = object.get("additionalProperties") {
            let mut extras: Vec<&String> = map
                .keys()
                .filter(|key| properties.is_none_or(|p| !p.contains_key(*key)))
                .filter(|key| {
                    pattern_properties
                        .is_none_or(|patterns| !patterns.keys().any(|p| pattern_matches(p, key)))
                })
                .collect();
            extras.sort();
            let repr_key = |key: &String| Value::from(key.clone()).to_string();
            match additional {
                Value::Bool(false) if !extras.is_empty() => {
                    let listed = extras
                        .iter()
                        .map(|key| repr_key(key))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let message = if let Some(pattern_properties) = pattern_properties {
                        let verb = if extras.len() == 1 { "does" } else { "do" };
                        let mut patterns: Vec<&String> = pattern_properties.keys().collect();
                        patterns.sort();
                        let patterns = patterns
                            .into_iter()
                            .map(repr_key)
                            .collect::<Vec<_>>()
                            .join(", ");
                        format!("{listed} {verb} not match any of the regexes: {patterns}")
                    } else {
                        let verb = if extras.len() == 1 { "was" } else { "were" };
                        format!(
                            "Additional properties are not allowed ({listed} {verb} unexpected)"
                        )
                    };
                    push(errors, message);
                }
                Value::Object(_) => {
                    for key in extras {
                        if let Some(value) = map.get(key) {
                            self.validate(value, additional, depth + 1, errors);
                        }
                    }
                }
                _ => {}
            }
        }
        let count = map.len() as f64;
        if let Some(min) = number(object, "minProperties") {
            if count < min {
                let message = if min == 1.0 {
                    "should be non-empty"
                } else {
                    "does not have enough properties"
                };
                push(errors, format!("{} {message}", instance));
            }
        }
        if let Some(max) = number(object, "maxProperties") {
            if count > max {
                let message = if max == 0.0 {
                    "is expected to be empty"
                } else {
                    "has too many properties"
                };
                push(errors, format!("{} {message}", instance));
            }
        }
        if let Some(Value::Object(dependent)) = object.get("dependentRequired") {
            for (property, needed) in dependent {
                if !map.contains_key(property) {
                    continue;
                }
                for each in needed.as_array().into_iter().flatten() {
                    if let Some(each) = each.as_str() {
                        if !map.contains_key(each) {
                            push(
                                errors,
                                format!(
                                    "{} is a dependency of {}",
                                    Value::from(each.to_string()),
                                    Value::from(property.clone())
                                ),
                            );
                        }
                    }
                }
            }
        }
    }

    fn validate_array(
        &self,
        items: &[Value],
        instance: &Value,
        object: &Map<String, Value>,
        depth: usize,
        errors: &mut Vec<SchemaError>,
    ) {
        let push = |errors: &mut Vec<SchemaError>, message: String| {
            errors.push(SchemaError {
                depth,
                weak: false,
                message,
            });
        };
        let mut prefix = 0;
        if let Some(Value::Array(prefix_items)) = object.get("prefixItems") {
            prefix = prefix_items.len();
            for (item, sub) in items.iter().zip(prefix_items) {
                self.validate(item, sub, depth + 1, errors);
            }
        }
        match object.get("items") {
            // Draft 4-7 tuple form.
            Some(Value::Array(tuple)) => {
                for (item, sub) in items.iter().zip(tuple) {
                    self.validate(item, sub, depth + 1, errors);
                }
            }
            Some(sub) => {
                for item in items.iter().skip(prefix) {
                    self.validate(item, sub, depth + 1, errors);
                }
            }
            None => {}
        }
        let count = items.len() as f64;
        if let Some(min) = number(object, "minItems") {
            if count < min {
                let message = if min == 1.0 {
                    "should be non-empty"
                } else {
                    "is too short"
                };
                push(errors, format!("{} {message}", instance));
            }
        }
        if let Some(max) = number(object, "maxItems") {
            if count > max {
                let message = if max == 0.0 {
                    "is expected to be empty"
                } else {
                    "is too long"
                };
                push(errors, format!("{} {message}", instance));
            }
        }
        if object.get("uniqueItems") == Some(&Value::Bool(true)) {
            let duplicate = items
                .iter()
                .enumerate()
                .any(|(i, a)| items[i + 1..].iter().any(|b| json_equal(a, b)));
            if duplicate {
                push(errors, format!("{} has non-unique elements", instance));
            }
        }
    }
}

fn number(object: &Map<String, Value>, keyword: &str) -> Option<f64> {
    object.get(keyword).and_then(|v| v.as_f64())
}

fn is_type(instance: &Value, name: &str) -> bool {
    match name {
        "null" => instance.is_null(),
        "boolean" => instance.is_boolean(),
        "object" => instance.is_object(),
        "array" => instance.is_array(),
        "string" => instance.is_string(),
        "number" => instance.is_number(),
        "integer" => match instance {
            Value::Number(n) => {
                n.is_i64() || n.is_u64() || n.as_f64().is_some_and(|f| f.fract() == 0.0)
            }
            _ => false,
        },
        _ => false,
    }
}

/// JSON equality as jsonschema sees it: `1 == 1.0`, but `true != 1`.
fn json_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(a, b)| json_equal(a, b))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(key, value)| y.get(key).is_some_and(|other| json_equal(value, other)))
        }
        _ => a == b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validation_messages_match_jsonschema() {
        let schema = json!({
            "type": "object",
            "properties": {"a": {"type": "number"}, "b": {"type": "number"}},
            "required": ["a", "b"],
        });
        assert_eq!(
            validate_arguments(&json!({"a": 1}), &schema),
            Err(ValidationFailure::Instance(
                "\"b\" is a required property".to_string()
            ))
        );
        assert_eq!(
            validate_arguments(&json!({"a": 1, "b": "two"}), &schema),
            Err(ValidationFailure::Instance(
                "\"two\" is not of type \"number\"".to_string()
            ))
        );
        assert_eq!(
            validate_arguments(&json!({"a": 1, "b": 2.5}), &schema),
            Ok(())
        );

        let strict = json!({"type": "object", "properties": {}, "additionalProperties": false});
        assert_eq!(
            validate_arguments(&json!({"x": 1, "y": 2}), &strict),
            Err(ValidationFailure::Instance(
                "Additional properties are not allowed (\"x\", \"y\" were unexpected)".to_string()
            ))
        );

        let short =
            json!({"type": "object", "properties": {"name": {"type": "string", "minLength": 2}}});
        assert_eq!(
            validate_arguments(&json!({"name": "x"}), &short),
            Err(ValidationFailure::Instance(
                "\"x\" is too short".to_string()
            ))
        );

        let integer = json!({"type": "integer"});
        assert_eq!(validate_arguments(&json!(3.0), &integer), Ok(()));
        assert!(validate_arguments(&json!(true), &json!({"type": "number"})).is_err());
    }

    #[test]
    fn ref_cycle_is_a_schema_failure_not_a_stack_overflow() {
        for schema in [
            json!({"type": "object", "properties": {}, "$ref": "#"}),
            json!({"$defs": {"a": {"$ref": "#/$defs/b"}, "b": {"$ref": "#/$defs/a"}}, "$ref": "#/$defs/a"}),
            json!({"type": "object", "properties": {}, "anyOf": [{"$ref": "#"}]}),
        ] {
            assert_eq!(
                validate_arguments(&json!({}), &schema),
                Err(ValidationFailure::Schema(
                    "maximum recursion depth exceeded".to_string()
                ))
            );
        }
    }

    #[test]
    fn recursive_ref_over_a_finite_instance_still_validates() {
        let schema = json!({
            "$defs": {"node": {
                "type": "object",
                "properties": {"child": {"$ref": "#/$defs/node"}, "v": {"type": "integer"}},
            }},
            "$ref": "#/$defs/node",
        });
        let mut tree = json!({"v": 1});
        for _ in 0..20 {
            tree = json!({"v": 1, "child": tree});
        }
        assert_eq!(validate_arguments(&tree, &schema), Ok(()));
        tree["child"]["child"]["v"] = json!("x");
        assert_eq!(
            validate_arguments(&tree, &schema),
            Err(ValidationFailure::Instance(
                "\"x\" is not of type \"integer\"".to_string()
            ))
        );
    }

    #[test]
    fn invalid_schema_is_a_schema_failure() {
        let broken = json!({"type": "object", "properties": {"x": {"type": "bogus"}}});
        match validate_arguments(&json!({"x": 1}), &broken) {
            Err(ValidationFailure::Schema(message)) => assert!(message.contains("bogus")),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn pattern_is_enforced_like_jsonschema() {
        let schema = json!({
            "type": "object",
            "properties": {"id": {"type": "string", "pattern": "^[a-z0-9-]+$"}},
            "required": ["id"],
        });
        assert_eq!(
            validate_arguments(&json!({"id": "../../etc/passwd"}), &schema),
            Err(ValidationFailure::Instance(
                "\"../../etc/passwd\" does not match \"^[a-z0-9-]+$\"".to_string()
            ))
        );
        assert_eq!(validate_arguments(&json!({"id": "abc-1"}), &schema), Ok(()));
        // re.search semantics: unanchored.
        assert_eq!(
            validate_arguments(&json!("xxabcxx"), &json!({"pattern": "abc"})),
            Ok(())
        );
        // Non-strings are ignored by `pattern`.
        assert_eq!(
            validate_arguments(&json!(5), &json!({"pattern": "^a$"})),
            Ok(())
        );
    }

    #[test]
    fn pattern_properties_are_enforced_like_jsonschema() {
        let schema = json!({
            "type": "object",
            "properties": {"name": {"type": "string"}},
            "patternProperties": {"^x-": {"type": "integer"}},
            "additionalProperties": false,
        });
        assert_eq!(
            validate_arguments(&json!({"name": "n", "x-a": 1}), &schema),
            Ok(())
        );
        assert_eq!(
            validate_arguments(&json!({"x-a": "one"}), &schema),
            Err(ValidationFailure::Instance(
                "\"one\" is not of type \"integer\"".to_string()
            ))
        );
        assert_eq!(
            validate_arguments(&json!({"other": 1}), &schema),
            Err(ValidationFailure::Instance(
                "\"other\" does not match any of the regexes: \"^x-\"".to_string()
            ))
        );
        assert_eq!(
            validate_arguments(&json!({"b": 1, "a": 2}), &schema),
            Err(ValidationFailure::Instance(
                "\"a\", \"b\" do not match any of the regexes: \"^x-\"".to_string()
            ))
        );
        // additionalProperties as a schema applies only to non-matching keys.
        let typed = json!({
            "type": "object",
            "patternProperties": {"^n": {"type": "integer"}},
            "additionalProperties": {"type": "string"},
        });
        assert_eq!(
            validate_arguments(&json!({"n1": 1, "s": "x"}), &typed),
            Ok(())
        );
        assert_eq!(
            validate_arguments(&json!({"s": 1}), &typed),
            Err(ValidationFailure::Instance(
                "1 is not of type \"string\"".to_string()
            ))
        );
    }

    #[test]
    fn unusable_patterns_fail_closed_as_schema_errors() {
        for schema in [
            json!({"type": "string", "pattern": "("}),
            // Look-around is not supported by the regex crate.
            json!({"type": "string", "pattern": "^(?!admin).*$"}),
            json!({"type": "object", "patternProperties": {"[": {}}}),
        ] {
            match validate_arguments(&json!("x"), &schema) {
                Err(ValidationFailure::Schema(message)) => {
                    assert!(message.ends_with("is not a 'regex'"), "{message}")
                }
                other => panic!("unexpected {other:?} for {schema}"),
            }
        }
        assert!(matches!(
            validate_arguments(&json!("x"), &json!({"pattern": 1})),
            Err(ValidationFailure::Schema(_))
        ));
    }
}
