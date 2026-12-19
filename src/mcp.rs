//! MCP (Model Context Protocol) support for Claude Agent SDK.

use async_trait::async_trait;
use futures::future::BoxFuture;
use futures::FutureExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::future::Future;
use std::sync::Arc;

/// Information about an MCP tool.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct MCPTool {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    pub annotations: Option<MCPToolAnnotations>,
}

impl MCPTool {
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        input_schema: serde_json::Value,
    ) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            input_schema,
            annotations: None,
        }
    }
}

/// Hints about a tool's behavior, plus `maxResultSizeChars`.
///
/// MCP `ToolAnnotations`: every hint is optional and
/// only the hints that were set reach the wire (under MCP, an absent
/// `destructiveHint` or `openWorldHint` means `true`, so leaving a hint unset
/// is different from setting it to `false`). Deserialization accepts both the
/// camelCase wire names and the snake_case spellings.
///
/// `max_result_size_chars` is not an MCP hint but a Claude Code one: the
/// size, in characters, up to which Claude Code keeps this tool's result
/// inline instead of persisting it to a file. In `tools/list` it travels to
/// the CLI in the tool's `_meta` as `anthropic/maxResultSizeChars` (and is
/// left out of the listed `annotations`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct MCPToolAnnotations {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(
        default,
        alias = "read_only_hint",
        skip_serializing_if = "Option::is_none"
    )]
    pub read_only_hint: Option<bool>,
    #[serde(
        default,
        alias = "destructive_hint",
        skip_serializing_if = "Option::is_none"
    )]
    pub destructive_hint: Option<bool>,
    #[serde(
        default,
        alias = "idempotent_hint",
        skip_serializing_if = "Option::is_none"
    )]
    pub idempotent_hint: Option<bool>,
    #[serde(
        default,
        alias = "open_world_hint",
        skip_serializing_if = "Option::is_none"
    )]
    pub open_world_hint: Option<bool>,
    #[serde(
        default,
        alias = "max_result_size_chars",
        skip_serializing_if = "Option::is_none"
    )]
    pub max_result_size_chars: Option<usize>,
}

impl MCPToolAnnotations {
    /// Empty annotations (no hint set).
    pub fn new() -> Self {
        Self::default()
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn read_only_hint(mut self, value: bool) -> Self {
        self.read_only_hint = Some(value);
        self
    }

    pub fn destructive_hint(mut self, value: bool) -> Self {
        self.destructive_hint = Some(value);
        self
    }

    pub fn idempotent_hint(mut self, value: bool) -> Self {
        self.idempotent_hint = Some(value);
        self
    }

    pub fn open_world_hint(mut self, value: bool) -> Self {
        self.open_world_hint = Some(value);
        self
    }

    pub fn max_result_size_chars(mut self, value: usize) -> Self {
        self.max_result_size_chars = Some(value);
        self
    }
}

/// Content block returned by an SDK MCP tool.
///
/// Sent in its MCP shape, as TS returns the handler's `CallToolResult`; a
/// `Resource` goes out as `{"type": "resource", "resource": {uri, mimeType?,
/// text?}}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
#[non_exhaustive]
pub enum MCPContent {
    #[serde(rename = "text")]
    #[non_exhaustive]
    Text { text: String },
    #[serde(rename = "image")]
    #[non_exhaustive]
    Image {
        data: String,
        #[serde(rename = "mimeType", alias = "mime_type")]
        mime_type: String,
    },
    #[serde(rename = "audio")]
    #[non_exhaustive]
    Audio {
        data: String,
        #[serde(rename = "mimeType", alias = "mime_type")]
        mime_type: String,
    },
    #[serde(rename = "resource_link")]
    #[non_exhaustive]
    ResourceLink {
        uri: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        #[serde(
            default,
            rename = "mimeType",
            alias = "mime_type",
            skip_serializing_if = "Option::is_none"
        )]
        mime_type: Option<String>,
    },
    #[serde(rename = "resource")]
    #[non_exhaustive]
    Resource {
        uri: String,
        #[serde(default, rename = "mimeType", alias = "mime_type")]
        mime_type: Option<String>,
        #[serde(default)]
        text: Option<String>,
    },
}

