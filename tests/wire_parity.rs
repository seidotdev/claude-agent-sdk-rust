//! Parsing real CLI wire shapes into [`Message`] (claude-codes types).

use sei_claude_agent_sdk::claude_codes::{
    ClaudeOutput, ContentBlock, KnownSystemEvent, RateLimitStatus, StopReason, SystemSubtype,
    TaskStatus,
};
use sei_claude_agent_sdk::internal::parser::parse_message_value;
use sei_claude_agent_sdk::{Message, SdkUserMessage};
use serde_json::json;

const SESSION: &str = "c443adbf-bad8-4d58-a3a5-42fea9e0dfd2";

fn parse(raw: serde_json::Value) -> ClaudeOutput {
    match parse_message_value(raw).expect("valid message") {
        Message::Output(output) => output,
        other => panic!("expected a known message, got {other:?}"),
    }
}

fn parse_user(raw: serde_json::Value) -> SdkUserMessage {
    match parse_message_value(raw).expect("valid message") {
        Message::User(user) => user,
        other => panic!("expected a user message, got {other:?}"),
    }
}

fn system_event(raw: serde_json::Value) -> KnownSystemEvent {
    match parse(raw) {
        ClaudeOutput::System(system) => system.as_known_system_event().expect("typed system event"),
        other => panic!("expected a system message, got {other:?}"),
    }
}

/// `Message` serializes back to the wire JSON it was parsed from.
fn assert_round_trips(raw: serde_json::Value) {
    let message = parse_message_value(raw.clone()).unwrap();
    assert_eq!(serde_json::to_value(&message).unwrap(), raw);
}

#[test]
fn deserializes_user_message_from_cli_wire_shape() {
    let user = parse_user(json!({
        "type": "user",
        "message": {"role": "user", "content": "hello"},
        "parent_tool_use_id": null,
        "session_id": SESSION,
        "uuid": "user-1"
    }));
    assert_eq!(user.session_id.as_deref(), Some(SESSION));
    let user = user.payload;
    assert!(
        matches!(&user.message.content[..], [ContentBlock::Text(text)] if text.text == "hello")
    );
    assert_eq!(user.uuid.as_deref(), Some("user-1"));
    assert_eq!(user.parent_tool_use_id, None);
}

#[test]
fn deserializes_assistant_message_with_nested_metadata_and_server_tools() {
    let parsed = parse(json!({
        "type": "assistant",
        "message": {
            "id": "msg_1",
            "role": "assistant",
            "model": "claude-sonnet-4-5",
            "stop_reason": "end_turn",
            "usage": {"input_tokens": 1, "output_tokens": 2},
            "content": [
                {"type": "text", "text": "hi"},
                {"type": "server_tool_use", "id": "srv_1", "name": "web_search", "input": {"query": "rust"}},
                {"type": "advisor_tool_result", "tool_use_id": "srv_1", "content": {"type": "web_search_result"}}
            ]
        },
        "session_id": "sess_1",
        "uuid": "assistant-1"
    }));
    let ClaudeOutput::Assistant(assistant) = parsed else {
        panic!("expected assistant message, got {parsed:?}");
    };
    let content = &assistant.message;
    assert_eq!(content.id, "msg_1");
    assert_eq!(content.model, "claude-sonnet-4-5");
    assert_eq!(content.stop_reason, Some(StopReason::EndTurn));
    assert_eq!(
        content.usage.as_ref().map(|usage| usage.output_tokens),
        Some(2)
    );
    assert_eq!(assistant.session_id, "sess_1");
    assert_eq!(assistant.uuid.as_deref(), Some("assistant-1"));
    assert!(matches!(content.content[0], ContentBlock::Text(_)));
    assert!(
        matches!(&content.content[1], ContentBlock::ServerToolUse(tool) if tool.name == "web_search")
    );
    // A block type claude-codes does not model is kept raw.
    assert!(
        matches!(&content.content[2], ContentBlock::Unknown(raw) if raw["type"] == "advisor_tool_result")
    );
}

