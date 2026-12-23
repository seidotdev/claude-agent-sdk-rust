use async_trait::async_trait;
use sei_claude_agent_sdk::internal::control::{
    control_request_payload, control_request_response, initialize_request,
    send_control_request_with_callbacks, ControlCallbacks,
};
use sei_claude_agent_sdk::internal::transport::Transport;
use sei_claude_agent_sdk::mcp::{MCPContent, MCPTool, SimpleMCPServer};
use sei_claude_agent_sdk::{
    AgentDefinition, ElicitationAction, ElicitationResult, HookCallback, HookMatcher,
    PermissionDecisionClassification, PermissionMode, PermissionResult, Result, SettingSource,
    SkillsConfig, SystemPromptPreset, UserDialogResult, WorkspaceTrust,
};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct MockState {
    writes: Vec<Vec<u8>>,
    reads: VecDeque<Vec<u8>>,
    auto_success_response: Option<serde_json::Value>,
    auto_success_sent: bool,
}

#[derive(Clone, Default)]
struct MockTransport {
    state: Arc<Mutex<MockState>>,
}

impl MockTransport {
    fn with_reads(reads: Vec<serde_json::Value>) -> Self {
        Self {
            state: Arc::new(Mutex::new(MockState {
                writes: Vec::new(),
                reads: reads
                    .into_iter()
                    .map(|value| serde_json::to_vec(&value).unwrap())
                    .collect(),
                auto_success_response: Some(serde_json::json!({})),
                auto_success_sent: false,
            })),
        }
    }
}

#[async_trait]
impl Transport for MockTransport {
    async fn connect(&mut self) -> Result<()> {
        Ok(())
    }

    async fn write(&mut self, data: &[u8]) -> Result<()> {
        self.state.lock().unwrap().writes.push(data.to_vec());
        Ok(())
    }

    async fn close_input(&mut self) -> Result<()> {
        Ok(())
    }

    async fn read(&mut self) -> Result<Option<Vec<u8>>> {
        let mut state = self.state.lock().unwrap();
        if let Some(read) = state.reads.pop_front() {
            return Ok(Some(read));
        }
        if !state.auto_success_sent && !state.writes.is_empty() {
            if let Some(response) = state.auto_success_response.take() {
                let first_write: serde_json::Value = serde_json::from_slice(&state.writes[0])?;
                let request_id = first_write["request_id"].as_str().unwrap_or("");
                state.auto_success_sent = true;
                return Ok(Some(serde_json::to_vec(&serde_json::json!({
                    "type": "control_response",
                    "response": {
                        "subtype": "success",
                        "request_id": request_id,
                        "response": response
                    }
                }))?));
            }
        }
        Ok(None)
    }

    async fn close(&mut self) -> Result<()> {
        Ok(())
    }
}

#[test]
fn builds_control_request_payload() {
    let payload = control_request_payload(
        "req_1",
        serde_json::json!({"subtype": "set_model", "model": "sonnet"}),
    );

    assert_eq!(payload["type"], "control_request");
    assert_eq!(payload["request_id"], "req_1");
    assert_eq!(payload["request"]["subtype"], "set_model");
}

#[test]
fn initialize_request_includes_agents_dynamic_prompt_and_skill_filter() {
    let options = sei_claude_agent_sdk::ClaudeAgentOptions::builder()
        .system_prompt_preset(SystemPromptPreset::claude_code().with_exclude_dynamic_sections(true))
        .skills(Vec::new())
        .agent("reviewer", {
            let mut agent_definition = AgentDefinition::default();
            agent_definition.description = "Review code".to_string();
            agent_definition.prompt = "Be precise".to_string();
            agent_definition.tools = Some(vec!["Read".to_string()]);
            agent_definition.disallowed_tools = Some(vec!["Bash".to_string()]);
            agent_definition.model = Some("sonnet".to_string());
            agent_definition.skills = Some(vec!["rust".to_string()]);
            agent_definition.memory = Some(SettingSource::Project);
            agent_definition.mcp_servers =
                Some(vec![serde_json::Value::String("github".to_string())]);
            agent_definition.initial_prompt = Some("Start".to_string());
            agent_definition.max_turns = Some(3);
            agent_definition.background = Some(false);
            agent_definition.effort = Some(sei_claude_agent_sdk::EffortLevel::High.into());
            agent_definition.permission_mode = Some(PermissionMode::Plan);
            agent_definition
        })
        .build();
    let callbacks = ControlCallbacks::from_options(&options);
    let request = initialize_request(&callbacks);

    assert_eq!(request["subtype"], "initialize");
    assert_eq!(request["hooks"], serde_json::Value::Null);
    assert_eq!(request["excludeDynamicSections"], true);
    assert_eq!(request["skills"], serde_json::json!([]));
    assert_eq!(request["agents"]["reviewer"]["description"], "Review code");
    assert_eq!(request["agents"]["reviewer"]["disallowedTools"][0], "Bash");
    assert_eq!(request["agents"]["reviewer"]["mcpServers"][0], "github");
    assert_eq!(request["agents"]["reviewer"]["permissionMode"], "plan");

    let mut all_skills_options = sei_claude_agent_sdk::ClaudeAgentOptions::default();
    all_skills_options.skills = Some(SkillsConfig::All);
    let all_skills_request =
        initialize_request(&ControlCallbacks::from_options(&all_skills_options));
    assert!(all_skills_request.get("skills").is_none());
}

#[tokio::test]
async fn control_request_returns_matching_success_response() {
    let mut transport = MockTransport::with_reads(vec![serde_json::json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": "req_wrong",
            "response": {"ignored": true}
        }
    })]);
    transport.state.lock().unwrap().auto_success_response = Some(serde_json::json!({"ok": true}));

    let result = send_control_request_with_callbacks(
        &mut transport,
        serde_json::json!({"subtype": "get_context_usage"}),
        &ControlCallbacks::default(),
    )
    .await
    .unwrap();

    assert_eq!(result.get("ok").and_then(|v| v.as_bool()), Some(true));
}

