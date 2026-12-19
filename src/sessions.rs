//! Session management for Claude Agent SDK.
//!
//! Local-disk helpers (`list_sessions`, `get_session_messages`, ...) read the
//! CLI's `~/.claude/projects/<project>/<session>.jsonl` transcripts; the
//! `*_from_store` / `*_via_store` variants operate on a [`SessionStore`].
//!
//! [`SessionStore`]: crate::session_store::SessionStore

use crate::error::Result;
use crate::internal::sessions_fs;
use serde::{Deserialize, Serialize};

pub(crate) mod archive;
pub(crate) mod chain;
pub(crate) mod fork_core;
pub(crate) mod js;
pub(crate) mod js_date;
pub(crate) mod lite;
pub(crate) mod paths;
pub(crate) mod prompt;
pub(crate) mod sanitize;

pub mod store;
pub use store::*;
pub mod store_fork;
pub use store_fork::*;
pub mod import;
pub use import::*;
pub mod local_fork;
pub use chain::IncludeCommandRows;
pub use fork_core::ForkSessionResult;

/// Former name of the local session metadata type; local listings now return
/// the same [`SDKSessionInfo`] shape as `list_sessions()`.
pub type SessionInfo = SDKSessionInfo;

/// Former name of the fork result returned by [`fork_session`].
pub type LocalForkSessionResult = ForkSessionResult;

/// A user or assistant message from a session transcript (TS
/// `SessionMessage`), returned by the local and store-backed readers.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[non_exhaustive]
pub struct SessionMessage {
    /// `"user"`, `"assistant"`, or `"system"` (only with
    /// `include_system_messages`).
    pub r#type: String,
    /// Unique message identifier (entry `uuid`).
    pub uuid: String,
    /// ID of the session this message belongs to (entry `sessionId`).
    pub session_id: String,
    /// Raw Anthropic API message object (role, content, ...), unmodified.
    pub message: serde_json::Value,
    /// For subagent messages: the Agent `tool_use` id in the parent session
    /// that spawned the subagent. Always `None` for main-session messages.
    #[serde(default)]
    pub parent_tool_use_id: Option<String>,
    /// For subagent messages: the agent id of the spawning subagent (nested
    /// subagents). Always `None` for main-session messages.
    #[serde(default)]
    pub parent_agent_id: Option<String>,
    /// The other fields TS sets at runtime though `sdk.d.ts` does not
    /// declare them (`timestamp`, `is_meta`, `origin`, `tool_result_meta`,
    /// `isSynthetic`, `wakeup_prompt`, `local_command_source`, ...).
    #[serde(flatten, default)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// Options for listing sessions.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ListSessionsOptions {
    /// Project directory to list sessions for; `None` lists every project.
    pub directory: Option<String>,
    /// Maximum number of sessions to return (`Some(0)` means no limit).
    pub limit: Option<usize>,
    /// Number of sessions to skip from the start of the sorted result.
    pub offset: Option<usize>,
    /// When `directory` is inside a git repository, also include sessions
    /// from every git worktree of that repository. Defaults to `true`.
    pub include_worktrees: bool,
    /// Include programmatic sessions (SDK entrypoints `sdk-cli`, `sdk-ts`,
    /// `sdk-py`), daemon sessions and terminal sessions another session's
    /// tool started (TS `includeProgrammatic`). Defaults to `true`; IDE
    /// session pickers pass `false` to match `/resume`.
    pub include_programmatic: bool,
}

impl Default for ListSessionsOptions {
    fn default() -> Self {
        Self {
            directory: None,
            limit: None,
            offset: None,
            include_worktrees: true,
            include_programmatic: true,
        }
    }
}

/// Options for querying sessions.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct SessionQueryOptions {
    pub session_id: String,
    pub include_messages: bool,
    pub directory: Option<String>,
    pub limit: Option<usize>,
    pub offset: Option<usize>,
    /// `get_session_messages`: also return `system` entries (compact
    /// boundaries, informational notices) of the chain (TS
    /// `includeSystemMessages`, default `false`).
    pub include_system_messages: bool,
    /// `get_session_messages`: also return scheduled firings recorded as
    /// meta prompts, with `isSynthetic`, `wakeup_source` and
    /// `wakeup_prompt` (TS `includeFiredPrompts`, read at runtime though
    /// not declared in `sdk.d.ts`).
    pub include_fired_prompts: bool,
    /// `get_session_messages`: which local slash-command rows come back
    /// (TS `includeCommandRows`, read at runtime though not declared in
    /// `sdk.d.ts`). `None` is TS `undefined`.
    pub include_command_rows: Option<IncludeCommandRows>,
}

impl SessionQueryOptions {
    pub fn new(session_id: impl Into<String>) -> Self {
        Self {
            session_id: session_id.into(),
            include_messages: false,
            directory: None,
            limit: None,
            offset: None,
            include_system_messages: false,
            include_fired_prompts: false,
            include_command_rows: None,
        }
    }
}