#[test]
fn deserializes_result_message_current_fields() {
    let parsed = parse(json!({
        "type": "result",
        "subtype": "success",
        "duration_ms": 10,
        "duration_api_ms": 8,
        "is_error": false,
        "num_turns": 1,
        "total_cost_usd": 0.01,
        "session_id": "sess_1",
        "stop_reason": "end_turn",
        "terminal_reason": "completed",
        "modelUsage": {"claude-sonnet-4-5": {"inputTokens": 1, "costUSD": 0.01}},
        "deferred_tool_use": {"id": "toolu_1", "name": "Bash", "input": {"command": "pwd"}},
        "errors": ["recoverable"],
        "api_error_status": 429,
        "origin": {"kind": "task-notification", "subkind": "scheduled-trigger"},
        "user_message_uuid": "u-2",
        "user_message_uuids": ["u-1", "u-2"],
        "uuid": "result-1"
    }));
    let ClaudeOutput::Result(result) = parsed else {
        panic!("expected result message, got {parsed:?}");
    };
    let usage = &result.model_usage.as_ref().unwrap()["claude-sonnet-4-5"];
    assert_eq!(usage.input_tokens, 1);
    assert_eq!(usage.cost_usd, 0.01);
    assert_eq!(result.deferred_tool_use.unwrap().name, "Bash");
    assert_eq!(result.errors, ["recoverable"]);
    assert_eq!(result.api_error_status, Some(429));
    assert_eq!(result.stop_reason.as_deref(), Some("end_turn"));
    assert_eq!(result.terminal_reason.as_deref(), Some("completed"));
    let origin = result.origin.expect("origin");
    assert_eq!(origin.kind, "task-notification");
    assert_eq!(origin.extra["subkind"], "scheduled-trigger");
    assert_eq!(result.user_message_uuid.as_deref(), Some("u-2"));
    assert_eq!(result.user_message_uuids, ["u-1", "u-2"]);
    assert_eq!(result.uuid.as_deref(), Some("result-1"));
}

#[test]
fn parser_returns_typed_task_system_messages() {
    let event = system_event(json!({
        "type": "system",
        "subtype": "task_progress",
        "task_id": "task-abc",
        "description": "Halfway",
        "usage": {"total_tokens": 123, "tool_uses": 2, "duration_ms": 456},
        "uuid": "uuid-1",
        "session_id": "session-1",
        "tool_use_id": "toolu_1",
        "last_tool_name": "Read"
    }));
    let KnownSystemEvent::TaskProgress(progress) = event else {
        panic!("expected task progress, got {event:?}");
    };
    assert_eq!(progress.task_id, "task-abc");
    assert_eq!(progress.usage.total_tokens, 123);
    assert_eq!(progress.tool_use_id.as_deref(), Some("toolu_1"));
    assert_eq!(progress.last_tool_name.as_deref(), Some("Read"));
}

#[test]
fn parser_returns_typed_task_updated_message_with_status_from_patch() {
    let event = system_event(json!({
        "type": "system",
        "subtype": "task_updated",
        "task_id": "task-xyz",
        "patch": {"status": "killed", "end_time": 1234},
        "session_id": "session-1",
        "uuid": "uuid-9"
    }));
    let KnownSystemEvent::TaskUpdated(updated) = event else {
        panic!("expected task_updated, got {event:?}");
    };
    assert_eq!(updated.task_id, "task-xyz");
    assert_eq!(updated.patch.status, Some(TaskStatus::Killed));
    assert_eq!(updated.patch.end_time, Some(1234));
    assert!(sei_claude_agent_sdk::is_terminal_task_status("killed"));
}

#[test]
fn system_messages_with_partial_payloads_still_reach_the_caller() {
    // A system payload that misses fields its typed view needs is still a
    // message (its raw data kept), never a parse error.
    for raw in [
        json!({"type": "system", "subtype": "task_updated", "task_id": "t", "patch": {"end_time": 1}}),
        json!({"type": "system", "subtype": "task_progress", "task_id": "t", "description": "d",
               "uuid": "u", "session_id": "s", "usage": {"total_tokens": null, "tool_uses": 3.0}}),
        json!({"type": "system", "subtype": "task_started", "description": "d", "uuid": "u", "session_id": "s"}),
        json!({"type": "system", "subtype": "hook_started"}),
    ] {
        assert!(
            matches!(parse(raw.clone()), ClaudeOutput::System(_)),
            "{raw}"
        );
        assert_round_trips(raw);
    }
    // `subtype` itself is required.
    assert!(parse_message_value(json!({"type": "system"})).is_err());
}

#[test]
fn parser_returns_typed_hook_system_messages() {
    let event = system_event(json!({
        "type": "system",
        "subtype": "hook_response",
        "hook_id": "h1",
        "hook_name": "PostToolUse:Bash",
        "hook_event": "PostToolUse",
        "session_id": "session-1",
        "uuid": "uuid-1",
        "output": "",
        "exit_code": 0,
        "outcome": "success"
    }));
    let KnownSystemEvent::HookResponse(hook) = event else {
        panic!("expected hook_response, got {event:?}");
    };
    assert_eq!(hook.hook_event, "PostToolUse");
    assert_eq!(hook.session_id.as_deref(), Some("session-1"));
    assert_eq!(hook.outcome, "success");
}