#[tokio::test]
async fn unsupported_inbound_control_request_gets_error_response() {
    let mut transport = MockTransport::with_reads(vec![serde_json::json!({
        "type": "control_request",
        "request_id": "incoming_1",
        "request": {"subtype": "hook_callback"}
    })]);

    let _ = send_control_request_with_callbacks(
        &mut transport,
        serde_json::json!({"subtype": "initialize"}),
        &ControlCallbacks::default(),
    )
    .await
    .unwrap();

    let response: serde_json::Value =
        serde_json::from_slice(&transport.state.lock().unwrap().writes[1]).unwrap();
    assert_eq!(response["type"], "control_response");
    assert_eq!(response["response"]["subtype"], "error");
    assert_eq!(response["response"]["request_id"], "incoming_1");
}

#[tokio::test]
async fn can_use_tool_control_request_can_allow() {
    let callback =
        sei_claude_agent_sdk::CanUseToolCallback::new(|tool_name, input, context| async move {
            assert_eq!(tool_name, "Bash");
            assert_eq!(input.get("command").and_then(|v| v.as_str()), Some("pwd"));
            assert_eq!(context.tool_use_id.as_deref(), Some("toolu_1"));
            assert_eq!(context.request_id, "permission_1");
            assert_eq!(context.mcp_server.as_ref().unwrap().source, "sdk");
            assert_eq!(context.default_to_no, Some(true));
            assert!(context.auto_mode_unchecked);
            assert_eq!(context.suppress_always_allow_rule, Some(false));
            let rule = context.matched_ask_rule.unwrap();
            assert_eq!(
                (rule.source.as_str(), rule.tool_name.as_str()),
                ("userSettings", "Bash")
            );
            assert!(!context.signal.is_aborted());
            Ok(PermissionResult::allow())
        });
    // Old or unknown CLIs need `updatedInput`; 2.1.207+ runs the original
    // input when it is left out, as TS leaves it out.
    for (allow_without_updated_input, sent) in [(false, Some("pwd")), (true, None)] {
        let mut callbacks = ControlCallbacks::default();
        callbacks.can_use_tool = Some(callback.clone());
        callbacks.allow_without_updated_input = allow_without_updated_input;
        let mut transport = MockTransport::with_reads(vec![serde_json::json!({
            "type": "control_request",
            "request_id": "permission_1",
            "request": {
                "subtype": "can_use_tool",
                "tool_name": "Bash",
                "input": {"command": "pwd"},
                "permission_suggestions": null,
                "blocked_path": null,
                "tool_use_id": "toolu_1",
                "mcp_server": {"name": "srv", "source": "sdk"},
                "default_to_no": true,
                "auto_mode_unchecked": true,
                "suppress_always_allow_rule": false,
                "matched_ask_rule": {"source": "userSettings", "tool_name": "Bash"}
            }
        })]);

        let _ = send_control_request_with_callbacks(
            &mut transport,
            serde_json::json!({"subtype": "initialize"}),
            &callbacks,
        )
        .await
        .unwrap();

        let response: serde_json::Value =
            serde_json::from_slice(&transport.state.lock().unwrap().writes[1]).unwrap();
        assert_eq!(response["response"]["subtype"], "success");
        // TS answers `{...result, toolUseID: request.tool_use_id}`.
        assert_eq!(response["response"]["response"]["toolUseID"], "toolu_1");
        assert_eq!(response["response"]["request_id"], "permission_1");
        assert_eq!(response["response"]["response"]["behavior"], "allow");
        assert_eq!(
            response["response"]["response"]
                .get("updatedInput")
                .map(|input| input["command"].as_str().unwrap()),
            sent
        );
    }
}

/// The context `can_use_tool` gets for `request`.
async fn permission_context(
    request: serde_json::Value,
) -> sei_claude_agent_sdk::ToolPermissionContext {
    let seen = Arc::new(Mutex::new(None));
    let seen_in = seen.clone();
    let mut callbacks = ControlCallbacks::default();
    callbacks.can_use_tool = Some(sei_claude_agent_sdk::CanUseToolCallback::new(
        move |_, _, context| {
            *seen_in.lock().unwrap() = Some(context);
            async { Ok(PermissionResult::allow()) }
        },
    ));
    let frame = serde_json::json!({"request_id": "permission_1", "request": request});
    control_request_response(&callbacks, &frame, Default::default()).await;
    let context = seen.lock().unwrap().take();
    context.unwrap()
}

