# sei-claude-agent-sdk

[![crates.io](https://img.shields.io/crates/v/sei-claude-agent-sdk.svg)](https://crates.io/crates/sei-claude-agent-sdk)
[![docs.rs](https://img.shields.io/docsrs/sei-claude-agent-sdk)](https://docs.rs/sei-claude-agent-sdk)
[![CI](https://github.com/seidotdev/claude-agent-sdk-rust/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/seidotdev/claude-agent-sdk-rust/actions/workflows/ci.yml)
[![MSRV](https://img.shields.io/badge/MSRV-1.89-blue.svg)](#versioning)

An async Rust SDK for the Claude Code CLI.

It drives an authenticated local `claude` CLI process with typed options,
streamed message parsing, interactive sessions, control requests, hooks,
permission callbacks, in-process SDK MCP servers, and local/session-store
helpers. Its API follows the official TypeScript
[`@anthropic-ai/claude-agent-sdk`](https://www.npmjs.com/package/@anthropic-ai/claude-agent-sdk),
using Rust-native async streams, traits and typed data structures.

**Parity:** `@anthropic-ai/claude-agent-sdk` **0.3.353** (`TS_SDK_PARITY_VERSION`).

> This is a community SDK, not an official Anthropic package. It is a fork of
> [PandelisZ/claude-agent-sdk-rust](https://github.com/PandelisZ/claude-agent-sdk-rust).
> Import it as `sei_claude_agent_sdk`.

## Requirements

- Rust (edition 2021) and a Tokio runtime
- Claude Code CLI installed and authenticated, on `PATH` or set with
  `ClaudeAgentOptions::builder().cli_path(...)`

## Installation

```toml
[dependencies]
sei-claude-agent-sdk = "2"
tokio = { version = "1", features = ["full"] }
futures = "0.3"
```

Enable OpenTelemetry trace-context propagation with the `otel` feature:

```toml
[dependencies]
sei-claude-agent-sdk = { version = "2", features = ["otel"] }
```

The TypeScript SDK's alpha APIs (`startup`, `prewarm`, `resolveSettings`) are in
the `alpha` module behind the `unstable-alpha` feature, which is off by default.

## Quick start

### One-shot query

`query` runs a prompt to completion and returns the summarized text.

```rust,no_run
use sei_claude_agent_sdk::query;

#[tokio::main]
async fn main() -> sei_claude_agent_sdk::Result<()> {
    let result = query("Explain ownership in Rust in two sentences.", None).await?;
    println!("{}", result.content);
    Ok(())
}
```

### Streaming one-shot query

`stream_query` is the TS `query()` async iterator: it yields each
`Message` as it arrives. The prompt is a string or a `QueryPrompt::messages`
stream of raw stream-json frames.

`Message::Output` wraps a `ClaudeOutput` from the
[`claude-codes`](https://crates.io/crates/claude-codes) crate, re-exported as
`sei_claude_agent_sdk::claude_codes`. `Message::Unknown` holds a message whose
top-level `type` claude-codes does not know, as raw JSON. `Message::User` holds a
`user` message: the claude-codes payload plus its `session_id` as received (any
string, which claude-codes cannot hold).

```rust,no_run
use sei_claude_agent_sdk::claude_codes::{ClaudeOutput, ContentBlock};
use sei_claude_agent_sdk::{stream_query, Message, QueryPrompt};
use futures::StreamExt;

#[tokio::main]
async fn main() -> sei_claude_agent_sdk::Result<()> {
    let mut messages = stream_query("List the files you would inspect first.", None);
    while let Some(message) = messages.next().await {
        match message? {
            Message::Output(ClaudeOutput::Assistant(assistant)) => {
                for block in assistant.message.content {
                    if let ContentBlock::Text(text) = block {
                        println!("{}", text.text);
                    }
                }
            }
            Message::Output(ClaudeOutput::Result(result)) => {
                println!("cost: {}", result.total_cost_usd)
            }
            // `Message::Unknown` holds a message type claude-codes does not know yet.
            _ => {}
        }
    }

    // Streamed input: each value is written to the CLI as one JSON line.
    let frames = futures::stream::iter(vec![serde_json::json!({
        "type": "user",
        "message": {"role": "user", "content": "Hello"}
    })]);
    let mut messages = stream_query(QueryPrompt::messages(frames), None);
    while let Some(message) = messages.next().await {
        println!("{:?}", message?);
    }
    Ok(())
}
```

`query_messages` / `query_stream_messages` collect the same stream into a
`Vec<Message>`, and the `*_with_transport` variants accept any
`Box<dyn Transport>`.

## Interactive client

`ClaudeAgentClient` is the TS `Query` handle:
`connect()`, send prompts and control requests, read messages, then
`disconnect()`. `receive_response()` and `receive_messages()` return a
`MessageStream` (a `BoxStream` of `Result<Message>`) that does not borrow the
client; `collect_response()` / `collect_messages()` gather them into a `Vec`.

```rust,no_run
use sei_claude_agent_sdk::claude_codes::ClaudeOutput;
use sei_claude_agent_sdk::{ClaudeAgentClient, ClaudeAgentOptions, Message, PermissionMode};
use futures::StreamExt;

#[tokio::main]
async fn main() -> sei_claude_agent_sdk::Result<()> {
    let options = ClaudeAgentOptions::builder()
        .permission_mode(PermissionMode::AcceptEdits)
        .build();

    let mut client = ClaudeAgentClient::new(options)?;
    client.connect().await?;

    client.query("Summarize this repository's test strategy.").await?;
    let mut stream = client.receive_response();
    while let Some(message) = stream.next().await {
        if let Message::Output(ClaudeOutput::Result(result)) = message? {
            println!("{:?}", result.result);
        }
    }

    // Or collect a whole turn at once.
    client.query("Now list the slowest tests.").await?;
    let turn = client.collect_response().await?;
    println!("{} messages", turn.len());

    client.disconnect().await?;
    Ok(())
}
```

Control methods mirror the TS `Query` methods in snake case (`interrupt`,
`set_permission_mode`, `set_model`, `rewind_files`, `reload_plugins`,
`get_context_usage`, `supported_models`, `initialization_result`, ...; see
`parity/CHECKLIST.md`). They take `&self`, except `reinitialize`, and wait
without a timeout, as TS; drop the future to give up. As TS `query()`,
`connect()` does not wait for the CLI's answer to `initialize` (unless a hook
set to block or settings or MCP servers sent in `initialize` hold the prompt
for it); `initialization_result()` and the getters built on it
(`supported_commands`, `supported_models`, `supported_agents`,
`account_info`) wait for it and fail with its error. Prompts accept
`impl Into<UserMessageInput>`, so text and images can be combined:

```rust,no_run
use sei_claude_agent_sdk::{ClaudeAgentClient, ImageSource, InputContentBlock};

async fn ask_about_image(client: &ClaudeAgentClient) -> sei_claude_agent_sdk::Result<()> {
    let blocks = vec![
        InputContentBlock::text("What is in this picture?"),
        InputContentBlock::image(ImageSource::url("https://example.com/cat.png")),
    ];
    client.query(blocks).await
}
```

### Event streaming

`stream_message` sends a prompt and returns a channel of high-level
`StreamEvent`s (text chunks, tool calls, results) for the turn.

```rust,no_run
use sei_claude_agent_sdk::{ClaudeAgentClient, ClaudeAgentOptions, StreamEvent};

#[tokio::main]
async fn main() -> sei_claude_agent_sdk::Result<()> {
    let options = ClaudeAgentOptions::builder()
        .include_partial_messages(true)
        .build();
    let mut client = ClaudeAgentClient::new(options)?;
    client.connect().await?;

    let mut events = client.stream_message("Write a haiku about compilers.").await?;
    while let Some(event) = events.recv().await {
        match event {
            StreamEvent::ContentChunk(text) => print!("{text}"),
            StreamEvent::ToolUseStart { name, .. } => println!("\n[tool: {name}]"),
            StreamEvent::TurnComplete(response) => {
                println!("\n[done: {:?}]", response.stop_reason);
                break;
            }
            StreamEvent::Error(error) => eprintln!("error: {error}"),
            _ => {}
        }
    }

    client.disconnect().await?;
    Ok(())
}
```

`ClaudeAgentClient::spawn_stream_message(options, prompt)` does the same
without managing a client yourself.

## Configuration

`ClaudeAgentOptions::builder()` covers the TS `Options` fields (see
`parity/CHECKLIST.md` for gaps).

```rust
use sei_claude_agent_sdk::{
    ClaudeAgentOptions, EffortLevel, MCPServerConfig, PermissionMode, SettingSource,
    SystemPromptPreset, ThinkingConfig,
};

let options = ClaudeAgentOptions::builder()
    .cwd("/path/to/project")
    .model("claude-sonnet-4-5")
    .system_prompt_preset(
        SystemPromptPreset::claude_code()
            .with_append("Prefer small, reviewable diffs.")
            .with_exclude_dynamic_sections(true)
            .with_snapshot(true),
    )
    .allowed_tools(vec!["Read".into(), "Edit".into(), "Bash".into()])
    .permission_mode(PermissionMode::AcceptEdits)
    .setting_sources(vec![SettingSource::User, SettingSource::Project])
    .thinking(ThinkingConfig::adaptive())
    .effort(EffortLevel::High)
    .max_turns(20)
    .env_var("RUST_LOG", "info")
    .mcp_server("docs", {
        let mut docs = MCPServerConfig::stdio("docs-mcp");
        if let MCPServerConfig::Stdio { args, .. } = &mut docs {
            *args = Some(vec!["--stdio".into()]);
        }
        docs
    })
    .client_app("my-app/1.0")
    .verbatim_prompts(true)
    .forward_subagent_text(true)
    .stderr(|text| eprint!("{text}"))
    .build();
```

Option areas include:

- CLI path, cwd, env, extra CLI args
- model, fallback model, betas, thinking, effort, task/USD budgets, output format
- system prompt: text, `SystemPromptPreset`, `SystemPromptCustom`
  (`system_prompt_custom`, with `with_snapshot`) or `SystemPromptFile`; the
  setters are mutually exclusive, like the TS union
- tools / tools preset, allowed/disallowed tools, permission mode,
  `can_use_tool`, `permission_prompt_tool_name`
- hooks (with `on_failure`) and hook event forwarding
- stdio/SSE/HTTP MCP servers and in-process SDK MCP servers
- agents, skills, plugins, sandbox settings, setting sources
- session `resume`, `continue_conversation`, `fork_session`, `session_id`,
  `resume_session_at(message_uuid)`, `resume_drops_turn(prompt_uuid)`, and
  session-store mirroring
- `client_app` (sent as `CLAUDE_AGENT_SDK_CLIENT_APP`), `verbatim_prompts`
  (no `@path` expansion or slash commands), `forward_subagent_text`
- stderr callback, file checkpointing, partial messages

### Argv or initialize delivery

MCP servers, inline settings (with `sandbox`) and plugins can reach the CLI on
its command line or in the `initialize` request over stdin, which keeps
server `env`/`headers` and settings off the command line, where other users
of the machine can read them. `mcp_servers_delivery`, `settings_delivery` and
`plugin_delivery` take a `Delivery`, as do `managed_settings_delivery`,
`disallowed_tools_delivery` and `additional_directories_delivery`. The
defaults follow TS: MCP servers use `Auto`, which runs `claude --version` and
uses initialize when the CLI supports it (2.1.326+) and argv otherwise; the
others default to `Argv`. `Auto` gates settings at 2.1.327, plugins at
2.1.261, managed settings at 2.1.323, disallowed tools at 2.1.327 and
additional directories at 2.1.336. `Argv` and `Initialize` force a mode, and
`Initialize` fails before spawn on a CLI known to be too old. With
`CLAUDE_AGENT_SDK_SKIP_VERSION_CHECK` or a custom transport no version is
known, so `Auto` means `Argv`. As in
TS, leaving `settings_delivery` unset with inline settings (or `sandbox`) and
an explicit `cli_path` or a custom transport logs a deprecation warning once
per process: a future release sends settings over stdin by default, so set
the delivery you want.

### Environment

As in TS, `env` **replaces** the CLI's environment. Leave it unset
(`None`, the default) to inherit this process's environment. An explicit map
is all the CLI gets, plus the variables the SDK sets itself (such as
`CLAUDE_CODE_ENTRYPOINT`), so start from the current environment when the CLI
still needs `PATH`, `HOME` or credentials:

```rust
use std::collections::HashMap;
use sei_claude_agent_sdk::ClaudeAgentOptions;

let mut env: HashMap<String, String> = std::env::vars().collect();
env.insert("ANTHROPIC_API_KEY".into(), "sk-...".into());
let options = ClaudeAgentOptions::builder().env(env).build();
```

`env_var(key, value)` does the same for you: its first call copies the current
environment, then each call adds one variable. The `claude` executable is
located with this process's `PATH` before the child's environment applies, so
an empty or custom `env` still finds it.

## SDK MCP servers

Tools run in-process and are served to the CLI over the control protocol.
Handlers can be sync (`tool`) or async (`async_tool`, like TS
`tool()`) and return an `SdkMcpToolResult`. Arguments are validated against
the input schema before the handler runs.

```rust
use sei_claude_agent_sdk::{
    async_tool, async_tool_with_annotations, create_sdk_mcp_server, ClaudeAgentOptions,
    MCPToolAnnotations, SdkMcpToolResult,
};
use serde_json::json;

let greet = async_tool(
    "greet",
    "Greet a user",
    json!({"type": "object", "properties": {"name": {"type": "string"}}, "required": ["name"]}),
    |args| async move {
        let name = args["name"].as_str().unwrap_or("there").to_string();
        SdkMcpToolResult::text(format!("Hello, {name}!"))
    },
);

let read_config = async_tool_with_annotations(
    "read_config",
    "Read the app config",
    json!({"type": "object", "properties": {}}),
    MCPToolAnnotations::new().read_only_hint(true).idempotent_hint(true),
    |_args| async move {
        match std::fs::read_to_string("config.toml") {
            Ok(text) => SdkMcpToolResult::text(text),
            Err(err) => SdkMcpToolResult::error(err.to_string()),
        }
    },
);

let server = create_sdk_mcp_server("local-tools", vec![greet, read_config]);

let options = ClaudeAgentOptions::builder()
    .sdk_mcp_server("local-tools", server)
    .allowed_tools(vec!["mcp__local-tools__greet".into()])
    .build();
```

`MCPToolAnnotations` hints are `Option<bool>`; only the hints you set are sent.
To handle raw JSON-RPC yourself, implement the `SdkMcpServer` trait and
register it with `sdk_mcp_custom_server(name, Arc::new(server))`.

## Permission callbacks

```rust
use sei_claude_agent_sdk::{ClaudeAgentOptions, PermissionResult};

let options = ClaudeAgentOptions::builder()
    .can_use_tool(|tool_name, input, _context| async move {
        if tool_name == "Bash" {
            return Ok(PermissionResult::deny("Bash is disabled in this run"));
        }
        println!("allowing {tool_name} with {input:?}");
        Ok(PermissionResult::allow())
    })
    .build();
```

`can_use_tool` works with both the client and one-shot queries; the SDK keeps
the control channel open for the callback. It cannot be combined with
`permission_prompt_tool_name`, and a `tracing` warning is logged when
`allowed_tools` or `BypassPermissions` would shadow it, as in TS.

## Hooks

Hook callbacks receive the hook input as JSON and return JSON. The typed
`SyncHookJSONOutput` / `AsyncHookJSONOutput` and the per-event
`*HookSpecificOutput` structs convert into it.

```rust
use sei_claude_agent_sdk::{
    ClaudeAgentOptions, HookCallback, HookEvent, HookMatcher, HookOnFailure,
    HookPermissionDecision, PreToolUseHookSpecificOutput, SyncHookJSONOutput,
};

let guard = HookCallback::new(|input, _tool_use_id, _context| async move {
    let command = input["tool_input"]["command"].as_str().unwrap_or_default();
    if !command.contains("rm -rf") {
        return Ok(SyncHookJSONOutput::default().into());
    }
    let mut deny = PreToolUseHookSpecificOutput::default();
    deny.permission_decision = Some(HookPermissionDecision::Deny);
    deny.permission_decision_reason = Some("destructive command".into());
    let mut output = SyncHookJSONOutput::default();
    output.hook_specific_output = Some(deny.into());
    Ok(output.into())
});

let options = ClaudeAgentOptions::builder()
    .hook(
        HookEvent::PreToolUse,
        HookMatcher::new(guard)
            .matcher("Bash")
            .on_failure(HookOnFailure::Block),
    )
    .include_hook_events(true)
    .build();
```

`on_failure(HookOnFailure::Block)` makes a failing callback block the action
instead of counting as no decision.

## Sessions

Local transcript helpers read `~/.claude/projects` and return the TS
shapes: `SDKSessionInfo` and `SessionMessage`.

```rust,no_run
use sei_claude_agent_sdk::{
    get_session_info, get_session_messages, list_sessions, ListSessionsOptions,
    SessionQueryOptions,
};

#[tokio::main]
async fn main() -> sei_claude_agent_sdk::Result<()> {
    let mut options = ListSessionsOptions::default();
    options.limit = Some(10);
    for session in list_sessions(&options).await? {
        println!("{} {}", session.session_id, session.summary);
    }

    let id = "00000000-0000-0000-0000-000000000000";
    let mut query = SessionQueryOptions::new(id);
    query.include_messages = true;
    if let Some(info) = get_session_info(id, &query).await? {
        println!("{info:?}");
    }
    for message in get_session_messages(id, &query).await? {
        println!("{} {}", message.r#type, message.uuid);
    }
    Ok(())
}
```

Also available: `list_subagents` / `get_subagent_messages`, `rename_session`,
`tag_session`, `fork_session`, `delete_session`, `import_session_to_store`,
and `*_from_store` / `*_via_store` variants for any `SessionStore`.

## Custom session stores

Implement `SessionStore` to mirror transcripts to external storage
(`ClaudeAgentOptions::builder().session_store(store)`). Only `append` and
`load` are required; listing, summaries, subkeys and delete are opt-in.
`InMemorySessionStore` is included for tests.

```rust
use async_trait::async_trait;
use sei_claude_agent_sdk::{Result, SessionKey, SessionStore, SessionStoreEntry};

struct MyStore;

#[async_trait]
impl SessionStore for MyStore {
    async fn append(&self, key: SessionKey, entries: Vec<SessionStoreEntry>) -> Result<()> {
        println!("append {} entries to {key:?}", entries.len());
        Ok(())
    }

    async fn load(&self, key: SessionKey) -> Result<Option<Vec<SessionStoreEntry>>> {
        println!("load {key:?}");
        Ok(None)
    }
}
```

Store adapters that keep summaries can call `fold_session_summary` inside
`append`.

## Error handling

Functions return `sei_claude_agent_sdk::Result<T>` (`Result<T, ClaudeSDKError>`).
Variants cover CLI discovery (`CLINotFoundError`), connection failures,
process exits (`ProcessError`), JSON decoding and message parsing. When a run
ends with an error result, the error is a `ResultError` carrying the result
`subtype`, `errors`, `api_error_status`, `terminal_reason` and raw payload.

```rust
use sei_claude_agent_sdk::ClaudeSDKError;

fn report(error: &ClaudeSDKError) {
    match error {
        ClaudeSDKError::Result(result) => {
            eprintln!("run failed ({:?}): {:?}", result.subtype, result.errors)
        }
        other if other.is_connection_error() => eprintln!("cannot reach the CLI: {other}"),
        other => eprintln!("error: {other} (exit code {:?})", other.exit_code()),
    }
}
```

## Custom transports

`Transport` is exported for alternative process or network transports;
`SubprocessCLITransport` is the default. Pass one to
`ClaudeAgentClient::with_transport` or the `*_with_transport` query functions.

## Testing

```bash
cargo test
cargo test --features otel
```

The README examples are compiled as doctests. The normal suite never calls
the paid API; the ignored real-CLI tests run only when the CLI is
authenticated:

```bash
cargo test --test e2e_cli -- --ignored
```

## Versioning

The crate follows [Semantic Versioning](https://semver.org/). A breaking change
to the public API is a new major version, checked by `cargo semver-checks`
against the last crates.io release.

- Public structs and enums are `#[non_exhaustive]`, so a field, option or
  variant that the TypeScript SDK adds arrives in a minor release. Build these
  types with their builder, with `Default` and field assignment, or with a
  constructor, and match them with a wildcard arm.
- The wire types come from [`claude-codes`](https://crates.io/crates/claude-codes),
  pinned to one exact version and re-exported as `sei_claude_agent_sdk::claude_codes`.
  A `claude-codes` update that would break those types waits for the next major.
- The `unstable-alpha` feature is outside the semver promise: like the
  TypeScript alpha APIs, it can change in any release.
- The minimum supported Rust version is 1.89. Raising it is a minor release.

## License

MIT
