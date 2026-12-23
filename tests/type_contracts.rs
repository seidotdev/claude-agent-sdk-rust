use sei_claude_agent_sdk::claude_codes::ContentBlock;
use sei_claude_agent_sdk::{
    AgentDefinition, ClaudeAgentOptions, EffortLevel, HookInput, MCPServerConnectionStatus,
    MCPServerStatus, MCPServerStatusConfig, MCPStatusResponse, NotificationHookSpecificOutput,
    PermissionMode, PermissionRuleValue, PermissionUpdate, PreCompactHookInput,
    PreToolUseHookInput, SettingSource,
};

#[test]
fn permission_update_round_trips_wire_shapes() {
    let mut npm_rule = PermissionRuleValue::new("Bash");
    npm_rule.rule_content = Some("npm *".to_string());
    let mut add_rules = PermissionUpdate::new("addRules");
    add_rules.destination = Some("localSettings".into());
    add_rules.behavior = Some("allow".into());
    add_rules.rules = Some(vec![npm_rule, PermissionRuleValue::new("Read")]);

    assert_eq!(
        serde_json::to_value(&add_rules).unwrap(),
        serde_json::json!({
            "type": "addRules",
            "destination": "localSettings",
            "behavior": "allow",
            "rules": [
                {"toolName": "Bash", "ruleContent": "npm *"},
                {"toolName": "Read"}
            ]
        })
    );

    let set_mode: PermissionUpdate = serde_json::from_value(serde_json::json!({
        "type": "setMode",
        "mode": "acceptEdits",
        "destination": "session"
    }))
    .unwrap();
    assert_eq!(set_mode.mode, Some(PermissionMode::AcceptEdits.into()));
    assert!(set_mode.rules.is_none());

    let directories: PermissionUpdate = serde_json::from_value(serde_json::json!({
        "type": "addDirectories",
        "directories": ["/tmp/a", "/tmp/b"],
        "destination": "userSettings"
    }))
    .unwrap();
    assert_eq!(
        directories.directories,
        Some(vec!["/tmp/a".to_string(), "/tmp/b".to_string()])
    );
}

#[test]
fn message_content_blocks_round_trip_the_wire_shape() {
    for wire in [
        serde_json::json!({"type": "text", "text": "Hello, human!"}),
        serde_json::json!({"type": "thinking", "thinking": "I'm thinking...", "signature": "sig-123"}),
        serde_json::json!({
            "type": "tool_use",
            "id": "tool-123",
            "name": "Read",
            "input": {"file_path": "/test.txt"}
        }),
    ] {
        let block: ContentBlock = serde_json::from_value(wire.clone()).unwrap();
        assert!(!block.is_unknown(), "{wire}");
        assert_eq!(serde_json::to_value(&block).unwrap(), wire);
    }
}

#[test]
fn default_and_builder_options_cover_option_contracts() {
    let default_options = ClaudeAgentOptions::default();
    assert!(default_options.allowed_tools.is_empty());
    assert!(default_options.system_prompt.is_none());
    assert!(default_options.permission_mode.is_none());
    assert!(!default_options.continue_conversation);
    assert!(default_options.disallowed_tools.is_empty());

    let options = ClaudeAgentOptions::builder()
        .allowed_tools(vec![
            "Read".to_string(),
            "Write".to_string(),
            "Edit".to_string(),
        ])
        .disallowed_tools(vec!["Bash".to_string()])
        .permission_mode(PermissionMode::BypassPermissions)
        .system_prompt("You are a helpful assistant.")
        .continue_conversation(true)
        .resume("session-123")
        .model("claude-sonnet-4-5")
        .permission_prompt_tool_name("CustomTool")
        .build();

    assert_eq!(options.allowed_tools, ["Read", "Write", "Edit"]);
    assert_eq!(options.disallowed_tools, ["Bash"]);
    assert_eq!(
        options.permission_mode,
        Some(PermissionMode::BypassPermissions)
    );
    assert_eq!(
        options.system_prompt.as_deref(),
        Some("You are a helpful assistant.")
    );
    assert!(options.continue_conversation);
    assert_eq!(options.resume.as_deref(), Some("session-123"));
    assert_eq!(options.model.as_deref(), Some("claude-sonnet-4-5"));
    assert_eq!(
        options.permission_prompt_tool_name.as_deref(),
        Some("CustomTool")
    );
}