#[tokio::test]
async fn can_use_tool_context_has_the_fields_ts_passes_at_runtime() {
    let typed = permission_context(serde_json::json!({
        "subtype": "can_use_tool", "tool_name": "Bash", "input": {},
        "decision_reason_type": "rule", "decision_reason_code": "c1",
        "server_policy_ask_only": true, "plan_floor_ask_only": false,
        "checked_call_ask_only": true, "ask_only_false_cause": "why",
        "turn_in_own_words": true, "non_blocking": true, "managed_rules_only": true,
        "no_sandbox": true, "protected_file": "/etc/x", "command_reason": "cr",
        "link_outside": {"path": "/a", "landing": "/b", "kind": "symlink"},
        "ask_rule_source": "userSettings", "tool_warning": "careful", "plugin": "p@m",
        "requires_user_interaction": false, "server_prompt": "sp",
        "prompt_question": "Run it?", "prompt_detail": "",
        "computer_folder": {"path": "/w", "computer_name": "mac", "other": 1}
    }))
    .await;
    assert_eq!(typed.decision_reason_type.as_deref(), Some("rule"));
    assert_eq!(typed.decision_reason_code.as_deref(), Some("c1"));
    assert_eq!(typed.server_policy_ask_only, Some(true));
    assert_eq!(typed.plan_floor_ask_only, Some(false));
    assert_eq!(typed.checked_call_ask_only, Some(true));
    assert_eq!(typed.ask_only_false_cause.as_deref(), Some("why"));
    assert!(typed.turn_in_own_words && typed.non_blocking);
    assert!(typed.managed_rules_only && typed.no_sandbox);
    assert_eq!(typed.protected_file.as_deref(), Some("/etc/x"));
    assert_eq!(typed.command_reason.as_deref(), Some("cr"));
    // TS passes `link_outside` whole, `computer_folder` as its two keys.
    assert_eq!(
        serde_json::to_value(typed.link_outside.unwrap()).unwrap(),
        serde_json::json!({"path": "/a", "landing": "/b", "kind": "symlink"})
    );
    assert_eq!(typed.ask_rule_source.as_deref(), Some("userSettings"));
    assert_eq!(typed.tool_warning.as_deref(), Some("careful"));
    assert_eq!(typed.plugin.as_deref(), Some("p@m"));
    assert_eq!(typed.requires_user_interaction, Some(false));
    assert_eq!(typed.server_prompt.as_deref(), Some("sp"));
    assert_eq!(typed.prompt_question.as_deref(), Some("Run it?"));
    assert_eq!(typed.prompt_detail.as_deref(), Some(""));
    assert_eq!(
        serde_json::to_value(typed.computer_folder.unwrap()).unwrap(),
        serde_json::json!({"path": "/w", "computer_name": "mac"})
    );

    // Each value fails TS's type check, so each field stays unset. TS still
    // calls back with a non-string `tool_name`.
    let untyped = permission_context(serde_json::json!({
        "subtype": "can_use_tool", "tool_name": 5, "input": {}, "title": 7,
        "decision_reason_type": 1, "decision_reason_code": null,
        "server_policy_ask_only": "true", "plan_floor_ask_only": 0,
        "checked_call_ask_only": null, "ask_only_false_cause": false,
        "turn_in_own_words": true, "non_blocking": "true", "managed_rules_only": 1,
        "no_sandbox": false, "protected_file": ["/etc/x"], "command_reason": {},
        "link_outside": {"path": "/a"}, "ask_rule_source": 2, "tool_warning": true,
        "plugin": null, "requires_user_interaction": "no", "server_prompt": 0,
        "prompt_question": ["q"], "prompt_detail": null,
        "computer_folder": {"path": "/w", "computer_name": 1}
    }))
    .await;
    assert_eq!(untyped.decision_reason_type, None);
    assert_eq!(untyped.decision_reason_code, None);
    assert_eq!(untyped.server_policy_ask_only, None);
    assert_eq!(untyped.plan_floor_ask_only, None);
    assert_eq!(untyped.checked_call_ask_only, None);
    assert_eq!(untyped.ask_only_false_cause, None);
    // `turn_in_own_words` needs `server_policy_ask_only: true` too.
    assert!(!untyped.turn_in_own_words && !untyped.non_blocking);
    assert!(!untyped.managed_rules_only && !untyped.no_sandbox);
    assert_eq!(untyped.protected_file, None);
    assert_eq!(untyped.command_reason, None);
    assert_eq!(untyped.link_outside, None);
    assert_eq!(untyped.ask_rule_source, None);
    assert_eq!(untyped.tool_warning, None);
    assert_eq!(untyped.plugin, None);
    assert_eq!(untyped.requires_user_interaction, None);
    assert_eq!(untyped.server_prompt, None);
    assert_eq!(untyped.prompt_question, None);
    assert_eq!(untyped.prompt_detail, None);
    assert_eq!(untyped.computer_folder, None);
    // A public field TS passes as it comes is in `request` as sent.
    assert_eq!(untyped.title, None);
    assert_eq!(untyped.request["title"], 7);
    assert_eq!(untyped.request["tool_name"], 5);
}

#[tokio::test]
async fn can_use_tool_control_request_can_deny() {
    let callback = sei_claude_agent_sdk::CanUseToolCallback::new(|_, _, _| async move {
        let mut result = PermissionResult::deny("no");
        if let PermissionResult::Deny {
            interrupt,
            decision_classification,
            ..
        } = &mut result
        {
            *interrupt = true;
            *decision_classification = Some(PermissionDecisionClassification::UserReject);
        }
        Ok(result)
    });
    let mut callbacks = ControlCallbacks::default();
    callbacks.can_use_tool = Some(callback);
    let mut transport = MockTransport::with_reads(vec![serde_json::json!({
        "type": "control_request",
        "request_id": "permission_1",
        "request": {
            "subtype": "can_use_tool",
            "tool_name": "Bash",
            "input": {},
            "permission_suggestions": null,
            "blocked_path": null,
            "tool_use_id": "toolu_1"
        }
    })]);

    let _ = send_control_request_with_callbacks(
        &mut transport,
        serde_json::json!({"subtype": "initialize"}),
        &callbacks,
    )
    .await
    .unwrap();

    let response: serde_json::Value =
        serde_json::from_slice(&transport.state.lock().unwrap().writes[1]).unwrap();
    assert_eq!(response["response"]["response"]["behavior"], "deny");
    assert_eq!(response["response"]["response"]["message"], "no");
    assert_eq!(response["response"]["response"]["interrupt"], true);
    assert_eq!(
        response["response"]["response"]["decisionClassification"],
        "user_reject"
    );
}