impl MCPContent {
    pub fn audio(data: impl Into<String>, mime_type: impl Into<String>) -> Self {
        Self::Audio {
            data: data.into(),
            mime_type: mime_type.into(),
        }
    }

    pub fn resource_link(uri: impl Into<String>) -> Self {
        Self::ResourceLink {
            uri: uri.into(),
            name: None,
            description: None,
            mime_type: None,
        }
    }

    pub fn resource(uri: impl Into<String>) -> Self {
        Self::Resource {
            uri: uri.into(),
            mime_type: None,
            text: None,
        }
    }
}

impl MCPContent {
    /// A text content block.
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text { text: text.into() }
    }

    /// A base64 image content block.
    pub fn image(data: impl Into<String>, mime_type: impl Into<String>) -> Self {
        Self::Image {
            data: data.into(),
            mime_type: mime_type.into(),
        }
    }
}

/// The result of an SDK MCP tool call: content plus an error flag.
///
/// A tool handler's return value. It is sent to the CLI as `{"content": [...], "isError": bool}`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SdkMcpToolResult {
    #[serde(default)]
    pub content: Vec<MCPContent>,
    #[serde(default, alias = "isError")]
    pub is_error: bool,
}

impl SdkMcpToolResult {
    /// A successful result with the given content.
    pub fn new(content: Vec<MCPContent>) -> Self {
        Self {
            content,
            is_error: false,
        }
    }

    /// A successful result with one text block.
    pub fn text(text: impl Into<String>) -> Self {
        Self::new(vec![MCPContent::text(text)])
    }

    /// An error result (`isError: true`) with one text block.
    pub fn error(text: impl Into<String>) -> Self {
        Self {
            content: vec![MCPContent::text(text)],
            is_error: true,
        }
    }

    /// Mark this result as an error (or not).
    pub fn with_is_error(mut self, is_error: bool) -> Self {
        self.is_error = is_error;
        self
    }
}

impl From<Vec<MCPContent>> for SdkMcpToolResult {
    fn from(content: Vec<MCPContent>) -> Self {
        Self::new(content)
    }
}

impl From<MCPContent> for SdkMcpToolResult {
    fn from(content: MCPContent) -> Self {
        Self::new(vec![content])
    }
}

/// A handler error (an `Err` return) becomes an `isError` text result, the
/// way an exception raised by a tool is reported.
impl<T, E> From<std::result::Result<T, E>> for SdkMcpToolResult
where
    T: Into<SdkMcpToolResult>,
    E: std::fmt::Display,
{
    fn from(result: std::result::Result<T, E>) -> Self {
        match result {
            Ok(value) => value.into(),
            Err(error) => Self::error(error.to_string()),
        }
    }
}

/// The async handler behind an SDK MCP tool.
pub type SdkMcpToolHandler = dyn Fn(Value) -> BoxFuture<'static, SdkMcpToolResult> + Send + Sync;

fn sync_handler<F>(handler: F) -> Arc<SdkMcpToolHandler>
where
    F: Fn(Value) -> Result<Vec<MCPContent>, String> + Send + Sync + 'static,
{
    let handler = Arc::new(handler);
    Arc::new(move |input| {
        let handler = Arc::clone(&handler);
        // Run inside the future so a panic is caught like an async one.
        async move { SdkMcpToolResult::from(handler(input)) }.boxed()
    })
}

fn async_handler<F, Fut, R>(handler: F) -> Arc<SdkMcpToolHandler>
where
    F: Fn(Value) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = R> + Send + 'static,
    R: Into<SdkMcpToolResult>,
{
    Arc::new(move |input| {
        let future = handler(input);
        async move { future.await.into() }.boxed()
    })
}

/// Definition for an SDK MCP tool.
#[derive(Clone)]
#[non_exhaustive]
pub struct SdkMcpTool {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    pub annotations: Option<MCPToolAnnotations>,
    handler: Arc<SdkMcpToolHandler>,
    validate_input: bool,
    meta: serde_json::Map<String, Value>,
}