#[test]
fn agent_definition_serializes_with_cli_camelcase_keys() {
    let mut agent = AgentDefinition::default();
    agent.description = "test".to_string();
    agent.prompt = "p".to_string();
    agent.disallowed_tools = Some(vec!["Bash".to_string(), "Write".to_string()]);
    agent.model = Some("claude-opus-4-5".to_string());
    agent.skills = Some(vec!["skill-a".to_string(), "skill-b".to_string()]);
    agent.memory = Some(SettingSource::Project);
    agent.mcp_servers = Some(vec![
        serde_json::json!("slack"),
        serde_json::json!({"local": {"command": "python", "args": ["server.py"]}}),
    ]);
    agent.initial_prompt = Some("/review-pr 123".to_string());
    agent.max_turns = Some(10);
    agent.critical_system_reminder_experimental = Some("stay focused".to_string());
    agent.auto_compact_window = Some(50_000);
    agent.omit_claude_md = Some(true);
    agent.observer = Some("watcher".to_string());
    agent.observer_message = Some("be brief".to_string());
    let payload = serde_json::to_value(agent).unwrap();
    assert_eq!(
        payload["criticalSystemReminder_EXPERIMENTAL"],
        "stay focused"
    );
    assert_eq!(payload["autoCompactWindow"], 50_000);
    assert_eq!(payload["omitClaudeMd"], true);
    assert_eq!(payload["observer"], "watcher");
    assert_eq!(payload["observerMessage"], "be brief");

    assert_eq!(
        payload["disallowedTools"],
        serde_json::json!(["Bash", "Write"])
    );
    assert!(payload.get("disallowed_tools").is_none());
    assert_eq!(payload["maxTurns"], 10);
    assert!(payload.get("max_turns").is_none());
    assert_eq!(payload["initialPrompt"], "/review-pr 123");
    assert!(payload.get("initial_prompt").is_none());
    assert_eq!(payload["mcpServers"][0], "slack");
    assert_eq!(payload["memory"], "project");
    assert_eq!(payload["model"], "claude-opus-4-5");
}

#[test]
fn mcp_status_types_accept_wire_shapes() {
    let connected: MCPServerStatus = serde_json::from_value(serde_json::json!({
        "name": "my-server",
        "status": "connected",
        "serverInfo": {"name": "my-server", "version": "1.2.3"},
        "config": {"type": "http", "url": "https://example.com"},
        "scope": "project",
        "source": "plugin",
        "tools": [{
            "name": "greet",
            "description": "Greet a user",
            "annotations": {
                "readOnly": true,
                "destructive": false,
                "openWorld": false
            },
            "_meta": {"ui": {"resourceUri": "ui://greet"}}
        }]
    }))
    .unwrap();
    assert_eq!(connected.status, MCPServerConnectionStatus::Connected);
    assert_eq!(connected.source.as_deref(), Some("plugin"));
    assert_eq!(
        connected.tools.as_ref().unwrap()[0].meta.as_ref().unwrap()["ui"]["resourceUri"],
        "ui://greet"
    );
    assert_eq!(connected.server_info.unwrap().version, "1.2.3");
    assert!(connected.tools.unwrap()[0]
        .annotations
        .as_ref()
        .unwrap()
        .read_only
        .unwrap());

    let proxy: MCPServerStatus = serde_json::from_value(serde_json::json!({
        "name": "proxy-server",
        "status": "needs-auth",
        "config": {
            "type": "claudeai-proxy",
            "url": "https://claude.ai/proxy",
            "id": "proxy-abc",
            "timeout": 30000
        }
    }))
    .unwrap();
    assert!(matches!(
        proxy.config,
        Some(MCPServerStatusConfig::ClaudeAiProxy { id, timeout: Some(30000), .. }) if id == "proxy-abc"
    ));

    let response: MCPStatusResponse = serde_json::from_value(serde_json::json!({
        "mcpServers": [
            {"name": "a", "status": "connected"},
            {"name": "b", "status": "disabled"}
        ]
    }))
    .unwrap();
    assert_eq!(response.mcp_servers.len(), 2);
}