#[tokio::test]
async fn can_use_tool_no_response_writes_nothing() {
    let callback = sei_claude_agent_sdk::CanUseToolCallback::new(|_, _, _| async move {
        Ok(PermissionResult::NoResponse)
    });
    let mut callbacks = ControlCallbacks::default();
    callbacks.can_use_tool = Some(callback);
    let mut transport = MockTransport::with_reads(vec![serde_json::json!({
        "type": "control_request",
        "request_id": "permission_1",
        "request": {"subtype": "can_use_tool", "tool_name": "Bash", "input": {}}
    })]);
    let _ = send_control_request_with_callbacks(
        &mut transport,
        serde_json::json!({"subtype": "initialize"}),
        &callbacks,
    )
    .await
    .unwrap();
    // Only the initialize request was written.
    assert_eq!(transport.state.lock().unwrap().writes.len(), 1);
}

#[tokio::test]
async fn sdk_mcp_control_request_answers_tools_list() {
    let mut server = SimpleMCPServer::new("greeter");
    server.register_tool(
        MCPTool::new(
            "greet",
            "Greet someone",
            serde_json::json!({"type": "object"}),
        ),
        |_| Ok(vec![MCPContent::text("hi")]),
    );
    let mut callbacks = ControlCallbacks::default();
    callbacks.sdk_mcp_servers = Arc::new(std::sync::RwLock::new(HashMap::from([(
        "greeter".to_string(),
        Arc::new(server),
    )])));
    let mut transport = MockTransport::with_reads(vec![serde_json::json!({
        "type": "control_request",
        "request_id": "mcp_1",
        "request": {
            "subtype": "mcp_message",
            "server_name": "greeter",
            "message": {"jsonrpc": "2.0", "id": 1, "method": "tools/list"}
        }
    })]);

    let _ = send_control_request_with_callbacks(
        &mut transport,
        serde_json::json!({"subtype": "initialize"}),
        &callbacks,
    )
    .await
    .unwrap();

    let response: serde_json::Value =
        serde_json::from_slice(&transport.state.lock().unwrap().writes[1]).unwrap();
    assert_eq!(
        response["response"]["response"]["mcp_response"]["result"]["tools"][0]["name"],
        "greet"
    );
}

#[tokio::test]
async fn hook_callback_request_invokes_registered_callback() {
    let options = sei_claude_agent_sdk::ClaudeAgentOptions::builder()
        .hook(
            "PreToolUse",
            HookMatcher::new(HookCallback::new(|input, tool_use_id, _| async move {
                assert_eq!(input["tool_name"], "Bash");
                assert_eq!(tool_use_id.as_deref(), Some("toolu_1"));
                Ok(serde_json::json!({
                    "continue": true,
                    "hookSpecificOutput": {
                        "hookEventName": "PreToolUse",
                        "permissionDecision": "allow"
                    }
                }))
            }))
            .matcher("Bash")
            .timeout(5.0),
        )
        .build();
    let callbacks = ControlCallbacks::from_options(&options);
    let hooks_config = callbacks.hooks_config.clone().unwrap();
    let callback_id = hooks_config["PreToolUse"][0]["hookCallbackIds"][0]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(hooks_config["PreToolUse"][0]["matcher"], "Bash");
    assert_eq!(hooks_config["PreToolUse"][0]["timeout"], 5.0);

    let mut transport = MockTransport::with_reads(vec![serde_json::json!({
        "type": "control_request",
        "request_id": "hook_1",
        "request": {
            "subtype": "hook_callback",
            "callback_id": callback_id,
            "input": {"tool_name": "Bash"},
            "tool_use_id": "toolu_1"
        }
    })]);

    let _ = send_control_request_with_callbacks(
        &mut transport,
        serde_json::json!({"subtype": "initialize"}),
        &callbacks,
    )
    .await
    .unwrap();

    let response: serde_json::Value =
        serde_json::from_slice(&transport.state.lock().unwrap().writes[1]).unwrap();
    assert_eq!(response["response"]["subtype"], "success");
    assert_eq!(response["response"]["request_id"], "hook_1");
    assert_eq!(response["response"]["response"]["continue"], true);
    assert_eq!(
        response["response"]["response"]["hookSpecificOutput"]["permissionDecision"],
        "allow"
    );
}

#[test]
fn initialize_request_sends_snapshot_forward_subagent_text_and_on_failure() {
    let options = sei_claude_agent_sdk::ClaudeAgentOptions::builder()
        .system_prompt_preset(
            SystemPromptPreset::claude_code()
                .with_exclude_dynamic_sections(false)
                .with_snapshot(true),
        )
        .forward_subagent_text(true)
        .hook(
            "PreToolUse",
            HookMatcher::new(HookCallback::new(|_, _, _| async {
                Ok(serde_json::json!({}))
            }))
            .matcher("Bash")
            .timeout(5.0)
            .on_failure("block"),
        )
        .build();
    let callbacks = ControlCallbacks::from_options(&options);
    assert!(callbacks.hooks_block_on_failure);
    let request = initialize_request(&callbacks);
    // Key order: subtype, hooks, agents?, excludeDynamicSections?,
    // systemPromptSnapshot?, skills?, forwardSubagentText?.
    assert_eq!(
        serde_json::to_string(&request).unwrap(),
        r#"{"subtype":"initialize","hooks":{"PreToolUse":[{"matcher":"Bash","hookCallbackIds":["hook_0"],"timeout":5.0,"onFailure":"block"}]},"excludeDynamicSections":false,"systemPromptSnapshot":true,"forwardSubagentText":true}"#
    );

    let custom = sei_claude_agent_sdk::ClaudeAgentOptions::builder()
        .system_prompt_custom(
            sei_claude_agent_sdk::SystemPromptCustom::new("Be brief").with_snapshot(false),
        )
        .build();
    let request = initialize_request(&ControlCallbacks::from_options(&custom));
    assert_eq!(request["systemPromptSnapshot"], false);
    assert!(request.get("excludeDynamicSections").is_none());
    assert!(request.get("forwardSubagentText").is_none());
}