impl std::fmt::Debug for SdkMcpTool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SdkMcpTool")
            .field("name", &self.name)
            .field("description", &self.description)
            .field("input_schema", &self.input_schema)
            .field("annotations", &self.annotations)
            .field("meta", &self.meta)
            .finish_non_exhaustive()
    }
}

impl SdkMcpTool {
    /// Build a tool from a synchronous handler. An `Err(message)` is reported
    /// to Claude as an `isError` text result.
    pub fn new<F>(
        name: impl Into<String>,
        description: impl Into<String>,
        input_schema: Value,
        annotations: Option<MCPToolAnnotations>,
        handler: F,
    ) -> Self
    where
        F: Fn(Value) -> Result<Vec<MCPContent>, String> + Send + Sync + 'static,
    {
        Self {
            name: name.into(),
            description: description.into(),
            input_schema,
            annotations,
            handler: sync_handler(handler),
            validate_input: true,
            meta: Default::default(),
        }
    }

    /// Build a tool from an async handler (TS `tool()`).
    ///
    /// The handler's output is anything convertible into an
    /// [`SdkMcpToolResult`]: a result, a `Vec<MCPContent>`, or a `Result` of
    /// either whose `Err` is reported as an `isError` text result.
    pub fn new_async<F, Fut, R>(
        name: impl Into<String>,
        description: impl Into<String>,
        input_schema: Value,
        annotations: Option<MCPToolAnnotations>,
        handler: F,
    ) -> Self
    where
        F: Fn(Value) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = R> + Send + 'static,
        R: Into<SdkMcpToolResult>,
    {
        Self {
            name: name.into(),
            description: description.into(),
            input_schema,
            annotations,
            handler: async_handler(handler),
            validate_input: true,
            meta: Default::default(),
        }
    }

    /// Run this tool's handler directly (no schema validation). A panicking handler is reported as an
    /// `isError` result.
    pub async fn call(&self, input: Value) -> SdkMcpToolResult {
        crate::internal::sdk_mcp::run_handler(&self.handler, input).await
    }

    /// Whether `tools/call` arguments are checked against `input_schema`
    /// before the handler runs (default `true`). Pass
    /// `false` for a handler that accepts or repairs arguments outside its
    /// advertised schema.
    pub fn validate_input(mut self, validate: bool) -> Self {
        self.validate_input = validate;
        self
    }

    /// A short hint that helps tool search find this tool (TS `tool()`
    /// `searchHint`), sent as `_meta["anthropic/searchHint"]`. Empty is unset.
    pub fn search_hint(mut self, hint: impl Into<String>) -> Self {
        let hint = hint.into();
        if hint.is_empty() {
            self.meta.remove("anthropic/searchHint");
        } else {
            self.meta
                .insert("anthropic/searchHint".to_string(), Value::String(hint));
        }
        self
    }

    /// Always include this tool in the prompt, never deferred behind tool
    /// search (TS `tool()` `alwaysLoad`), sent as
    /// `_meta["anthropic/alwaysLoad"]: true`.
    pub fn always_load(mut self, always_load: bool) -> Self {
        if always_load {
            self.meta
                .insert("anthropic/alwaysLoad".to_string(), Value::Bool(true));
        } else {
            self.meta.remove("anthropic/alwaysLoad");
        }
        self
    }

    fn into_parts(
        self,
    ) -> (
        MCPTool,
        Arc<SdkMcpToolHandler>,
        bool,
        serde_json::Map<String, Value>,
    ) {
        let tool = MCPTool {
            name: self.name,
            description: self.description,
            input_schema: self.input_schema,
            annotations: self.annotations,
        };
        (tool, self.handler, self.validate_input, self.meta)
    }
}

/// Construct an SDK MCP tool definition from a synchronous handler.
pub fn tool<F>(
    name: impl Into<String>,
    description: impl Into<String>,
    input_schema: Value,
    handler: F,
) -> SdkMcpTool
where
    F: Fn(Value) -> Result<Vec<MCPContent>, String> + Send + Sync + 'static,
{
    SdkMcpTool::new(name, description, input_schema, None, handler)
}