#[test]
fn mcp_status_parsing_is_lenient() {
    // None of these may fail the whole call.
    let response: MCPStatusResponse = serde_json::from_value(serde_json::json!({
        "mcpServers": [
            {"name": "x", "status": "connected", "config": {"command": "foo", "args": ["a"]}},
            {"name": "ide", "status": "connected", "config": {"type": "ws", "url": "ws://localhost:1"}},
            {"name": "odd", "status": "connected", "config": {"type": "http"}},
            {"name": "new", "status": "connecting"}
        ]
    }))
    .unwrap();
    assert!(matches!(
        &response.mcp_servers[0].config,
        Some(MCPServerStatusConfig::Stdio { command: Some(c), .. }) if c == "foo"
    ));
    match &response.mcp_servers[1].config {
        Some(MCPServerStatusConfig::Other(raw)) => {
            assert_eq!(raw["type"], "ws");
            assert_eq!(raw["url"], "ws://localhost:1");
        }
        other => panic!("expected Other, got {other:?}"),
    }
    assert!(matches!(
        response.mcp_servers[2].config,
        Some(MCPServerStatusConfig::Other(_))
    ));
    assert_eq!(
        response.mcp_servers[3].status,
        MCPServerConnectionStatus::Other("connecting".to_string())
    );
    assert_eq!(response.mcp_servers[3].status.as_str(), "connecting");

    // Round-trips preserve the raw config and the wire status.
    let value = serde_json::to_value(&response).unwrap();
    assert_eq!(value["mcpServers"][1]["config"]["type"], "ws");
    assert_eq!(value["mcpServers"][3]["status"], "connecting");
    assert_eq!(value["mcpServers"][0]["config"]["type"], "stdio");

    let empty: MCPStatusResponse = serde_json::from_value(serde_json::json!({})).unwrap();
    assert!(empty.mcp_servers.is_empty());
}

#[test]
fn effort_level_serializes_to_literal_strings() {
    // EffortLevel mirrors the upstream Literal["low","medium","high","xhigh","max"].
    for (level, wire) in [
        (EffortLevel::Low, "low"),
        (EffortLevel::Medium, "medium"),
        (EffortLevel::High, "high"),
        (EffortLevel::Xhigh, "xhigh"),
        (EffortLevel::Max, "max"),
    ] {
        assert_eq!(
            serde_json::to_value(level).unwrap(),
            serde_json::json!(wire)
        );
        assert_eq!(level.as_cli(), wire);
        let parsed: EffortLevel = serde_json::from_value(serde_json::json!(wire)).unwrap();
        assert_eq!(parsed, level);
    }

    // The builder stores the typed effort on the options.
    let options = ClaudeAgentOptions::builder()
        .effort(EffortLevel::Xhigh)
        .build();
    assert_eq!(options.effort, Some(EffortLevel::Xhigh));
}

#[test]
fn server_tool_use_block_keeps_its_name() {
    let block: ContentBlock = serde_json::from_value(serde_json::json!({
        "type": "server_tool_use",
        "id": "srvtoolu_1",
        "name": "web_fetch",
        "input": {"url": "https://example.com"}
    }))
    .unwrap();
    match block {
        ContentBlock::ServerToolUse(tool) => assert_eq!(tool.name, "web_fetch"),
        other => panic!("expected server_tool_use, got {other:?}"),
    }
}

#[test]
fn hook_input_deserializes_wire_shapes() {
    // PreToolUse carries flattened base fields plus tool fields and is
    // discriminated by hook_event_name.
    let raw = serde_json::json!({
        "hook_event_name": "PreToolUse",
        "session_id": "sess-1",
        "transcript_path": "/tmp/t.jsonl",
        "cwd": "/work",
        "permission_mode": "default",
        "tool_name": "Bash",
        "tool_input": {"command": "ls"},
        "tool_use_id": "toolu_1",
        "agent_id": "agent-9"
    });
    let input: HookInput = serde_json::from_value(raw).unwrap();
    match input {
        HookInput::PreToolUse(PreToolUseHookInput {
            base,
            tool_name,
            tool_use_id,
            ..
        }) => {
            assert_eq!(base.session_id, "sess-1");
            assert_eq!(base.cwd, "/work");
            assert_eq!(base.permission_mode.as_deref(), Some("default"));
            assert_eq!(tool_name, "Bash");
            assert_eq!(tool_use_id, "toolu_1");
            assert_eq!(base.agent_id.as_deref(), Some("agent-9"));
        }
        other => panic!("expected PreToolUse, got {other:?}"),
    }

    // PreCompact carries an explicit null custom_instructions.
    let compact: PreCompactHookInput = serde_json::from_value(serde_json::json!({
        "session_id": "sess-1",
        "transcript_path": "/tmp/t.jsonl",
        "cwd": "/work",
        "trigger": "auto",
        "custom_instructions": null
    }))
    .unwrap();
    assert_eq!(compact.trigger, "auto");
    assert!(compact.custom_instructions.is_none());
}