#[test]
fn mirror_error_exposes_typed_session_key() {
    let raw = json!({
        "type": "system",
        "subtype": "mirror_error",
        "key": {"projectKey": "proj", "sessionId": "sess", "subpath": "subagents/a"},
        "error": "disk full",
        "uuid": "u",
        "session_id": "sess"
    });
    let KnownSystemEvent::MirrorError(mirror) = system_event(raw.clone()) else {
        panic!("expected mirror_error");
    };
    assert_eq!(mirror.error, "disk full");
    assert_eq!(mirror.key.project_key, "proj");
    assert_eq!(mirror.key.session_id, "sess");
    assert_eq!(mirror.key.subpath.as_deref(), Some("subagents/a"));
    assert_round_trips(raw);
}

#[test]
fn parser_accepts_rate_limit_wire_values() {
    let raw = json!({
        "type": "rate_limit_event",
        "rate_limit_info": {
            "status": "throttled",
            "resetsAt": 1700000000,
            "utilization": 0.91,
            "overageStatus": "allowed_warning",
            "isUsingOverage": true
        },
        "uuid": "abc-123",
        "session_id": "session_xyz"
    });
    let ClaudeOutput::RateLimitEvent(event) = parse(raw.clone()) else {
        panic!("expected rate limit event");
    };
    assert_eq!(event.uuid.as_deref(), Some("abc-123"));
    assert_eq!(event.session_id, "session_xyz");
    let info = &event.rate_limit_info;
    // Unknown status values are kept, not fatal.
    assert_eq!(
        info.status,
        RateLimitStatus::Unknown("throttled".to_string())
    );
    assert_eq!(info.resets_at, Some(1700000000));
    assert_eq!(info.utilization, Some(0.91));
    assert_eq!(info.is_using_overage, Some(true));
    assert_round_trips(raw);
}

#[test]
fn parser_accepts_string_tool_use_result_from_builtin_tool() {
    // The CLI sometimes echoes a tool result as a bare string (e.g. a
    // built-in tool's error text) instead of a structured object.
    let text = "Error: File does not exist. Note: your current working directory is /tmp";
    let user = parse_user(json!({
        "type": "user",
        "message": {"role": "user", "content": "ack"},
        "tool_use_result": text,
        "parent_tool_use_id": "toolu_42",
        "session_id": SESSION
    }));
    assert_eq!(user.payload.tool_use_result, Some(json!(text)));
}

#[test]
fn assistant_unknown_content_blocks_are_kept_not_fatal() {
    let parsed = parse(json!({
        "type": "assistant",
        "message": {
            "id": "msg_1",
            "role": "assistant",
            "model": "claude-sonnet-4-5",
            "content": [
                {"type": "redacted_thinking", "data": "abc"},
                {"type": "text", "text": "hi"},
                {"type": "web_search_tool_result", "tool_use_id": "srv_1", "content": []},
                {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "ls"}},
                {"type": "some_future_block"}
            ]
        },
        "session_id": "s"
    }));
    let ClaudeOutput::Assistant(assistant) = parsed else {
        panic!("expected assistant");
    };
    let types: Vec<&str> = assistant
        .message
        .content
        .iter()
        .map(ContentBlock::block_type)
        .collect();
    assert_eq!(
        types,
        [
            "redacted_thinking",
            "text",
            "web_search_tool_result",
            "tool_use",
            "some_future_block"
        ]
    );
    assert!(
        matches!(&assistant.message.content[3], ContentBlock::ToolUse(tool) if tool.id == "t1")
    );
}

#[test]
fn assistant_carries_user_message_uuids() {
    let parsed = parse(json!({
        "type": "assistant",
        "message": {
            "id": "msg_42",
            "role": "assistant",
            "model": "claude-sonnet-4-5",
            "content": [{"type": "text", "text": "hi"}]
        },
        "session_id": "s",
        "user_message_uuid": "u-1",
        "user_message_uuids": ["u-0", "u-1"]
    }));
    let ClaudeOutput::Assistant(assistant) = parsed else {
        panic!("expected assistant");
    };
    assert_eq!(assistant.user_message_uuid.as_deref(), Some("u-1"));
    assert_eq!(assistant.user_message_uuids, ["u-0", "u-1"]);
}

#[test]
fn stream_event_carries_user_message_uuids() {
    let parsed = parse(json!({
        "type": "stream_event",
        "uuid": "e-1",
        "session_id": "s",
        "parent_tool_use_id": null,
        "event": {"type": "message_start", "message": {"id": "msg_1"}},
        "user_message_uuid": "u-1",
        "user_message_uuids": ["u-1"]
    }));
    let ClaudeOutput::StreamEvent(event) = parsed else {
        panic!("expected stream event");
    };
    assert_eq!(event.user_message_uuid.as_deref(), Some("u-1"));
    assert_eq!(event.user_message_uuids, ["u-1"]);
}