#[test]
fn initialize_request_skips_events_without_matchers() {
    let mut hooks = sei_claude_agent_sdk::HookMap::new();
    hooks.insert("PreToolUse".to_string(), Vec::new());
    let options = sei_claude_agent_sdk::ClaudeAgentOptions::builder()
        .hooks(hooks.clone())
        .build();
    let request = initialize_request(&ControlCallbacks::from_options(&options));
    assert_eq!(request["hooks"], serde_json::json!({}));
    let request = initialize_request(&ControlCallbacks::default());
    assert!(request.get("hooks").is_none());

    hooks.insert(
        "Stop".to_string(),
        vec![HookMatcher::new(HookCallback::new(|_, _, _| async {
            Ok(serde_json::json!({}))
        }))],
    );
    let options = sei_claude_agent_sdk::ClaudeAgentOptions::builder()
        .hooks(hooks)
        .build();
    let request = initialize_request(&ControlCallbacks::from_options(&options));
    assert_eq!(
        request["hooks"],
        serde_json::json!({"Stop": [{"hookCallbackIds": ["hook_0"]}]})
    );
}

#[tokio::test]
async fn can_use_tool_suggestions_echo_back_unchanged() {
    let callback = sei_claude_agent_sdk::CanUseToolCallback::new(|_, _, context| async move {
        let mut result = PermissionResult::allow();
        if let PermissionResult::Allow {
            updated_permissions,
            ..
        } = &mut result
        {
            *updated_permissions = context.suggestions;
        }
        Ok(result)
    });
    let mut callbacks = ControlCallbacks::default();
    callbacks.can_use_tool = Some(callback);
    // TS passes `permission_suggestions` as sent, malformed entries included.
    let suggestions = serde_json::json!([
        {"type": "addRules", "rules": [{"toolName": "Bash"}], "behavior": "allow"},
        {"behavior": "allow"},
        {"type": 5, "mode": null},
        "addRules"
    ]);
    for (sent, echoed) in [
        (Some(suggestions.clone()), Some(suggestions)),
        (Some(serde_json::Value::Null), Some(serde_json::Value::Null)),
        (None, None),
    ] {
        let mut request = serde_json::json!({
            "subtype": "can_use_tool", "tool_name": "Bash", "input": {"command": "ls"}
        });
        if let Some(sent) = sent {
            request["permission_suggestions"] = sent;
        }
        let mut transport = MockTransport::with_reads(vec![serde_json::json!({
            "type": "control_request", "request_id": "permission_1", "request": request
        })]);
        let _ = send_control_request_with_callbacks(
            &mut transport,
            serde_json::json!({"subtype": "initialize"}),
            &callbacks,
        )
        .await
        .unwrap();
        let response: serde_json::Value =
            serde_json::from_slice(&transport.state.lock().unwrap().writes[1]).unwrap();
        assert_eq!(
            response["response"]["response"].get("updatedPermissions"),
            echoed.as_ref()
        );
    }
}

#[tokio::test]
async fn mcp_message_without_server_name_is_a_control_error() {
    let mut transport = MockTransport::with_reads(vec![serde_json::json!({
        "type": "control_request",
        "request_id": "mcp_1",
        "request": {"subtype": "mcp_message", "message": {"jsonrpc": "2.0", "id": 1, "method": "tools/list"}}
    })]);
    let _ = send_control_request_with_callbacks(
        &mut transport,
        serde_json::json!({"subtype": "initialize"}),
        &ControlCallbacks::default(),
    )
    .await
    .unwrap();
    let response: serde_json::Value =
        serde_json::from_slice(&transport.state.lock().unwrap().writes[1]).unwrap();
    assert_eq!(response["response"]["subtype"], "error");
    assert_eq!(
        response["response"]["error"],
        "SDK MCP server not found: undefined"
    );
}