/// Options for mutating sessions.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct SessionMutationOptions {
    pub session_id: String,
    pub directory: Option<String>,
}

impl SessionMutationOptions {
    pub fn new(session_id: impl Into<String>) -> Self {
        Self {
            session_id: session_id.into(),
            directory: None,
        }
    }
}

/// List sessions with metadata extracted from stat + head/tail reads, sorted
/// by `last_modified` descending.
pub async fn list_sessions(opts: &ListSessionsOptions) -> Result<Vec<SDKSessionInfo>> {
    Ok(sessions_fs::list_sessions(opts).await)
}

/// Read metadata for a single session. `Ok(None)` when the session id is not
/// a UUID, the file is missing/empty, it is a sidechain session, or it has no
/// extractable summary.
pub async fn get_session_info(
    session_id: &str,
    opts: &SessionQueryOptions,
) -> Result<Option<SDKSessionInfo>> {
    Ok(sessions_fs::get_session_info(session_id, opts.directory.as_deref()).await)
}

/// Read a session's conversation messages (TS `getSessionMessages`): the
/// chain to the latest leaf with compact boundaries' preserved messages,
/// parallel tool calls, host rows and delivered queued commands. Empty for
/// an invalid or missing session; an error where TS rejects (a malformed
/// `preservedMessages`).
pub async fn get_session_messages(
    session_id: &str,
    opts: &SessionQueryOptions,
) -> Result<Vec<SessionMessage>> {
    sessions_fs::get_session_messages(
        session_id,
        opts.directory.as_deref(),
        &chain::MessageOptions {
            limit: opts.limit,
            offset: opts.offset.unwrap_or(0),
            include_system_messages: opts.include_system_messages,
            include_fired_prompts: opts.include_fired_prompts,
            include_command_rows: opts.include_command_rows,
        },
    )
    .await
    .map_err(crate::error::ClaudeSDKError::Session)
}

/// List subagent IDs for a specific session. Empty for an invalid or missing
/// session.
pub async fn list_subagents(session_id: &str, opts: &SessionQueryOptions) -> Result<Vec<String>> {
    Ok(sessions_fs::list_subagents(session_id, opts.directory.as_deref()).await)
}

/// Get messages for a specific subagent transcript. Each message carries the
/// `parent_tool_use_id` / `parent_agent_id` recorded in the subagent's
/// `.meta.json` sidecar.
pub async fn get_subagent_messages(
    session_id: &str,
    agent_id: &str,
    opts: &SessionQueryOptions,
) -> Result<Vec<SessionMessage>> {
    Ok(sessions_fs::get_subagent_messages(
        session_id,
        agent_id,
        opts.directory.as_deref(),
        opts.limit,
        opts.offset.unwrap_or(0),
    )
    .await)
}

/// Rename a session by appending a `custom-title` entry.
pub async fn rename_session(
    session_id: &str,
    title: &str,
    opts: &SessionMutationOptions,
) -> Result<()> {
    sessions_fs::rename_session(session_id, title, opts.directory.as_deref()).await
}

/// Tag a session. Pass `None` to clear the tag.
pub async fn tag_session(
    session_id: &str,
    tag: Option<&str>,
    opts: &SessionMutationOptions,
) -> Result<()> {
    sessions_fs::tag_session(session_id, tag, opts.directory.as_deref()).await
}

/// Fork a local session transcript into a new session file.
pub async fn fork_session(
    session_id: &str,
    opts: &SessionMutationOptions,
    up_to_message_id: Option<&str>,
    title: Option<&str>,
) -> Result<ForkSessionResult> {
    local_fork::fork_session(
        session_id,
        opts.directory.as_deref(),
        up_to_message_id,
        title,
    )
    .await
}

/// Archive a session (TS `archiveSession`). It stays on disk and
/// `list_sessions` still returns it, with `archived: Some(true)`; a prompt
/// sent in it later unarchives it. The mark is a file beside the local
/// transcript, so there is no `SessionStore` form (TS throws for one).
/// Errors when the session is not found.
pub async fn archive_session(session_id: &str, opts: &SessionMutationOptions) -> Result<()> {
    sessions_fs::set_session_archived(session_id, true, opts.directory.as_deref()).await
}

/// Unarchive a session (TS `unarchiveSession`): `archived` reads
/// `Some(false)` afterwards.
pub async fn unarchive_session(session_id: &str, opts: &SessionMutationOptions) -> Result<()> {
    sessions_fs::set_session_archived(session_id, false, opts.directory.as_deref()).await
}

/// Delete a session transcript and its subagent directory.
pub async fn delete_session(session_id: &str, opts: &SessionMutationOptions) -> Result<()> {
    sessions_fs::delete_session(session_id, opts.directory.as_deref()).await
}