/// Construct an SDK MCP tool definition from a synchronous handler, with MCP
/// annotations.
pub fn tool_with_annotations<F>(
    name: impl Into<String>,
    description: impl Into<String>,
    input_schema: Value,
    annotations: MCPToolAnnotations,
    handler: F,
) -> SdkMcpTool
where
    F: Fn(Value) -> Result<Vec<MCPContent>, String> + Send + Sync + 'static,
{
    SdkMcpTool::new(name, description, input_schema, Some(annotations), handler)
}

/// Construct an SDK MCP tool definition from an async handler (TS
/// `tool()`).
///
/// ```no_run
/// use sei_claude_agent_sdk::mcp::{async_tool, SdkMcpToolResult};
///
/// let greet = async_tool(
///     "greet",
///     "Greet a user",
///     serde_json::json!({"name": "string"}),
///     |args| async move {
///         let name = args["name"].as_str().unwrap_or("there").to_string();
///         SdkMcpToolResult::text(format!("Hello, {name}!"))
///     },
/// );
/// ```
pub fn async_tool<F, Fut, R>(
    name: impl Into<String>,
    description: impl Into<String>,
    input_schema: Value,
    handler: F,
) -> SdkMcpTool
where
    F: Fn(Value) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = R> + Send + 'static,
    R: Into<SdkMcpToolResult>,
{
    SdkMcpTool::new_async(name, description, input_schema, None, handler)
}

/// Construct an SDK MCP tool definition from an async handler, with MCP
/// annotations.
pub fn async_tool_with_annotations<F, Fut, R>(
    name: impl Into<String>,
    description: impl Into<String>,
    input_schema: Value,
    annotations: MCPToolAnnotations,
    handler: F,
) -> SdkMcpTool
where
    F: Fn(Value) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = R> + Send + 'static,
    R: Into<SdkMcpToolResult>,
{
    SdkMcpTool::new_async(name, description, input_schema, Some(annotations), handler)
}

/// A user-supplied in-process MCP server (TS `McpSdkServerConfigWithInstance`
/// with your own server instance).
///
/// It receives every JSON-RPC message the CLI sends to the server
/// (`initialize`, `ping`, `tools/*`, `resources/*`, `prompts/*`, ...) and
/// answers requests itself. Return `Ok(None)` for notifications and
/// responses; the SDK acknowledges them to the CLI. An `Err(message)` (or a
/// panic) answers the request with JSON-RPC error `-32603`.
/// `notifications/cancelled` is handled by the SDK as TS's `Protocol` does:
/// the latest request with that id gets no answer, and the notification is
/// still forwarded to the server. A reused request id runs again; answers
/// reach the CLI as TS routes them (see `McpRouting`). A request the server
/// answers with `Ok(None)` gets no answer.
///
/// Wrap one with [`SimpleMCPServer::from_server`] to register it with
/// `ClaudeAgentOptionsBuilder::sdk_mcp_server`.
#[async_trait]
pub trait SdkMcpServer: Send + Sync {
    /// Handle one JSON-RPC message from the CLI.
    async fn handle_message(&self, message: Value) -> Result<Option<Value>, String>;
}

#[async_trait]
impl<T: SdkMcpServer + ?Sized> SdkMcpServer for Arc<T> {
    async fn handle_message(&self, message: Value) -> Result<Option<Value>, String> {
        (**self).handle_message(message).await
    }
}

pub(crate) struct RegisteredTool {
    /// The tool as listed on the wire (input schema already normalized).
    pub(crate) tool: MCPTool,
    pub(crate) handler: Arc<SdkMcpToolHandler>,
    pub(crate) validate_input: bool,
    /// `_meta` from `search_hint` / `always_load`.
    pub(crate) meta: serde_json::Map<String, Value>,
}

impl Clone for RegisteredTool {
    fn clone(&self) -> Self {
        Self {
            tool: self.tool.clone(),
            handler: Arc::clone(&self.handler),
            validate_input: self.validate_input,
            meta: self.meta.clone(),
        }
    }
}