#[test]
fn hook_specific_output_uses_camel_case_keys() {
    let mut output = NotificationHookSpecificOutput::default();
    output.additional_context = Some("note".to_string());
    assert_eq!(
        serde_json::to_value(&output).unwrap(),
        serde_json::json!({"additionalContext": "note"})
    );

    // Omitted optional fields do not appear on the wire.
    let empty = NotificationHookSpecificOutput::default();
    assert_eq!(serde_json::to_value(&empty).unwrap(), serde_json::json!({}));
}

// --- types workstream (upstream v0.2.189 leftovers) --------------------------

#[test]
fn sandbox_ignore_violations_is_a_command_pattern_map() {
    use sei_claude_agent_sdk::{SandboxIgnoreViolations, SandboxSettings};

    let mut ignore = SandboxIgnoreViolations::new();
    ignore.insert("*".to_string(), vec!["/etc/hosts".to_string()]);
    let mut sandbox = SandboxSettings::default();
    sandbox.enabled = Some(true);
    sandbox.ignore_violations = Some(ignore);
    assert_eq!(
        serde_json::to_value(&sandbox).unwrap(),
        serde_json::json!({"enabled": true, "ignoreViolations": {"*": ["/etc/hosts"]}})
    );

    let parsed: SandboxSettings = serde_json::from_value(serde_json::json!({
        "ignoreViolations": {"*": ["/etc/hosts"], "npm": ["EACCES", "/tmp"]}
    }))
    .unwrap();
    let parsed = parsed.ignore_violations.unwrap();
    assert_eq!(
        parsed["npm"],
        vec!["EACCES".to_string(), "/tmp".to_string()]
    );
    assert_eq!(parsed["*"], vec!["/etc/hosts".to_string()]);
}

#[test]
fn sandbox_settings_round_trip_the_full_ts_shape() {
    use sei_claude_agent_sdk::SandboxSettings;

    let mask = |key: &str, value: &str| {
        serde_json::json!({
            key: value, "mode": "mask", "extract": "token=(.*)", "onExtractNoMatch": "warn",
            "decode": "jwt", "maskClaims": ["sub"], "injectHosts": ["api.example.com"]
        })
    };
    let mut file = mask("path", "~/.netrc");
    file["maskDuplicates"] = true.into();
    let full = serde_json::json!({
        "enabled": true,
        "failIfUnavailable": true,
        "autoAllowBashIfSandboxed": true,
        "allowUnsandboxedCommands": false,
        "network": {
            "allowedDomains": ["a.com"], "deniedDomains": ["b.com"], "strictAllowlist": true,
            "allowManagedDomainsOnly": false, "allowUnixSockets": ["/s"],
            "allowAllUnixSockets": false, "allowLocalBinding": true,
            "allowMachLookup": ["com.apple.x"], "httpProxyPort": 8080, "socksProxyPort": 1080,
            "tlsTerminate": {"caCertPath": "/ca.pem", "caKeyPath": "/ca.key"}
        },
        "filesystem": {
            "allowWrite": ["/w"], "denyWrite": ["/dw"], "denyRead": ["/dr"], "allowRead": ["/r"],
            "allowManagedReadPathsOnly": true, "disabled": false
        },
        "credentials": {
            "preset": "standard",
            "files": [file, {"path": "/f", "mode": "deny"}],
            "envVars": [mask("name", "TOKEN"), {"name": "KEY", "mode": "deny"}],
            "allowPlaintextInject": false,
            "awsPairs": [{"accessKeyIdVar": "A", "secretAccessKeyVar": "S", "sessionTokenVar": "T"}],
            "sigv4": {"streaming": "deny", "presigned": "passthrough", "sigv4a": "deny"}
        },
        "ignoreViolations": {"*": ["/etc/hosts"]},
        "enableWeakerNestedSandbox": true,
        "allowNestedUserNamespaces": true,
        "allowNewRepositories": false,
        "enableWeakerNetworkIsolation": true,
        "allowAppleEvents": false,
        "excludedCommands": ["docker"],
        "allowManagedExcludedCommandsOnly": true,
        "ripgrep": {"command": "rg", "args": ["--hidden"]},
        "bwrapPath": "/usr/bin/bwrap",
        "socatPath": "/usr/bin/socat"
    });
    let parsed: SandboxSettings = serde_json::from_value(full.clone()).unwrap();
    assert!(
        parsed.extra.is_empty(),
        "unmodeled keys: {:?}",
        parsed.extra
    );
    assert_eq!(serde_json::to_value(&parsed).unwrap(), full);

    // The TS schema is loose: unknown top-level keys survive.
    let future = serde_json::json!({"enabled": true, "futureKey": {"x": 1}});
    let parsed: SandboxSettings = serde_json::from_value(future.clone()).unwrap();
    assert_eq!(serde_json::to_value(&parsed).unwrap(), future);
}