#[test]
fn initialize_request_carries_initialize_only_options() {
    use sei_claude_agent_sdk::{SystemPrompt, SYSTEM_PROMPT_DYNAMIC_BOUNDARY};

    let mut output_format = serde_json::Map::new();
    output_format.insert("type".into(), serde_json::json!("json_schema"));
    output_format.insert("schema".into(), serde_json::json!({"type": "object"}));
    let blocks = vec![
        "static".to_string(),
        SYSTEM_PROMPT_DYNAMIC_BOUNDARY.to_string(),
        "dynamic".to_string(),
    ];
    let options = sei_claude_agent_sdk::ClaudeAgentOptions::builder()
        .title("Release bot")
        .plan_mode_instructions("Plan in three steps.")
        .tool_alias("Bash", "mcp__workspace__bash")
        .prompt_suggestions(true)
        .agent_progress_summaries(true)
        .per_task_stop_affordance(true)
        .ask_when_auto_mode_cannot_check(true)
        .output_format(output_format)
        .system_prompt_config(SystemPrompt::Blocks(blocks.clone()))
        // Read by TS at runtime, not declared in sdk.d.ts.
        .append_subagent_system_prompt("Be brief.")
        .code_running_mcp_tools("workspace", vec!["bash".into()])
        .web_search_isolation_exempt_mcp_servers(vec!["docs".into()])
        .rapid_followup_preempt(true)
        .forward_nested_subagent_tool_calls(true)
        .offers_bypass_switch_back(true)
        .keeps_bypass_held(true)
        .workspace_trust({
            let mut workspace_trust = WorkspaceTrust::default();
            workspace_trust.accepted = true;
            workspace_trust.directory = Some("C:\\work".into());
            workspace_trust
        })
        .env_var("CLAUDE_CODE_ENTRYPOINT", "claude-desktop-3p")
        .env_var("CLAUDE_AGENT_SDK_VERSION", "9.9.9")
        .build();
    let request = initialize_request(&ControlCallbacks::from_options(&options));

    assert_eq!(request["appendSubagentSystemPrompt"], "Be brief.");
    assert_eq!(
        request["codeRunningMcpTools"],
        serde_json::json!({"workspace": ["bash"]})
    );
    assert_eq!(
        request["webSearchIsolationExemptMcpServers"],
        serde_json::json!(["docs"])
    );
    assert_eq!(
        request["workspaceTrust"],
        serde_json::json!({"accepted": true, "directory": "C:\\work"})
    );
    assert_eq!(request["agentSdkVersion"], "9.9.9");
    assert_eq!(request["title"], "Release bot");
    assert_eq!(request["planModeInstructions"], "Plan in three steps.");
    assert_eq!(
        request["toolAliases"],
        serde_json::json!({"Bash": "mcp__workspace__bash"})
    );
    // TS passes these flags through: unset leaves the key out, `false` is
    // sent as `false`.
    const FLAGS: [&str; 9] = [
        "promptSuggestions",
        "agentProgressSummaries",
        "perTaskStopAffordance",
        "askWhenAutoModeCannotCheck",
        "rapidFollowupPreempt",
        "forwardNestedSubagentToolCalls",
        "offersBypassSwitchBack",
        "keepsBypassHeld",
        "forwardSubagentText",
    ];
    for key in &FLAGS[..8] {
        assert_eq!(request[key], true, "{key}");
    }
    assert_eq!(request["jsonSchema"], serde_json::json!({"type": "object"}));
    assert_eq!(request["systemPrompt"], serde_json::json!(blocks));

    // Defaults add none of these keys.
    let request = initialize_request(&ControlCallbacks::from_options(
        &sei_claude_agent_sdk::ClaudeAgentOptions::default(),
    ));
    for key in [
        "title",
        "toolAliases",
        "jsonSchema",
        "mcpServers",
        "sdkMcpServers",
        "settings",
        "plugins",
        "appendSubagentSystemPrompt",
        "codeRunningMcpTools",
        "workspaceTrust",
    ]
    .iter()
    .chain(&FLAGS)
    {
        assert!(request.get(key).is_none(), "{key}");
    }
    let off = sei_claude_agent_sdk::ClaudeAgentOptions::builder()
        .prompt_suggestions(false)
        .agent_progress_summaries(false)
        .per_task_stop_affordance(false)
        .ask_when_auto_mode_cannot_check(false)
        .rapid_followup_preempt(false)
        .forward_nested_subagent_tool_calls(false)
        .offers_bypass_switch_back(false)
        .keeps_bypass_held(false)
        .forward_subagent_text(false)
        .build();
    let request = initialize_request(&ControlCallbacks::from_options(&off));
    for key in FLAGS {
        assert_eq!(request[key], false, "{key}");
    }
    // No system prompt is sent as `[""]`, as TS `vU` does.
    assert_eq!(request["systemPrompt"], serde_json::json!([""]));

    // TS `xie`: accepted trust needs an absolute directory; TS `vU`: the
    // version goes only to Claude Desktop (any `claude-desktop*` entry).
    let trust = |accepted: bool, directory: &str, entry: &str| {
        let options = sei_claude_agent_sdk::ClaudeAgentOptions::builder()
            .workspace_trust({
                let mut workspace_trust = WorkspaceTrust::default();
                workspace_trust.accepted = accepted;
                workspace_trust.directory = Some(directory.into());
                workspace_trust
            })
            .env_var("CLAUDE_CODE_ENTRYPOINT", entry)
            .build();
        let request = initialize_request(&ControlCallbacks::from_options(&options));
        (
            request.get("workspaceTrust").cloned(),
            request.get("agentSdkVersion").cloned(),
        )
    };
    assert_eq!(trust(true, "work", "sdk-ts"), (None, None));
    assert_eq!(
        trust(false, "work", "claude-desktopx"),
        (
            Some(serde_json::json!({"accepted": false, "directory": "work"})),
            Some(serde_json::json!(
                sei_claude_agent_sdk::TS_SDK_PARITY_VERSION
            ))
        )
    );
}

/// Feed one incoming control request through the inline responder and
/// return what was written after the initialize request.
async fn answer_incoming(
    callbacks: &ControlCallbacks,
    request: serde_json::Value,
) -> Vec<serde_json::Value> {
    let mut transport = MockTransport::with_reads(vec![serde_json::json!({
        "type": "control_request",
        "request_id": "in_1",
        "request": request
    })]);
    let _ = send_control_request_with_callbacks(
        &mut transport,
        serde_json::json!({"subtype": "initialize"}),
        callbacks,
    )
    .await
    .unwrap();
    let writes = transport.state.lock().unwrap().writes.clone();
    writes[1..]
        .iter()
        .map(|write| serde_json::from_slice(write).unwrap())
        .collect()
}

