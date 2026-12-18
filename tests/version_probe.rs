//! When the SDK runs `claude --version` (DECISIONS Q7, Q17, Q41): only when a
//! gated choice depends on it, never with `CLAUDE_AGENT_SDK_SKIP_VERSION_CHECK`
//! set or with a custom transport. Its own test binary, because it sets a
//! process-wide environment variable; the cases run in one test, in order.
#![cfg(unix)]

mod support;

use sei_claude_agent_sdk::{
    query_messages, query_messages_with_transport, ClaudeAgentOptions, MCPServerConfig,
    PermissionResult,
};
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use support::{result_frame, MockTransport};

/// A CLI that reports 2.1.352, appends a line to `probes.txt` per
/// `--version` call, records argv and the initialize request, and asks
/// `can_use_tool` once when `ask` is set.
fn fake_cli(ask: bool) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("claude-rust-probe-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("claude");
    let ask = if ask {
        r#"printf '%s\n' '{"type":"control_request","request_id":"perm_1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"pwd"},"tool_use_id":"toolu_1"}}'
IFS= read -r answer
printf '%s\n' "$answer" > "$here/answer.json"
"#
    } else {
        ""
    };
    let body = format!(
        r#"#!/bin/sh
here="$(dirname "$0")"
if [ "$1" = "--version" ]; then echo probe >> "$here/probes.txt"; echo '2.1.352 (Claude Code)'; exit 0; fi
for arg in "$@"; do printf '%s\n' "$arg"; done > "$here/argv.txt"
IFS= read -r init
printf '%s\n' "$init" > "$here/init.json"
rid=$(printf '%s' "$init" | sed -n 's/.*"request_id":"\([^"]*\)".*/\1/p')
printf '{{"type":"control_response","response":{{"subtype":"success","request_id":"%s","response":{{"mcp_servers_applied":true}}}}}}\n' "$rid"
IFS= read -r _user
{ask}printf '%s\n' '{{"type":"result","subtype":"success","duration_ms":1,"duration_api_ms":1,"is_error":false,"total_cost_usd":0,"num_turns":1,"session_id":"s"}}'
"#
    );
    std::fs::write(&script, body).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    (dir, script)
}

fn probes(dir: &Path) -> usize {
    std::fs::read_to_string(dir.join("probes.txt")).map_or(0, |s| s.lines().count())
}

fn read_json(dir: &Path, file: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(dir.join(file)).unwrap()).unwrap()
}

fn mcp() -> MCPServerConfig {
    MCPServerConfig::Stdio {
        command: "srv".into(),
        args: None,
        env: None,
        timeout: None,
        always_load: None,
    }
}

fn allow(
    builder: sei_claude_agent_sdk::ClaudeAgentOptionsBuilder,
) -> sei_claude_agent_sdk::ClaudeAgentOptionsBuilder {
    builder.can_use_tool(|_, _, _| async { Ok(PermissionResult::allow()) })
}

/// Runs a query against a fresh fake CLI; returns (probes, argv, initialize
/// request, can_use_tool answer).
async fn run(
    ask: bool,
    configure: impl FnOnce(
        sei_claude_agent_sdk::ClaudeAgentOptionsBuilder,
    ) -> sei_claude_agent_sdk::ClaudeAgentOptionsBuilder,
) -> (usize, Vec<String>, Value, Option<Value>) {
    let (dir, script) = fake_cli(ask);
    let options =
        configure(ClaudeAgentOptions::builder().cli_path(script.to_string_lossy().to_string()))
            .build();
    query_messages("hi", Some(options)).await.expect("query");
    let argv = std::fs::read_to_string(dir.join("argv.txt")).unwrap();
    let answer = ask.then(|| read_json(&dir, "answer.json"));
    let out = (
        probes(&dir),
        argv.lines().map(str::to_string).collect(),
        read_json(&dir, "init.json")["request"].clone(),
        answer,
    );
    let _ = std::fs::remove_dir_all(&dir);
    out
}

#[tokio::test]
async fn the_version_probe_runs_only_when_a_gated_choice_needs_it() {
    std::env::remove_var("CLAUDE_AGENT_SDK_SKIP_VERSION_CHECK");

    // Nothing gated: no probe.
    let (n, _, _, _) = run(false, |b| b).await;
    assert_eq!(n, 0, "plain session");

    // can_use_tool (Q17): one probe; 2.1.352 leaves updatedInput out.
    let (n, _, _, answer) = run(true, allow).await;
    assert_eq!(n, 1, "can_use_tool");
    let response = &answer.unwrap()["response"]["response"];
    assert_eq!(response["behavior"], "allow");
    assert!(response.get("updatedInput").is_none(), "{response}");

    // An MCP server under the default Auto delivery (Q7): one probe; 2.1.352
    // reads it in initialize.
    let (n, argv, init, _) = run(false, |b| b.mcp_server("ext", mcp())).await;
    assert_eq!(n, 1, "mcp server");
    assert!(init.get("mcpServers").is_some(), "{init}");
    assert!(!argv.iter().any(|a| a == "--mcp-config"), "{argv:?}");

    // Skipped: no probe, the version counts as unknown, so the gate falls
    // back as for a CLI older than every cutoff.
    std::env::set_var("CLAUDE_AGENT_SDK_SKIP_VERSION_CHECK", "1");
    let (n, argv, init, answer) = run(true, |b| allow(b).mcp_server("ext", mcp())).await;
    std::env::remove_var("CLAUDE_AGENT_SDK_SKIP_VERSION_CHECK");
    assert_eq!(n, 0, "skip variable");
    assert!(init.get("mcpServers").is_none(), "{init}");
    assert!(argv.iter().any(|a| a == "--mcp-config"), "{argv:?}");
    let response = &answer.unwrap()["response"]["response"];
    assert_eq!(response["updatedInput"], json!({"command": "pwd"}));

    // An empty value does not skip.
    std::env::set_var("CLAUDE_AGENT_SDK_SKIP_VERSION_CHECK", "");
    let (n, _, _, _) = run(true, allow).await;
    std::env::remove_var("CLAUDE_AGENT_SDK_SKIP_VERSION_CHECK");
    assert_eq!(n, 1, "empty skip variable");

    // A custom transport is never probed, even with a cli_path that could be.
    let (dir, script) = fake_cli(false);
    let transport = MockTransport::new();
    transport.push(result_frame());
    transport.lock().eof_when_drained = true;
    let options = allow(ClaudeAgentOptions::builder())
        .cli_path(script.to_string_lossy().to_string())
        .mcp_server("ext", mcp())
        .build();
    query_messages_with_transport("hi", Some(options), transport.boxed())
        .await
        .expect("query");
    assert_eq!(probes(&dir), 0, "custom transport");
    let init = &transport.lock().writes_of("control_request")[0]["request"];
    assert!(init.get("mcpServers").is_none(), "{init}");
    let _ = std::fs::remove_dir_all(&dir);
}