#[test]
fn sandbox_request_rules_and_limits_use_the_ts_keys() {
    use sei_claude_agent_sdk::{
        SandboxFilesystemConfig, SandboxLimits, SandboxNetworkConfig, SandboxNetworkCovers,
        SandboxSettings, SandboxTlsTerminate,
    };

    // Key names and shapes from sdk.d.ts 0.3.353 (`PublishedSandboxSettingsSchema`).
    let wire = serde_json::json!({
        "filesystem": {
            "allowManagedReadPathsOnly": true,
            "allow": ["/w", {"path": ["/a", "/b"]}],
            "deny": ["/secret", {"path": "/ro", "access": "write"}]
        },
        "network": {
            "covers": "everything",
            "allow": [{"domain": "example.com", "path": "/api/**", "access": "read"}],
            "ask": [{"domain": ["api.github.com"], "path": "/graphql", "access": "write",
                     "unless": [{"mutations": []}], "reason": "Writes to GitHub.",
                     "yesLasts": "session"}],
            "deny": ["evil.example"],
            "trustGitOverSsh": ["github.com:22"],
            "allowLocalPorts": [5432],
            "tlsTerminate": {"excludeDomains": ["pinned.example"], "onlyWhereNeeded": true,
                             "extraCaCertPaths": ["/etc/ca.pem"]}
        },
        "limits": "network"
    });
    let mut sandbox = SandboxSettings::default();
    sandbox.limits = Some(SandboxLimits::Network);
    sandbox.filesystem = Some({
        let mut sandbox_filesystem_config = SandboxFilesystemConfig::default();
        sandbox_filesystem_config.allow_managed_read_paths_only = Some(true);
        sandbox_filesystem_config.allow = wire["filesystem"]["allow"].as_array().cloned();
        sandbox_filesystem_config.deny = wire["filesystem"]["deny"].as_array().cloned();
        sandbox_filesystem_config
    });
    sandbox.network = Some({
        let mut sandbox_network_config = SandboxNetworkConfig::default();
        sandbox_network_config.covers = Some(SandboxNetworkCovers::Everything);
        sandbox_network_config.allow = wire["network"]["allow"].as_array().cloned();
        sandbox_network_config.ask = wire["network"]["ask"].as_array().cloned();
        sandbox_network_config.deny = wire["network"]["deny"].as_array().cloned();
        sandbox_network_config.trust_git_over_ssh = Some(vec!["github.com:22".to_string()]);
        sandbox_network_config.allow_local_ports = Some(vec![5432]);
        sandbox_network_config.tls_terminate = Some({
            let mut sandbox_tls_terminate = SandboxTlsTerminate::default();
            sandbox_tls_terminate.exclude_domains = Some(vec!["pinned.example".to_string()]);
            sandbox_tls_terminate.only_where_needed = Some(true);
            sandbox_tls_terminate.extra_ca_cert_paths = Some(vec!["/etc/ca.pem".to_string()]);
            sandbox_tls_terminate
        });
        sandbox_network_config
    });
    assert_eq!(serde_json::to_value(&sandbox).unwrap(), wire);
    let parsed: SandboxSettings = serde_json::from_value(wire.clone()).unwrap();
    assert!(
        parsed.extra.is_empty(),
        "unmodeled keys: {:?}",
        parsed.extra
    );
}