#[test]
fn conversation_reset_message_parses_and_requires_fields() {
    let raw = json!({
        "type": "conversation_reset",
        "new_conversation_id": "conv-2",
        "uuid": "r-1",
        "session_id": "old-session"
    });
    let ClaudeOutput::ConversationReset(reset) = parse(raw.clone()) else {
        panic!("expected conversation reset");
    };
    assert_eq!(reset.new_conversation_id, "conv-2");
    assert_eq!(reset.uuid, "r-1");
    assert_eq!(reset.session_id, "old-session");
    assert_round_trips(raw);

    match parse_message_value(json!({"type": "conversation_reset", "uuid": "r", "session_id": "s"}))
    {
        Err(sei_claude_agent_sdk::ClaudeSDKError::MessageParse(err)) => {
            assert!(
                err.message.contains("new_conversation_id"),
                "{}",
                err.message
            )
        }
        other => panic!("expected a MessageParse error, got {other:?}"),
    }
}

#[test]
fn user_message_origin_and_typed_blocks() {
    let raw = json!({
        "type": "user",
        "message": {
            "role": "user",
            "content": [
                {"type": "text", "text": "look"},
                {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "QUJD"}},
                {"type": "tool_result", "tool_use_id": "t1", "content": "ok", "is_error": false}
            ]
        },
        "origin": {
            "kind": "peer",
            "from": "uds:/tmp/peer.sock",
            "name": "Reviewer",
            "verifiedPeerPid": 4242
        },
        "session_id": SESSION
    });
    let user = parse_user(raw.clone()).payload;
    let origin = user.origin.as_ref().expect("origin");
    assert_eq!(origin.kind, "peer");
    assert_eq!(origin.extra["from"], "uds:/tmp/peer.sock");
    assert_eq!(origin.extra["verifiedPeerPid"], 4242);
    assert_eq!(serde_json::to_value(origin).unwrap(), raw["origin"]);

    let blocks = &user.message.content;
    assert_eq!(blocks.len(), 3);
    assert!(matches!(&blocks[0], ContentBlock::Text(text) if text.text == "look"));
    assert!(matches!(&blocks[1], ContentBlock::Image(_)));
    assert!(matches!(&blocks[2], ContentBlock::ToolResult(result) if result.tool_use_id == "t1"));
}

#[test]
fn system_message_round_trips_its_raw_payload() {
    let raw = json!({
        "type": "system",
        "subtype": "compact_boundary",
        "uuid": "u",
        "session_id": "s"
    });
    let ClaudeOutput::System(system) = parse(raw.clone()) else {
        panic!("expected system");
    };
    assert_eq!(system.subtype, SystemSubtype::CompactBoundary);
    let encoded = serde_json::to_string(&parse_message_value(raw.clone()).unwrap()).unwrap();
    assert_eq!(encoded.matches("\"type\"").count(), 1);
    assert_eq!(encoded.matches("\"subtype\"").count(), 1);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&encoded).unwrap(),
        raw
    );
}

#[test]
fn system_init_typed_view() {
    let raw = json!({
        "type": "system",
        "subtype": "init",
        "uuid": "u",
        "session_id": "s",
        "apiKeySource": "none",
        "claude_code_version": "2.1.205",
        "cwd": "/work",
        "tools": ["Bash", "Read"],
        "mcp_servers": [{"name": "docs", "status": "connected", "source": "sdk"}],
        "model": "claude-opus-4-7",
        "permissionMode": "default",
        "slash_commands": ["compact"],
        "output_style": "default",
        "skills": [],
        "plugins": [{"name": "p", "path": "/p", "version": "1.0.0"}],
        "fast_mode_state": "cooldown",
        "capabilities": ["interrupt_receipt_v1"]
    });
    let ClaudeOutput::System(system) = parse(raw.clone()) else {
        panic!("expected system");
    };
    let init = system.as_init().expect("init data");
    assert_eq!(init.session_id, "s");
    assert_eq!(init.cwd.as_deref(), Some("/work"));
    assert_eq!(init.model.as_deref(), Some("claude-opus-4-7"));
    assert_eq!(init.tools, ["Bash", "Read"]);
    assert_eq!(init.mcp_servers[0]["source"], "sdk");
    assert_eq!(init.claude_code_version.as_deref(), Some("2.1.205"));
    assert_round_trips(raw);
}

// --- types workstream: argv + initialize wire shapes via a fake CLI ---------

#[cfg(unix)]
fn fake_cli_recording_argv_and_initialize() -> (std::path::PathBuf, std::path::PathBuf) {
    fake_cli_with_version("no version here")
}