#[tokio::test]
async fn elicitation_request_decodes_and_returns_the_callback_result() {
    let callbacks = ControlCallbacks::from_options(
        &sei_claude_agent_sdk::ClaudeAgentOptions::builder()
            .on_elicitation(|request, options| async move {
                assert_eq!(request.server_name.as_deref(), Some("srv"));
                assert_eq!(request.message.as_deref(), Some("Your name?"));
                assert_eq!(request.mode.as_deref(), Some("form"));
                assert_eq!(request.requested_schema.unwrap()["type"], "object");
                assert_eq!(request.display_name.as_deref(), Some("Srv"));
                assert_eq!(options.request_id, "in_1");
                // TS sends the result as given, `_meta` included.
                let mut result = ElicitationResult::new(ElicitationAction::Accept);
                result.extra = serde_json::Map::from_iter([(
                    "_meta".to_string(),
                    serde_json::json!({"k": 1}),
                )]);
                result.content = Some(serde_json::Map::from_iter([(
                    "name".to_string(),
                    serde_json::json!("Ada"),
                )]));
                Ok(Some(result))
            })
            .build(),
    );
    let written = answer_incoming(
        &callbacks,
        serde_json::json!({
            "subtype": "elicitation",
            "mcp_server_name": "srv",
            "message": "Your name?",
            "mode": "form",
            "requested_schema": {"type": "object"},
            "display_name": "Srv"
        }),
    )
    .await;
    assert_eq!(
        written,
        vec![serde_json::json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": "in_1",
                "response": {"_meta": {"k": 1}, "action": "accept", "content": {"name": "Ada"}}
            }
        })]
    );
}

#[tokio::test]
async fn elicitation_without_a_callback_declines_as_ts() {
    let written = answer_incoming(
        &ControlCallbacks::default(),
        serde_json::json!({"subtype": "elicitation", "mcp_server_name": "srv", "message": "m"}),
    )
    .await;
    assert_eq!(written.len(), 1);
    assert_eq!(written[0]["response"]["subtype"], "success");
    assert_eq!(
        written[0]["response"]["response"],
        serde_json::json!({"action": "decline"})
    );
}

#[tokio::test]
async fn elicitation_and_dialog_requests_of_any_shape_reach_the_callback() {
    // TS passes each value as it comes: a missing key is `undefined`, a value
    // of another type is passed as is.
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (elicited, dialogs) = (seen.clone(), seen.clone());
    let callbacks = ControlCallbacks::from_options(
        &sei_claude_agent_sdk::ClaudeAgentOptions::builder()
            .on_elicitation(move |request, _| {
                elicited.lock().unwrap().push(serde_json::json!([
                    request.server_name,
                    request.message,
                    request.title,
                    request.extra
                ]));
                async { Ok(None) }
            })
            .on_user_dialog(move |request, _| {
                dialogs.lock().unwrap().push(serde_json::json!([
                    request.dialog_kind,
                    request.payload,
                    request.extra
                ]));
                async { Ok(Some(UserDialogResult::Cancelled)) }
            })
            .build(),
    );
    answer_incoming(
        &callbacks,
        serde_json::json!({"subtype": "elicitation", "title": 5}),
    )
    .await;
    let written = answer_incoming(
        &callbacks,
        serde_json::json!({"subtype": "request_user_dialog", "payload": "p"}),
    )
    .await;
    assert_eq!(written[0]["response"]["subtype"], "success");
    assert_eq!(
        *seen.lock().unwrap(),
        vec![
            serde_json::json!([null, null, null, {"subtype": "elicitation", "title": 5}]),
            serde_json::json!([null, null, {"subtype": "request_user_dialog", "payload": "p"}]),
        ]
    );
}

#[tokio::test]
async fn request_user_dialog_answers_with_the_callback_or_stays_silent() {
    let request = serde_json::json!({
        "subtype": "request_user_dialog",
        "dialog_kind": "refusal_fallback_prompt",
        "payload": {"model": "m"},
        "tool_use_id": "tu_1"
    });
    let callbacks = ControlCallbacks::from_options(
        &sei_claude_agent_sdk::ClaudeAgentOptions::builder()
            .on_user_dialog(|request, _| async move {
                assert_eq!(
                    request.dialog_kind.as_deref(),
                    Some("refusal_fallback_prompt")
                );
                assert_eq!(request.payload.unwrap()["model"], "m");
                assert_eq!(request.tool_use_id.as_deref(), Some("tu_1"));
                Ok(Some(UserDialogResult::completed(
                    serde_json::json!({"choice": "retry"}),
                )))
            })
            .build(),
    );
    let written = answer_incoming(&callbacks, request.clone()).await;
    assert_eq!(
        written[0]["response"]["response"],
        serde_json::json!({"behavior": "completed", "result": {"choice": "retry"}})
    );

    // Cancelled carries only the tag.
    let cancel = ControlCallbacks::from_options(
        &sei_claude_agent_sdk::ClaudeAgentOptions::builder()
            .on_user_dialog(|_, _| async { Ok(Some(UserDialogResult::Cancelled)) })
            .build(),
    );
    let written = answer_incoming(&cancel, request.clone()).await;
    assert_eq!(
        written[0]["response"]["response"],
        serde_json::json!({"behavior": "cancelled"})
    );

    // TS writes nothing without a callback, and for a `null` answer.
    assert!(
        answer_incoming(&ControlCallbacks::default(), request.clone())
            .await
            .is_empty()
    );
    let out_of_band = ControlCallbacks::from_options(
        &sei_claude_agent_sdk::ClaudeAgentOptions::builder()
            .on_user_dialog(|_, _| async { Ok(None) })
            .build(),
    );
    assert!(answer_incoming(&out_of_band, request).await.is_empty());
}