#[test]
fn thinking_config_matches_ts_shape() {
    use sei_claude_agent_sdk::{ThinkingConfig, ThinkingDisplay};

    assert_eq!(
        serde_json::to_value(ThinkingConfig::adaptive()).unwrap(),
        serde_json::json!({"type": "adaptive"})
    );
    assert_eq!(
        serde_json::to_value(ThinkingConfig::enabled(4096).with_display(ThinkingDisplay::Omitted))
            .unwrap(),
        serde_json::json!({"type": "enabled", "budgetTokens": 4096, "display": "omitted"})
    );
    assert_eq!(
        serde_json::to_value(ThinkingConfig::disabled()).unwrap(),
        serde_json::json!({"type": "disabled"})
    );
    let parsed: ThinkingConfig = serde_json::from_value(serde_json::json!({
        "type": "enabled", "budgetTokens": 10, "display": "summarized"
    }))
    .unwrap();
    assert_eq!(
        parsed,
        ThinkingConfig::enabled(10).with_display(ThinkingDisplay::Summarized)
    );
    // snake_case input is still accepted.
    let legacy: ThinkingConfig =
        serde_json::from_value(serde_json::json!({"type": "enabled", "budget_tokens": 7})).unwrap();
    assert_eq!(legacy.budget_tokens, Some(7));
    // ThinkingDisplay is a closed literal, as in TS.
    assert!(serde_json::from_value::<ThinkingDisplay>(serde_json::json!("full")).is_err());
}

#[test]
fn system_prompt_preset_matches_ts_shape() {
    use sei_claude_agent_sdk::SystemPromptPreset;

    let preset = SystemPromptPreset::claude_code()
        .with_append("extra")
        .with_exclude_dynamic_sections(true)
        .with_snapshot(false);
    assert_eq!(
        serde_json::to_value(&preset).unwrap(),
        serde_json::json!({
            "type": "preset",
            "preset": "claude_code",
            "append": "extra",
            "excludeDynamicSections": true,
            "snapshot": false
        })
    );
    let parsed: SystemPromptPreset = serde_json::from_value(serde_json::json!({
        "type": "preset", "preset": "claude_code", "exclude_dynamic_sections": true
    }))
    .unwrap();
    assert_eq!(parsed.exclude_dynamic_sections, Some(true));
    assert_eq!(parsed.snapshot, None);

    let options = ClaudeAgentOptions::builder()
        .system_prompt_preset(SystemPromptPreset::claude_code().with_snapshot(true))
        .build();
    assert_eq!(options.system_prompt_snapshot(), Some(true));
    let options = ClaudeAgentOptions::builder()
        .system_prompt_preset(SystemPromptPreset::claude_code())
        .build();
    assert_eq!(options.system_prompt_snapshot(), None);
}

#[test]
fn agent_definition_effort_is_level_or_int() {
    use sei_claude_agent_sdk::AgentEffort;

    let mut level = AgentDefinition::new("d", "p");
    level.effort = Some(EffortLevel::High.into());
    assert_eq!(
        serde_json::to_value(&level).unwrap(),
        serde_json::json!({"description": "d", "prompt": "p", "effort": "high"})
    );
    let mut tokens = AgentDefinition::new("d", "p");
    tokens.effort = Some(AgentEffort::Tokens(2048));
    assert_eq!(serde_json::to_value(&tokens).unwrap()["effort"], 2048);

    let parsed: AgentDefinition = serde_json::from_value(serde_json::json!({
        "description": "d", "prompt": "p", "effort": "xhigh"
    }))
    .unwrap();
    assert_eq!(parsed.effort, Some(AgentEffort::Level(EffortLevel::Xhigh)));
    let parsed: AgentDefinition = serde_json::from_value(serde_json::json!({
        "description": "d", "prompt": "p", "effort": 5
    }))
    .unwrap();
    assert_eq!(parsed.effort, Some(AgentEffort::Tokens(5)));
    assert!(
        serde_json::from_value::<AgentDefinition>(serde_json::json!({
            "description": "d", "prompt": "p", "effort": "extreme"
        }))
        .is_err()
    );
}