/// Records argv and the initialize request; `--version` prints
/// `version_line`. The initialize response confirms every delivered field.
#[cfg(unix)]
fn fake_cli_with_version(version_line: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    let dir = std::env::temp_dir().join(format!("claude-rust-types-wire-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("claude");
    let body = r#"#!/bin/sh
if [ "$1" = "--version" ]; then printf '%s\n' "VERSION_LINE"; exit 0; fi
here="$(dirname "$0")"
for arg in "$@"; do printf '%s\n' "$arg"; done > "$here/argv.txt"
IFS= read -r init
printf '%s\n' "$init" > "$here/init.json"
rid=$(printf '%s' "$init" | sed -n 's/.*"request_id":"\([^"]*\)".*/\1/p')
printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s","response":{"settings_applied":true,"mcp_servers_applied":true,"plugins_applied":true,"managed_settings_applied":true,"disallowed_tools_applied":true,"additional_directories_applied":true}}}\n' "$rid"
IFS= read -r _user
printf '%s\n' '{"type":"result","subtype":"success","duration_ms":1,"duration_api_ms":1,"is_error":false,"total_cost_usd":0,"num_turns":1,"session_id":"s"}'
"#
    .replace("VERSION_LINE", version_line);
    let mut file = std::fs::File::create(&script).unwrap();
    file.write_all(body.as_bytes()).unwrap();
    file.sync_all().unwrap();
    // Close the handle before exec to avoid ETXTBSY.
    drop(file);
    let mut permissions = std::fs::metadata(&script).unwrap().permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&script, permissions).unwrap();
    (dir, script)
}

#[cfg(unix)]
#[tokio::test]
async fn typed_option_literals_reach_argv_and_initialize() {
    use sei_claude_agent_sdk::{
        query_messages, AgentDefinition, AgentEffort, ClaudeAgentOptions, EffortLevel,
        SandboxSettings, SystemPromptPreset, ThinkingConfig, ThinkingDisplay,
    };

    let (dir, script) = fake_cli_recording_argv_and_initialize();
    let options = ClaudeAgentOptions::builder()
        .cli_path(script.to_string_lossy().to_string())
        .thinking(ThinkingConfig::enabled(2048).with_display(ThinkingDisplay::Summarized))
        .sandbox({
            let mut sandbox_settings = SandboxSettings::default();
            sandbox_settings.enabled = Some(true);
            sandbox_settings.ignore_violations = Some(
                [("*".to_string(), vec!["/etc/hosts".to_string()])]
                    .into_iter()
                    .collect(),
            );
            sandbox_settings
        })
        .system_prompt_preset(SystemPromptPreset::claude_code().with_exclude_dynamic_sections(true))
        .agent("level", {
            let mut agent_definition = AgentDefinition::new("Level agent", "p1");
            agent_definition.effort = Some(EffortLevel::Max.into());
            agent_definition
        })
        .agent("tokens", {
            let mut agent_definition = AgentDefinition::new("Token agent", "p2");
            agent_definition.effort = Some(AgentEffort::Tokens(1234));
            agent_definition
        })
        .build();

    let messages = query_messages("hi", Some(options)).await.expect("query");
    assert!(matches!(
        messages.last(),
        Some(Message::Output(ClaudeOutput::Result(_)))
    ));

    let argv = std::fs::read_to_string(dir.join("argv.txt")).unwrap();
    let argv: Vec<&str> = argv.lines().collect();
    let flag = |name: &str| {
        argv.iter()
            .position(|a| *a == name)
            .map(|i| argv[i + 1].to_string())
    };
    assert!(argv.contains(&"--max-thinking-tokens=2048"), "{argv:?}");
    assert!(argv.contains(&"--thinking-display=summarized"), "{argv:?}");
    let settings: serde_json::Value =
        serde_json::from_str(&flag("--settings").expect("--settings")).unwrap();
    assert_eq!(
        settings,
        json!({"sandbox": {"enabled": true, "ignoreViolations": {"*": ["/etc/hosts"]}, "failIfUnavailable": true}})
    );

    let init: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("init.json")).unwrap()).unwrap();
    let request = &init["request"];
    assert_eq!(request["subtype"], "initialize");
    assert_eq!(request["excludeDynamicSections"], true);
    assert_eq!(
        request["agents"],
        json!({
            "level": {"description": "Level agent", "prompt": "p1", "effort": "max"},
            "tokens": {"description": "Token agent", "prompt": "p2", "effort": 1234}
        })
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
mod delivery_gate {
    use super::*;
    use sei_claude_agent_sdk::{
        query_messages, ClaudeAgentOptions, ClaudeAgentOptionsBuilder, Delivery, MCPServerConfig,
        SDKPluginConfig, SandboxSettings,
    };

    fn options(script: &std::path::Path) -> ClaudeAgentOptionsBuilder {
        ClaudeAgentOptions::builder()
            .cli_path(script.to_string_lossy().to_string())
            .mcp_server("ext", {
                let mut config = MCPServerConfig::stdio("srv");
                if let MCPServerConfig::Stdio { env, .. } = &mut config {
                    *env = Some([("TOKEN".to_string(), "secret".to_string())].into());
                }
                config
            })
            .sdk_mcp_server(
                "inproc",
                sei_claude_agent_sdk::create_sdk_mcp_server("inproc", vec![]),
            )
            .settings(r#"{"model":"m"}"#)
            .sandbox({
                let mut sandbox_settings = SandboxSettings::default();
                sandbox_settings.enabled = Some(true);
                sandbox_settings
            })
            .plugin({
                let mut plugin = SDKPluginConfig::new("/plug");
                plugin.skip_mcp_discovery = Some(true);
                plugin
            })
    }

    // Settings and plugins default to argv (as in TS); opt them in.
    fn init_all(script: &std::path::Path) -> ClaudeAgentOptions {
        options(script)
            .settings_delivery(Delivery::Initialize)
            .plugin_delivery(Delivery::Initialize)
            .build()
    }

    // Every gated option with something to send; MCP servers keep their
    // default (`Auto`), the others are opted into `Auto`.
    fn auto_all(script: &std::path::Path) -> ClaudeAgentOptions {
        options(script)
            .settings_delivery(Delivery::Auto)
            .plugin_delivery(Delivery::Auto)
            .managed_settings(json!({"env": {"M": "1"}}))
            .managed_settings_delivery(Delivery::Auto)
            .disallowed_tools(vec!["Bash".into()])
            .disallowed_tools_delivery(Delivery::Auto)
            .add_dir("/extra")
            .additional_directories_delivery(Delivery::Auto)
            .build()
    }

    fn version_line(version: Option<(u64, u64, u64)>) -> String {
        version.map_or("unknown".into(), |(a, b, c)| {
            format!("{a}.{b}.{c} (Claude Code)")
        })
    }

    async fn run(
        options: ClaudeAgentOptions,
        dir: &std::path::Path,
    ) -> (Vec<String>, serde_json::Value) {
        query_messages("hi", Some(options)).await.expect("query");
        let argv = std::fs::read_to_string(dir.join("argv.txt")).unwrap();
        let init: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("init.json")).unwrap()).unwrap();
        (
            argv.lines().map(str::to_string).collect(),
            init["request"].clone(),
        )
    }

    /// The `can_use_tool` answer to an allow without `updated_input`, from a
    /// CLI that reports `version`.
    async fn allow_answer(version: &str) -> serde_json::Value {
        let (dir, script) = fake_cli_with_version(version);
        let body = std::fs::read_to_string(&script).unwrap().replace(
            "IFS= read -r _user\n",
            r#"IFS= read -r _user
printf '%s\n' '{"type":"control_request","request_id":"perm_1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"pwd"},"tool_use_id":"toolu_1"}}'
IFS= read -r answer
printf '%s\n' "$answer" > "$here/answer.json"
"#,
        );
        std::fs::write(&script, body).unwrap();
        let options = ClaudeAgentOptions::builder()
            .cli_path(script.to_string_lossy().to_string())
            .can_use_tool(|_, _, _| async { Ok(sei_claude_agent_sdk::PermissionResult::allow()) })
            .build();
        query_messages("hi", Some(options)).await.expect("query");
        let answer =
            serde_json::from_str(&std::fs::read_to_string(dir.join("answer.json")).unwrap())
                .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        answer
    }

    /// 2.1.206 requires `updatedInput` (an unknown CLI may too), so it gets
    /// the original input; 2.1.207 and newer run the original input when the
    /// key is left out, as TS leaves it out (DECISIONS Q17).
    #[tokio::test]
    async fn allow_omits_updated_input_from_cli_2_1_207() {
        for (version, filled) in [
            (Some((2, 1, 206)), true),
            (Some((2, 1, 207)), false),
            (Some((2, 1, 351)), false),
            (None, true),
        ] {
            let line = version_line(version);
            let answer = allow_answer(&line).await;
            let response = &answer["response"]["response"];
            assert_eq!(response["behavior"], "allow", "{line}: {answer}");
            assert_eq!(
                response.get("updatedInput"),
                filled.then(|| json!({"command": "pwd"})).as_ref(),
                "{line}: {answer}"
            );
        }
    }

    /// `Auto` sends each option in initialize from the first CLI verified to
    /// read it there, and on argv below that or on an unknown version
    /// (DECISIONS Q7). `mcp_servers_delivery` is `Auto` by default.
    #[tokio::test]
    async fn auto_uses_initialize_from_each_verified_cutoff() {
        // Initialize key, cutoff, and the argv flag used below it.
        let cutoffs = [
            ("plugins", (2, 1, 261), "--plugin-dir-no-mcp=/plug"),
            ("managedSettings", (2, 1, 323), "--managed-settings"),
            ("mcpServers", (2, 1, 326), "--mcp-config"),
            ("settings", (2, 1, 327), "--settings"),
            ("disallowedTools", (2, 1, 327), "--disallowedTools=Bash"),
            ("additionalDirectories", (2, 1, 336), "--add-dir=/extra"),
        ];
        for version in [
            None,
            Some((2, 1, 260)),
            Some((2, 1, 261)),
            Some((2, 1, 322)),
            Some((2, 1, 323)),
            Some((2, 1, 325)),
            Some((2, 1, 326)),
            Some((2, 1, 327)),
            Some((2, 1, 335)),
            Some((2, 1, 336)),
            Some((3, 0, 0)),
        ] {
            let line = version_line(version);
            let (dir, script) = fake_cli_with_version(&line);
            let (argv, request) = run(auto_all(&script), &dir).await;
            for (key, min, flag) in cutoffs {
                let initialize = version.is_some_and(|v| v >= min);
                assert_eq!(
                    request.get(key).is_some(),
                    initialize,
                    "{key} on {line}: {request}"
                );
                assert_eq!(
                    argv.iter().any(|a| a == flag),
                    !initialize,
                    "{flag} on {line}: {argv:?}"
                );
            }
            // An older or unknown CLI may not know the flag at all.
            assert_eq!(
                argv.iter().any(|a| a == "--await-initialize"),
                version.is_some_and(|v| v >= (2, 1, 261)),
                "{line}: {argv:?}"
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// TS `bR` adds `required_by_organization` plugins to initialize whatever
    /// `plugin_delivery` is; only a CLI known to read that key gets them there.
    #[tokio::test]
    async fn required_plugins_join_initialize_from_cli_2_1_326() {
        for (version, sent) in [
            (Some((2, 1, 325)), false),
            (Some((2, 1, 326)), true),
            (Some((2, 1, 351)), true),
            (None, false),
        ] {
            let line = version_line(version);
            let (dir, script) = fake_cli_with_version(&line);
            let options = ClaudeAgentOptions::builder()
                .cli_path(script.to_string_lossy().to_string())
                .plugin({
                    let mut plugin = SDKPluginConfig::new("/plug");
                    plugin.required_by_organization = Some(true);
                    plugin
                })
                .build();
            let (argv, request) = run(options, &dir).await;
            assert_eq!(
                request["plugins"],
                if sent {
                    json!([{"type": "local", "path": "/plug", "requiredByOrganization": true}])
                } else {
                    serde_json::Value::Null
                },
                "{line}: {request}"
            );
            assert_eq!(
                argv.iter().any(|a| a == "--await-initialize"),
                sent,
                "{line}: {argv:?}"
            );
            assert!(argv.iter().any(|a| a == "--plugin-dir=/plug"), "{argv:?}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// TS `vU`: settings and plugins default to argv.
    #[tokio::test]
    async fn settings_and_plugins_default_to_argv() {
        let (dir, script) = fake_cli_with_version("2.1.351 (Claude Code)");
        let (argv, request) = run(options(&script).build(), &dir).await;
        assert!(argv.iter().any(|a| a == "--settings"));
        assert!(argv.iter().any(|a| a == "--plugin-dir-no-mcp=/plug"));
        assert!(request.get("settings").is_none());
        assert!(request.get("plugins").is_none());
        assert_eq!(
            request["mcpServers"],
            json!({"ext": {"type": "stdio", "command": "srv", "env": {"TOKEN": "secret"}}})
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An explicit `Initialize` on a CLI known to be too old fails before
    /// spawn and names the option and the cutoff.
    #[tokio::test]
    async fn unsupported_explicit_initialize_fails_before_spawn() {
        type Opt = fn(ClaudeAgentOptionsBuilder) -> ClaudeAgentOptionsBuilder;
        let cases: [(Opt, &str, &str); 2] = [
            (
                |b| b.settings_delivery(Delivery::Initialize),
                "2.1.326",
                "settings_delivery = Delivery::Initialize needs Claude Code 2.1.327 or newer",
            ),
            (
                |b| {
                    b.add_dir("/extra")
                        .additional_directories_delivery(Delivery::Initialize)
                },
                "2.1.335",
                "additional_directories_delivery = Delivery::Initialize needs Claude Code 2.1.336 or newer",
            ),
        ];
        for (opt, version, message) in cases {
            let (dir, script) = fake_cli_with_version(&format!("{version} (Claude Code)"));
            let err = query_messages("hi", Some(opt(options(&script)).build()))
                .await
                .expect_err("too old for initialize");
            assert!(err.to_string().contains(message), "{err}");
            assert!(!dir.join("argv.txt").exists(), "spawned anyway");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[tokio::test]
    async fn initialize_delivery_moves_every_field_off_argv() {
        let (dir, script) = fake_cli_with_version("2.1.351 (Claude Code)");
        let (argv, request) = run(init_all(&script), &dir).await;
        assert!(argv.iter().any(|a| a == "--await-initialize"), "{argv:?}");
        assert!(argv.iter().any(|a| a == "--initialize-fields=settings"));
        for gone in ["--mcp-config", "--settings", "--plugin-dir"] {
            assert!(
                !argv.iter().any(|a| a.starts_with(gone)),
                "{gone} in {argv:?}"
            );
        }
        assert!(!argv.iter().any(|a| a.contains("secret")));
        assert_eq!(request["sdkMcpServers"], json!(["inproc"]));
        assert_eq!(
            request["settings"],
            json!({"model": "m", "sandbox": {"enabled": true, "failIfUnavailable": true}})
        );
        assert_eq!(
            request["plugins"],
            json!([{"type": "local", "path": "/plug", "skipMcpDiscovery": true}])
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn argv_delivery_keeps_in_process_servers_in_initialize() {
        let (dir, script) = fake_cli_with_version("2.1.351 (Claude Code)");
        let (argv, request) = run(
            options(&script)
                .mcp_servers_delivery(Delivery::Argv)
                .build(),
            &dir,
        )
        .await;
        assert!(!argv.iter().any(|a| a == "--await-initialize"), "{argv:?}");
        assert!(request.get("mcpServers").is_none());
        // As TS: in-process servers are named in initialize even when the
        // other servers go on argv, and never appear in `--mcp-config`.
        assert_eq!(request["sdkMcpServers"], json!(["inproc"]));
        let mcp_config = argv
            .iter()
            .skip_while(|a| *a != "--mcp-config")
            .nth(1)
            .expect("--mcp-config value");
        let config: serde_json::Value = serde_json::from_str(mcp_config).unwrap();
        assert_eq!(config["mcpServers"]["ext"]["command"], "srv");
        assert!(config["mcpServers"].get("inproc").is_none(), "{config}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// TS `captureSdkMcpServerManifests`: the first initialize carries each
    /// in-process server's own handshake; one whose `tools/list` fails (no
    /// tools registered) is left to the CLI.
    #[tokio::test]
    async fn first_initialize_carries_in_process_server_manifests() {
        use sei_claude_agent_sdk::{async_tool, create_sdk_mcp_server};
        let (dir, script) = fake_cli_with_version("2.1.351 (Claude Code)");
        let echo = async_tool("echo", "echoes", json!({"type": "object"}), |_| async {
            sei_claude_agent_sdk::SdkMcpToolResult::text("ok")
        });
        let options = ClaudeAgentOptions::builder()
            .cli_path(script.to_string_lossy().to_string())
            .sdk_mcp_server("tools", create_sdk_mcp_server("tools", vec![echo]))
            .sdk_mcp_server("bare", create_sdk_mcp_server("bare", vec![]))
            .build();
        let (_, request) = run(options, &dir).await;
        let manifests = request["sdkMcpServerManifests"]
            .as_object()
            .expect("manifests");
        assert_eq!(manifests.keys().collect::<Vec<_>>(), ["tools"]);
        let tools = &manifests["tools"];
        assert_eq!(tools["initializeResult"]["serverInfo"]["name"], "tools");
        assert_eq!(tools["toolsListResult"]["tools"][0]["name"], "echo");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// TS `spawnLocalProcess`: `hostSpawn` spawns the CLI,
    /// `onProcessSpawned` gets its pid and `onProcessExit` its exit code.
    #[tokio::test]
    async fn process_callbacks_see_the_spawn_and_the_exit() {
        use std::sync::{Arc, Mutex};
        let (dir, script) = fake_cli_with_version("2.1.351 (Claude Code)");
        let seen = Arc::new(Mutex::new((None, None, None)));
        let (spawned, pid, exit) = (Arc::clone(&seen), Arc::clone(&seen), Arc::clone(&seen));
        let options = ClaudeAgentOptions::builder()
            .cli_path(script.to_string_lossy().to_string())
            .host_spawn(move |command| {
                let child = command.spawn()?;
                spawned.lock().unwrap().0 = child.id();
                Ok(child)
            })
            .on_process_spawned(move |id, _| pid.lock().unwrap().1 = Some(id))
            .on_process_exit(move |code| exit.lock().unwrap().2 = Some(code))
            .build();
        query_messages("hi", Some(options)).await.expect("query");
        // The exit is reaped after the stream ends.
        for _ in 0..100 {
            if seen.lock().unwrap().2.is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let (spawned, pid, exit) = *seen.lock().unwrap();
        assert!(spawned.is_some());
        assert_eq!(pid, spawned);
        assert_eq!(exit, Some(Some(0)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