/// TS `handleControlRequest`: the refresh requests go to the auth token
/// callbacks with only the fields TS forwards, and the answers come back in
/// TS's shape.
#[tokio::test]
async fn auth_token_callbacks_answer_as_ts() {
    use sei_claude_agent_sdk::{HostAuthTokenAnswer, OAuthDeclineReason, OAuthTokenAnswer};
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    let callbacks = ControlCallbacks::from_options(
        &sei_claude_agent_sdk::ClaudeAgentOptions::builder()
            .get_oauth_token(move |request| {
                let refused = request.token_state.as_deref() == Some("refused");
                log.lock()
                    .unwrap()
                    .push((request.kind, request.token_state, request.refused_call));
                async move {
                    Ok(if refused {
                        OAuthTokenAnswer::Declined(OAuthDeclineReason::SignedOut)
                    } else {
                        OAuthTokenAnswer::Token("tok".into())
                    })
                }
            })
            .get_host_auth_token(|request| async move {
                Ok(if request.has_waited {
                    let answer = serde_json::json!({"authToken": "h", "expiresAt": 1});
                    HostAuthTokenAnswer::Response(answer.as_object().unwrap().clone())
                } else {
                    HostAuthTokenAnswer::Token("h".into())
                })
            })
            .build(),
    );
    let answer = |request: serde_json::Value| {
        let callbacks = &callbacks;
        async move { answer_incoming(callbacks, request).await[0]["response"]["response"].clone() }
    };
    let oauth = |extra: serde_json::Value| {
        let mut request = serde_json::json!({"subtype": "oauth_token_refresh"});
        request
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        request
    };
    assert_eq!(
        answer(oauth(
            serde_json::json!({"kind": "k", "token_state": "not_refused", "refused_call": "model"})
        ))
        .await,
        serde_json::json!({"accessToken": "tok"})
    );
    assert_eq!(
        answer(oauth(
            serde_json::json!({"token_state": "refused", "refused_call": "model"})
        ))
        .await,
        serde_json::json!({"accessToken": null, "reason": "signed_out"})
    );
    answer(oauth(
        serde_json::json!({"token_state": "other", "refused_call": "bogus"}),
    ))
    .await;
    let some = |s: &str| Some(s.to_string());
    assert_eq!(
        *seen.lock().unwrap(),
        [
            (Some(serde_json::json!("k")), some("not_refused"), None),
            (None, some("refused"), some("model")),
            (None, None, None),
        ]
    );

    // TS: any `has_waited` but absent or `false` counts, `null` included.
    let host = |waited: serde_json::Value| serde_json::json!({"subtype": "host_auth_token_refresh", "has_waited": waited});
    assert_eq!(
        answer(host(serde_json::Value::Null)).await,
        serde_json::json!({"authToken": "h", "expiresAt": 1})
    );
    assert_eq!(
        answer(host(serde_json::json!(false))).await,
        serde_json::json!({"authToken": "h"})
    );
}

#[tokio::test]
async fn other_incoming_subtypes_get_the_ts_answer() {
    let callbacks = ControlCallbacks::default();
    let unknown = answer_incoming(&callbacks, serde_json::json!({"subtype": "ui_view"})).await;
    assert_eq!(
        unknown[0]["response"],
        serde_json::json!({
            "subtype": "error",
            "request_id": "in_1",
            "error": "Unsupported control request subtype: ui_view",
            "error_code": "unsupported_request"
        })
    );
    let oauth = answer_incoming(
        &callbacks,
        serde_json::json!({"subtype": "oauth_token_refresh"}),
    )
    .await;
    assert_eq!(
        oauth[0]["response"]["error"],
        "getOAuthToken callback is not provided."
    );
    assert!(oauth[0]["response"].get("error_code").is_none());
    // Left to the machine serving the session's tools: no answer.
    assert!(answer_incoming(
        &callbacks,
        serde_json::json!({"subtype": "remote_tool_call"})
    )
    .await
    .is_empty());
}

#[test]
fn initialize_request_sends_supported_dialog_kinds() {
    let options = sei_claude_agent_sdk::ClaudeAgentOptions::builder()
        .on_user_dialog(|_, _| async { Ok(None) })
        .supported_dialog_kinds(vec!["refusal_fallback_prompt".into()])
        .build();
    let request = initialize_request(&ControlCallbacks::from_options(&options));
    assert_eq!(
        request["supportedDialogKinds"],
        serde_json::json!(["refusal_fallback_prompt"])
    );
    let plain = initialize_request(&ControlCallbacks::default());
    assert!(plain.get("supportedDialogKinds").is_none());
}

#[test]
fn initialize_names_sdk_servers_and_sends_their_timeout() {
    use sei_claude_agent_sdk::create_sdk_mcp_server;
    let options = sei_claude_agent_sdk::ClaudeAgentOptions::builder()
        .sdk_mcp_server(
            "slow",
            create_sdk_mcp_server("slow", vec![]).with_timeout(30_000),
        )
        .sdk_mcp_server("fast", create_sdk_mcp_server("fast", vec![]))
        // TS `Qy` keeps only a positive timeout.
        .sdk_mcp_server(
            "zero",
            create_sdk_mcp_server("zero", vec![]).with_timeout(0),
        )
        // TS `Kdt`: `org_max_permission` is dropped, an unknown policy reads
        // as always_ask.
        .sdk_mcp_server(
            "policy",
            create_sdk_mcp_server("policy", vec![]).with_tool_policies(
                serde_json::from_value(serde_json::json!([
                    {"name": "a", "permission_policy": "always_deny", "org_max_permission": "blocked"},
                    {"name": "b", "permission_policy": "bogus"},
                    {"name": "c"}
                ]))
                .unwrap(),
            ),
        )
        .build();
    let request = initialize_request(&ControlCallbacks::from_options(&options));
    assert_eq!(
        request["sdkMcpServers"],
        serde_json::json!(["fast", "policy", "slow", "zero"])
    );
    assert_eq!(
        request["sdkMcpServerConfigs"],
        serde_json::json!({
            "slow": {"timeout": 30_000},
            "policy": {"tools": [
                {"name": "a", "permission_policy": "always_deny"},
                {"name": "b", "permission_policy": "always_ask"},
                {"name": "c"}
            ]}
        })
    );
}
