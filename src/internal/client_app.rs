//! App label handling for the Claude Code subprocess.
//!
//! `CLAUDE_AGENT_SDK_CLIENT_APP` carries the developer's explicit
//! `ClaudeAgentOptions::client_app` (a Rust extension: TS takes the label
//! from `env` only).

/// Explicit app label, from `ClaudeAgentOptions::client_app`.
pub const EXPLICIT_CLIENT_APP_ENV: &str = "CLAUDE_AGENT_SDK_CLIENT_APP";