/// An in-process SDK MCP server: a list of tools served over the CLI's
/// control channel, or a wrapped user-supplied [`SdkMcpServer`].
///
/// Tools are listed in registration order. Cloning a server shares its tools
/// but not its table of in-flight requests.
#[non_exhaustive]
pub struct SimpleMCPServer {
    pub(crate) name: String,
    pub(crate) version: String,
    pub(crate) tools: Vec<RegisteredTool>,
    pub(crate) custom: Option<Arc<dyn SdkMcpServer>>,
    pub(crate) in_flight: crate::internal::sdk_mcp::InFlightTable,
    pub(crate) instructions: Option<String>,
    pub(crate) always_load: bool,
    pub(crate) timeout: Option<u64>,
    /// TS `McpSdkServerConfig.tools`, normalized as TS `Kdt`; replaced in
    /// place by `set_mcp_servers` while the server stays registered.
    pub(crate) tool_policies: std::sync::RwLock<Option<Vec<SdkToolPolicy>>>,
}

/// One normalized per-tool policy entry (TS `Dse`'s `policy`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SdkToolPolicy {
    name: String,
    permission_policy: Option<crate::types::McpToolPermissionPolicy>,
}

impl SdkToolPolicy {
    fn to_value(&self) -> Value {
        let mut entry = serde_json::Map::new();
        entry.insert("name".to_string(), Value::String(self.name.clone()));
        if let Some(policy) = &self.permission_policy {
            entry.insert(
                "permission_policy".to_string(),
                Value::String(policy.as_str().to_string()),
            );
        }
        Value::Object(entry)
    }
}

/// TS `Kdt` over `Dse`: keep each entry's `name` and `permission_policy`
/// (`org_max_permission` is dropped), reading an unknown policy as
/// `always_ask`. Returns the entries and how many were rewritten.
fn normalize_tool_policies(
    policies: Vec<crate::types::McpServerToolPolicy>,
) -> (Vec<SdkToolPolicy>, usize) {
    use crate::types::McpToolPermissionPolicy as Policy;
    let mut rewritten = 0;
    let entries = policies
        .into_iter()
        .map(|entry| SdkToolPolicy {
            name: entry.name,
            permission_policy: entry.permission_policy.map(|policy| match policy {
                Policy::Other(_) => {
                    rewritten += 1;
                    Policy::AlwaysAsk
                }
                known => known,
            }),
        })
        .collect();
    (entries, rewritten)
}

impl Clone for SimpleMCPServer {
    fn clone(&self) -> Self {
        Self {
            name: self.name.clone(),
            version: self.version.clone(),
            tools: self.tools.clone(),
            custom: self.custom.clone(),
            in_flight: Default::default(),
            instructions: self.instructions.clone(),
            always_load: self.always_load,
            timeout: self.timeout,
            tool_policies: std::sync::RwLock::new(self.tool_policies()),
        }
    }
}

impl std::fmt::Debug for SimpleMCPServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SimpleMCPServer")
            .field("name", &self.name)
            .field("version", &self.version)
            .field(
                "tools",
                &self
                    .tools
                    .iter()
                    .map(|entry| entry.tool.name.as_str())
                    .collect::<Vec<_>>(),
            )
            .field("custom", &self.custom.is_some())
            .finish()
    }
}

impl SimpleMCPServer {
    /// Create a new simple MCP server.
    pub fn new(name: impl Into<String>) -> Self {
        Self::with_version(name, "1.0.0")
    }

