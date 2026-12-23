//! Async Rust SDK for the Claude Code CLI, following the TypeScript
//! [`@anthropic-ai/claude-agent-sdk`](https://www.npmjs.com/package/@anthropic-ai/claude-agent-sdk)
//! (parity target: [`TS_SDK_PARITY_VERSION`]).
//!
//! The SDK spawns an authenticated local `claude` CLI and talks to it over the
//! stream-json control protocol. Entry points:
//!
//! - [`query()`] / [`stream_query`]: one-shot runs (the TS `query()`);
//!   [`stream_query`] yields each [`Message`] as a [`MessageStream`], and
//!   [`query_messages`] collects them.
//! - [`ClaudeAgentClient`]: an interactive session
//!   with [`receive_response`](ClaudeAgentClient::receive_response) /
//!   [`receive_messages`](ClaudeAgentClient::receive_messages) streams,
//!   [`collect_response`](ClaudeAgentClient::collect_response), event
//!   streaming and control requests (interrupt, model and permission-mode
//!   changes, MCP status, ...).
//! - [`ClaudeAgentOptions::builder`]: typed options, including hooks
//!   ([`HookMatcher`]), permission callbacks
//!   ([`ClaudeAgentOptionsBuilder::can_use_tool`]) and in-process SDK MCP
//!   servers ([`async_tool`], [`create_sdk_mcp_server`]).
//! - [`sessions`]: local transcript helpers ([`list_sessions`],
//!   [`get_session_messages`], ...) and [`SessionStore`]-backed variants.
//! - [`Transport`]: the transport extension point
//!   ([`SubprocessCLITransport`] by default).
//!
//! ```no_run
//! use sei_claude_agent_sdk::{claude_codes::ClaudeOutput, ClaudeAgentClient, ClaudeAgentOptions, Message};
//! use futures::StreamExt;
//!
//! # async fn run() -> sei_claude_agent_sdk::Result<()> {
//! let mut client = ClaudeAgentClient::new(ClaudeAgentOptions::default())?;
//! client.connect().await?;
//! client.query("What does this repository do?").await?;
//! let mut messages = client.receive_response();
//! while let Some(message) = messages.next().await {
//!     if let Message::Output(ClaudeOutput::Result(result)) = message? {
//!         println!("{:?}", result.result);
//!     }
//! }
//! client.disconnect().await?;
//! # Ok(())
//! # }
//! ```
//!
//! See the README for more examples; its code blocks are compiled as
//! doctests.

// docs.rs: label items that need a cargo feature.
#![cfg_attr(docsrs, feature(doc_cfg))]

/// TS alpha APIs (`startup`, `prewarm`, `resolveSettings`). Behind the
/// `unstable-alpha` feature and outside the semver promise: they change as
/// TS changes them, in minor releases.
#[cfg(feature = "unstable-alpha")]
pub mod alpha;
// Other modules use its internals (`netpath`, `StartupHooks`), so it always builds.
#[cfg(not(feature = "unstable-alpha"))]
#[allow(dead_code, unused_imports)]
pub(crate) mod alpha;
pub mod client;
mod client_stream;
pub mod client_types;
pub mod error;
pub mod mcp;
pub mod options;
pub mod query;
pub mod session_store;
pub mod session_summary;
pub mod sessions;
pub mod types;

/// SDK crate version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The `@anthropic-ai/claude-agent-sdk` version whose `sdk.d.ts` this crate
/// tracks (see `parity/CHECKLIST.md`).
pub const TS_SDK_PARITY_VERSION: &str = "0.3.353";

pub mod internal {
    pub mod cli_args;
    #[cfg(test)]
    mod cli_args_tests;
    pub mod cli_discovery;
    pub mod client_app;
    pub mod control;
    pub(crate) mod delivery;
    mod keychain;
    pub mod parser;
    pub(crate) mod redact;
    pub mod runtime;
    pub mod sdk_mcp;
    pub mod session_resume;
    #[cfg(test)]
    mod session_resume_tests;
    pub mod session_store_validation;
    pub mod sessions_fs;
    mod stdout_decoder;
    pub mod transcript_mirror;
    pub mod transport;
}

// Re-export commonly used types
pub use types::*;

/// The wire message types [`Message::Output`] and [`Message::User`] wrap (`ClaudeOutput`,
/// `ContentBlock`, the message structs).
pub use claude_codes;

pub type McpServerInfo = types::MCPServerInfo;
pub type McpServerStatus = types::MCPServerStatus;
pub type McpStatusResponse = types::MCPStatusResponse;
pub type McpToolAnnotations = types::MCPToolAnnotations;
pub type McpToolInfo = types::MCPToolInfo;

// Re-export error types
pub use error::ResultError;
pub use error::{
    CLIConnectionError, CLIJSONDecodeError, CLINotFoundError, ClaudeSDKError, ErrorMetadata,
    MessageParseError, ProcessError, Result,
};

// Re-export options types
pub use options::ClaudeAgentOptionsBuilder;

// Re-export query function and types
pub use query::{
    query, query_messages, query_messages_with_transport, query_stream_messages,
    query_stream_messages_with_transport, stream_query, stream_query_with_transport, QueryPrompt,
    QueryResult, TokenUsage,
};

/// A stream of parsed messages (see [`stream_query`] and
/// [`ClaudeAgentClient::receive_messages`]).
pub use internal::runtime::MessageStream;

// The transport extension point.
pub use internal::transport::{SubprocessCLITransport, Transport, TransportOptions};

// Re-export client types
pub use client::{ClaudeAgentClient, SpawnedStream, SpawnedStreamCleanup};
pub use client_types::{MessageResponse, StreamEvent};

// Re-export in-process MCP helpers
pub use mcp::{async_tool, async_tool_with_annotations, SdkMcpServer, SdkMcpToolResult};
pub use mcp::{
    create_sdk_mcp_server, create_sdk_mcp_server_with_version, initialize_server, tool,
    tool_with_annotations, MCPContent, MCPTool, MCPToolAnnotations, SdkMcpTool, SimpleMCPServer,
};

// Re-export session store and session helpers
pub use session_store::{
    project_key_for_directory, InMemorySessionStore, SessionKey, SessionListSubkeysKey,
    SessionStore, SessionStoreEntry, SessionStoreHandle, SessionStoreListEntry,
    SessionSummaryEntry,
};
pub use sessions::{
    archive_session, delete_session, delete_session_via_store, fork_session,
    fork_session_via_store, get_session_info, get_session_info_from_store, get_session_messages,
    get_session_messages_from_store, get_subagent_messages, get_subagent_messages_from_store,
    import_session_to_store, list_sessions, list_sessions_from_store, list_subagents,
    list_subagents_from_store, rename_session, rename_session_via_store, tag_session,
    tag_session_via_store, unarchive_session, ForkSessionResult, ImportSessionOptions,
    IncludeCommandRows, ListSessionsOptions, LocalForkSessionResult, SDKSessionInfo,
    SDKSessionMessage, SessionInfo, SessionMessage, SessionMutationOptions, SessionQueryOptions,
};

// Store adapters call this inside append() (TS `foldSessionSummary`).
pub use session_summary::fold_session_summary;

// Compile the README's code examples as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
pub struct ReadmeDoctests;