#[test]
fn permission_update_fields_are_typed_and_keep_unknown_values() {
    use sei_claude_agent_sdk::{
        PermissionBehavior, PermissionUpdateDestination, PermissionUpdateMode, PermissionUpdateType,
    };

    let parsed: PermissionUpdate = serde_json::from_value(serde_json::json!({
        "type": "addRules",
        "rules": [{"toolName": "Bash"}],
        "behavior": "ask",
        "destination": "projectSettings"
    }))
    .unwrap();
    assert_eq!(parsed.r#type, PermissionUpdateType::AddRules);
    assert_eq!(parsed.behavior, Some(PermissionBehavior::Ask));
    assert_eq!(
        parsed.destination,
        Some(PermissionUpdateDestination::ProjectSettings)
    );

    // A suggestion from a newer CLI round-trips verbatim (the SDK passes the
    // raw strings through).
    let future = serde_json::json!({
        "type": "setMode",
        "mode": "superAuto",
        "destination": "cloudSettings"
    });
    let parsed: PermissionUpdate = serde_json::from_value(future.clone()).unwrap();
    assert_eq!(
        parsed.mode,
        Some(PermissionUpdateMode::Other("superAuto".into()))
    );
    assert_eq!(serde_json::to_value(&parsed).unwrap(), future);

    // So do keys, `null`s and shapes the typed fields do not hold, as TS
    // passes a suggestion through untouched.
    let odd = serde_json::json!({
        "type": "addRules",
        "rules": [{"toolName": "Bash", "ruleContent": null, "note": 1}],
        "behavior": "allow",
        "destination": null,
        "mode": 7,
        "hint": {"a": [1]}
    });
    let parsed: PermissionUpdate = serde_json::from_value(odd.clone()).unwrap();
    assert_eq!(parsed.rules.as_ref().unwrap()[0].tool_name, "Bash");
    assert_eq!(serde_json::to_value(&parsed).unwrap(), odd);
    let unlisted = serde_json::json!({"type": "removeRules", "rules": "all"});
    let parsed: PermissionUpdate = serde_json::from_value(unlisted.clone()).unwrap();
    assert_eq!(serde_json::to_value(&parsed).unwrap(), unlisted);

    let mut known = PermissionUpdate::new(PermissionUpdateType::SetMode);
    known.mode = Some(PermissionMode::Plan.into());
    assert_eq!(known.mode.as_ref().unwrap(), &PermissionMode::Plan);
    assert_eq!(
        known.mode.as_ref().unwrap().known(),
        Some(PermissionMode::Plan)
    );
}

#[test]
fn stdio_mcp_server_config_type_is_optional_on_input() {
    use sei_claude_agent_sdk::MCPServerConfig;

    let parsed: MCPServerConfig =
        serde_json::from_value(serde_json::json!({"command": "python", "args": ["s.py"]})).unwrap();
    assert!(matches!(parsed, MCPServerConfig::Stdio { ref command, .. } if command == "python"));
    assert_eq!(
        serde_json::to_value(&parsed).unwrap(),
        serde_json::json!({"type": "stdio", "command": "python", "args": ["s.py"]})
    );
    // TS passes `tools`, `timeout` and `alwaysLoad` through to the CLI.
    let http_json = serde_json::json!({
        "type": "http", "url": "https://x", "headers": {"A": "b"},
        "tools": [{"name": "rm", "permission_policy": "always_deny"}, {"name": "ls"}],
        "timeout": 5000, "alwaysLoad": true
    });
    let http: MCPServerConfig = serde_json::from_value(http_json.clone()).unwrap();
    assert_eq!(serde_json::to_value(&http).unwrap(), http_json);
    let sse: MCPServerConfig =
        serde_json::from_value(serde_json::json!({"type": "sse", "url": "https://y"})).unwrap();
    assert_eq!(
        serde_json::to_value(&sse).unwrap(),
        serde_json::json!({"type": "sse", "url": "https://y"})
    );
    assert!(
        serde_json::from_value::<MCPServerConfig>(serde_json::json!({"type": "bogus"})).is_err()
    );
}

#[test]
fn sdk_mcp_custom_server_registers_an_sdk_config() {
    use sei_claude_agent_sdk::{MCPServerConfig, SdkMcpServer};
    use std::sync::Arc;

    struct Echo;
    #[async_trait::async_trait]
    impl SdkMcpServer for Echo {
        async fn handle_message(
            &self,
            message: serde_json::Value,
        ) -> Result<Option<serde_json::Value>, String> {
            Ok(Some(message))
        }
    }

    let options = ClaudeAgentOptions::builder()
        .sdk_mcp_custom_server("echo", Arc::new(Echo))
        .build();
    assert!(matches!(
        options.mcp_servers.get("echo"),
        Some(MCPServerConfig::Sdk { name, .. }) if name == "echo"
    ));
    let server = options.sdk_mcp_servers.get("echo").expect("registered");
    assert!(server.is_custom());
}