    /// Create a new simple MCP server with an explicit version.
    pub fn with_version(name: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            version: version.into(),
            tools: Vec::new(),
            custom: None,
            in_flight: Default::default(),
            instructions: None,
            always_load: false,
            timeout: None,
            tool_policies: std::sync::RwLock::new(None),
        }
    }

    /// Server instructions returned from `initialize` and shown to the model
    /// as an MCP instructions block (TS `createSdkMcpServer` `instructions`).
    pub fn with_instructions(mut self, instructions: impl Into<String>) -> Self {
        self.instructions = Some(instructions.into());
        self
    }

    /// Always include every tool of this server in the prompt, never deferred
    /// behind tool search (TS `createSdkMcpServer` `alwaysLoad`). OR'd with
    /// each tool's own [`SdkMcpTool::always_load`].
    pub fn with_always_load(mut self, always_load: bool) -> Self {
        self.always_load = always_load;
        self
    }

    /// Per-server tool-call timeout in milliseconds (TS `createSdkMcpServer`
    /// `timeout`), sent to the CLI in initialize `sdkMcpServerConfigs`. `0` is
    /// unset, as TS ignores a non-positive value; the CLI ignores values below
    /// 1000. Applies when the server is first registered.
    pub fn with_timeout(mut self, timeout_ms: u64) -> Self {
        self.timeout = (timeout_ms > 0).then_some(timeout_ms);
        self
    }

    /// The host's per-tool permission policy for this server's tools (TS
    /// `McpSdkServerConfig.tools`), sent to the CLI in initialize
    /// `sdkMcpServerConfigs` and in `set_mcp_servers`. On SDK servers only
    /// `always_ask` and `always_deny` take effect; an unknown policy is read
    /// as `always_ask` (with a warning) and `org_max_permission` is not sent,
    /// as TS `aU` does.
    pub fn with_tool_policies(self, policies: Vec<crate::types::McpServerToolPolicy>) -> Self {
        let (entries, rewritten) = normalize_tool_policies(policies);
        if rewritten > 0 {
            // TS `Mse` / `Pse`.
            tracing::warn!(
                "[Query] MCP server '{}': read {rewritten} tools[] {} with an invalid \
                 permission_policy as always_ask; kept {}",
                self.name,
                if rewritten == 1 { "entry" } else { "entries" },
                entries.len()
            );
        }
        *self
            .tool_policies
            .write()
            .unwrap_or_else(|e| e.into_inner()) = Some(entries);
        self
    }

    pub(crate) fn tool_policies(&self) -> Option<Vec<SdkToolPolicy>> {
        self.tool_policies
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// TS `aU`'s `settings` for this server: `timeout` and `tools`, as sent
    /// in initialize `sdkMcpServerConfigs` and `mcp_set_servers`.
    pub(crate) fn wire_settings(&self) -> serde_json::Map<String, Value> {
        let mut settings = serde_json::Map::new();
        if let Some(timeout) = self.timeout.filter(|timeout| *timeout > 0) {
            settings.insert("timeout".to_string(), timeout.into());
        }
        if let Some(policies) = self.tool_policies() {
            settings.insert(
                "tools".to_string(),
                Value::Array(policies.iter().map(SdkToolPolicy::to_value).collect()),
            );
        }
        settings
    }

    /// TS `setMcpServers` for a name already registered: the new per-tool
    /// policy replaces the old one; a different `timeout` is ignored.
    pub(crate) fn update_from(&self, new: &SimpleMCPServer) {
        // TS compares the `Qy`-normalized timeouts: only a positive one counts.
        if new.timeout.filter(|t| *t > 0) != self.timeout.filter(|t| *t > 0) {
            tracing::warn!(
                "[Query.setMcpServers] MCP server '{}' is already registered, so the different \
                 timeout, disableAutoBackground or connectorId passed to setMcpServers is \
                 ignored; remove and re-add the server to change it",
                self.name
            );
        }
        let Some(policies) = new.tool_policies() else {
            return;
        };
        if self.tool_policies().as_ref() == Some(&policies) {
            return;
        }
        if policies.is_empty() {
            tracing::warn!(
                "[Query.setMcpServers] MCP server '{}': per-tool policy cleared",
                self.name
            );
        } else {
            tracing::warn!(
                "[Query.setMcpServers] MCP server '{}': per-tool policy replaced ({} {})",
                self.name,
                policies.len(),
                if policies.len() == 1 {
                    "entry"
                } else {
                    "entries"
                }
            );
        }
        *self
            .tool_policies
            .write()
            .unwrap_or_else(|e| e.into_inner()) = Some(policies);
    }

    /// Serve a user-supplied [`SdkMcpServer`] under `name`. Every message the
    /// CLI sends to this server is passed to it.
    pub fn from_server(name: impl Into<String>, server: Arc<dyn SdkMcpServer>) -> Self {
        let mut wrapped = Self::new(name);
        wrapped.custom = Some(server);
        wrapped
    }

    /// Whether this wraps a user-supplied [`SdkMcpServer`].
    pub fn is_custom(&self) -> bool {
        self.custom.is_some()
    }

    fn insert(
        &mut self,
        tool: MCPTool,
        handler: Arc<SdkMcpToolHandler>,
        validate_input: bool,
        meta: serde_json::Map<String, Value>,
    ) {
        let tool = MCPTool {
            input_schema: crate::internal::sdk_mcp::build_input_schema(&tool.input_schema),
            ..tool
        };
        let entry = RegisteredTool {
            tool,
            handler,
            validate_input,
            meta,
        };
        // A later registration under the same name replaces the earlier one
        // in place, keeping the listing order.
        if let Some(existing) = self
            .tools
            .iter_mut()
            .find(|existing| existing.tool.name == entry.tool.name)
        {
            *existing = entry;
        } else {
            self.tools.push(entry);
        }
    }

    /// Register a tool with a synchronous handler.
    pub fn register_tool<F>(&mut self, tool: MCPTool, handler: F)
    where
        F: Fn(Value) -> Result<Vec<MCPContent>, String> + Send + Sync + 'static,
    {
        self.insert(tool, sync_handler(handler), true, Default::default());
    }

    /// Register a tool with an async handler.
    pub fn register_async_tool<F, Fut, R>(&mut self, tool: MCPTool, handler: F)
    where
        F: Fn(Value) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = R> + Send + 'static,
        R: Into<SdkMcpToolResult>,
    {
        self.insert(tool, async_handler(handler), true, Default::default());
    }

    /// Register a pre-built SDK MCP tool with the server.
    pub fn register_sdk_tool(&mut self, tool: SdkMcpTool) {
        let (tool, handler, validate_input, meta) = tool.into_parts();
        self.insert(tool, handler, validate_input, meta);
    }

    /// Get all registered tools, in registration order, with their input
    /// schemas as sent on the wire.
    pub fn list_tools(&self) -> Vec<&MCPTool> {
        self.tools.iter().map(|entry| &entry.tool).collect()
    }

    /// Call a tool by name the way a `tools/call` request does: unknown tools,
    /// arguments that fail input-schema validation, handler errors and panics
    /// all come back as `isError` results.
    pub async fn call_tool(&self, name: &str, arguments: Value) -> SdkMcpToolResult {
        crate::internal::sdk_mcp::run_tool(self, name, arguments).await
    }

    /// Handle one raw JSON-RPC message from the CLI. Returns the response for
    /// requests and `None` for notifications and responses.
    pub async fn handle_message(&self, message: &Value) -> Option<Value> {
        crate::internal::sdk_mcp::handle_message(self, message).await
    }

    /// Get the server name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Get the server version.
    pub fn version(&self) -> &str {
        &self.version
    }
}

/// Initialize an MCP server.
pub fn initialize_server(name: impl Into<String>) -> SimpleMCPServer {
    SimpleMCPServer::new(name)
}

/// Create an in-process SDK MCP server with pre-registered tools.
pub fn create_sdk_mcp_server(name: impl Into<String>, tools: Vec<SdkMcpTool>) -> SimpleMCPServer {
    create_sdk_mcp_server_with_version(name, "1.0.0", tools)
}

/// Create an in-process SDK MCP server with an explicit version.
pub fn create_sdk_mcp_server_with_version(
    name: impl Into<String>,
    version: impl Into<String>,
    tools: Vec<SdkMcpTool>,
) -> SimpleMCPServer {
    let mut server = SimpleMCPServer::with_version(name, version);
    for tool in tools {
        server.register_sdk_tool(tool);
    }
    server
}
