use super::cli_args::build_cli_args;
use super::transport::TransportOptions;
use crate::types::{
    ClaudeAgentOptions, Delivery, PermissionMode, SDKPluginConfig, SandboxSettings, SdkBeta,
    ThinkingConfig, ThinkingConfigType, ThinkingDisplay,
};

fn args_for(options: ClaudeAgentOptions) -> Vec<String> {
    build_cli_args(&TransportOptions::from(&options)).expect("args")
}

/// The argv after the fixed `--output-format stream-json --verbose
/// --input-format stream-json` head.
fn flags_for(options: ClaudeAgentOptions) -> Vec<String> {
    let args = args_for(options);
    assert_eq!(
        args[..5],
        [
            "--output-format",
            "stream-json",
            "--verbose",
            "--input-format",
            "stream-json"
        ]
    );
    args[5..].to_vec()
}

fn error_for(options: ClaudeAgentOptions) -> String {
    build_cli_args(&TransportOptions::from(&options))
        .expect_err("argv should fail")
        .to_string()
}

fn plugin(r#type: &str, path: &str, skip_mcp_discovery: Option<bool>) -> SDKPluginConfig {
    SDKPluginConfig {
        r#type: r#type.to_string(),
        path: path.to_string(),
        skip_mcp_discovery,
        required_by_organization: None,
    }
}

fn sandbox(value: serde_json::Value) -> SandboxSettings {
    serde_json::from_value(value).expect("sandbox")
}

// Expected argv: TS 0.3.352 `nU.initialize` run in node on the same options
// (`_t` joins `--flag=value`, `tR` splits unless the value is a dash-led
// string of two or more characters, numbers as JS prints them).
#[test]
fn argv_matches_ts_for_every_flag() {
    let mut schema = serde_json::Map::new();
    schema.insert("type".into(), "object".into());
    schema.insert("1".into(), serde_json::json!(1.5));
    let mut output_format = serde_json::Map::new();
    output_format.insert("type".into(), "json_schema".into());
    output_format.insert("schema".into(), serde_json::Value::Object(schema));
    let options = ClaudeAgentOptions::builder()
        .thinking(ThinkingConfig {
            r#type: ThinkingConfigType::Enabled,
            budget_tokens: Some(2048),
            display: Some(ThinkingDisplay::Summarized),
        })
        .effort(crate::types::EffortLevel::High)
        .max_turns(3)
        .max_budget_usd(1e21)
        .task_budget_total(5000)
        .model("m")
        .main_agent("-agent")
        .betas(vec![SdkBeta::Context1M20250807])
        .output_format(output_format)
        .debug(true)
        .debug_file("/tmp/d.log")
        .can_use_tool(|_, _, _| async { Ok(crate::types::PermissionResult::allow()) })
        .permission_prompts(crate::types::PermissionPrompts::Host)
        .continue_conversation(true)
        .resume("r1")
        .allowed_tools(vec!["Read".into(), "Skill(a)".into()])
        .skills(vec!["a".into(), "b".into(), "b".into()])
        .disallowed_tools(vec!["Write".into(), "Edit".into()])
        .tools(vec!["Read".into(), "Grep".into()])
        .mcp_servers(std::collections::HashMap::from([(
            "docs".to_string(),
            serde_json::from_value(
                serde_json::json!({"type": "stdio", "command": "docs", "args": ["-y"]}),
            )
            .unwrap(),
        )]))
        .mcp_servers_delivery(Delivery::Argv)
        .setting_sources(vec![
            crate::types::SettingSource::User,
            crate::types::SettingSource::Project,
        ])
        .strict_mcp_config(true)
        .permission_mode(PermissionMode::AcceptEdits)
        .allow_dangerously_skip_permissions(true)
        .fallback_model("fb")
        .include_hook_events(true)
        .include_partial_messages(true)
        .project_config_root("/root")
        .add_dirs(vec!["/a".into(), "-b".into()])
        .plugins(vec![
            plugin("local", "/p", None),
            plugin("local", "-q", Some(true)),
        ])
        .fork_session(true)
        .resume_session_at("m1")
        .resume_drops_turn("")
        .session_id("s1")
        .persist_session(false)
        .managed_settings(serde_json::json!({"b": 2, "2": true}))
        .extra_arg("x", None)
        .extra_arg("settings", Some("ignored".into()))
        .extra_arg("y", Some("-".into()))
        .extra_arg("z", Some("-v".into()))
        .extra_arg("7", Some("n".into()))
        .settings(r#"{"permissions":{"allow":["Read"]}}"#)
        .sandbox(sandbox(
            serde_json::json!({"enabled": true, "network": {"allowedDomains": ["a.com"]}}),
        ))
        .build();
    assert_eq!(
        flags_for(options),
        [
            "--max-thinking-tokens=2048",
            "--thinking-display=summarized",
            "--effort=high",
            "--max-turns=3",
            "--max-budget-usd=1e+21",
            "--task-budget=5000",
            "--model=m",
            "--agent=-agent",
            "--betas=context-1m-2025-08-07",
            r#"--json-schema={"1":1.5,"type":"object"}"#,
            "--debug-file=/tmp/d.log",
            "--permission-prompt-tool=stdio",
            "--permission-prompts=host",
            "--continue",
            "--resume=r1",
            "--allowedTools=Read,Skill(a),Skill(b),Skill(b)",
            "--disallowedTools=Write,Edit",
            "--tools=Read,Grep",
            "--mcp-config",
            r#"{"mcpServers":{"docs":{"type":"stdio","command":"docs","args":["-y"]}}}"#,
            "--setting-sources=user,project",
            "--strict-mcp-config",
            "--permission-mode=acceptEdits",
            "--allow-dangerously-skip-permissions",
            "--fallback-model=fb",
            "--include-hook-events",
            "--include-partial-messages",
            "--project-config-root=/root",
            "--add-dir=/a",
            "--add-dir=-b",
            "--plugin-dir=/p",
            "--plugin-dir-no-mcp=-q",
            "--fork-session",
            "--resume-session-at=m1",
            "--resume-drops-turn=",
            "--session-id=s1",
            "--no-session-persistence",
            "--managed-settings",
            r#"{"2":true,"b":2}"#,
            "--7",
            "n",
            "--x",
            "--settings",
            r#"{"permissions":{"allow":["Read"]},"sandbox":{"enabled":true,"network":{"allowedDomains":["a.com"]},"failIfUnavailable":true}}"#,
            "--y",
            "-",
            "--z=-v",
        ]
    );
}

#[test]
fn defaults_and_empty_values_follow_ts_truthiness() {
    assert!(flags_for(ClaudeAgentOptions::default()).is_empty());
    assert_eq!(
        flags_for(ClaudeAgentOptions::builder().debug(true).build()),
        ["--debug"]
    );
    let flags = flags_for(
        ClaudeAgentOptions::builder()
            .max_turns(0)
            .model("")
            .fallback_model("")
            .main_agent("")
            .resume("")
            .session_id("")
            .resume_session_at("")
            .permission_prompt_tool_name("")
            .settings("")
            .mcp_servers_config("")
            .debug_file("")
            .tools(Vec::new())
            .setting_sources(Vec::new())
            .plugin(plugin("local", "", None))
            .build(),
    );
    assert_eq!(flags, ["--tools=", "--setting-sources=", "--plugin-dir="]);
}

#[test]
fn thinking_flags_match_ts() {
    let thinking = |r#type, budget_tokens, display| {
        ClaudeAgentOptions::builder()
            .thinking(ThinkingConfig {
                r#type,
                budget_tokens,
                display,
            })
            .build()
    };
    let cases = [
        (
            thinking(
                ThinkingConfigType::Enabled,
                None,
                Some(ThinkingDisplay::Omitted),
            ),
            vec!["--thinking=adaptive", "--thinking-display=omitted"],
        ),
        (
            thinking(
                ThinkingConfigType::Disabled,
                None,
                Some(ThinkingDisplay::Omitted),
            ),
            vec!["--thinking=disabled"],
        ),
        (
            thinking(ThinkingConfigType::Adaptive, Some(5), None),
            vec!["--thinking=adaptive"],
        ),
        (
            ClaudeAgentOptions::builder().max_thinking_tokens(0).build(),
            vec!["--thinking=disabled"],
        ),
        (
            ClaudeAgentOptions::builder()
                .max_thinking_tokens(-1)
                .build(),
            vec!["--max-thinking-tokens=-1"],
        ),
        // `thinking` wins over `max_thinking_tokens`.
        (
            ClaudeAgentOptions {
                max_thinking_tokens: Some(0),
                ..thinking(
                    ThinkingConfigType::Adaptive,
                    None,
                    Some(ThinkingDisplay::Summarized),
                )
            },
            vec!["--thinking=adaptive", "--thinking-display=summarized"],
        ),
    ];
    for (options, expected) in cases {
        assert_eq!(flags_for(options), expected);
    }
}

// TS `vU` passes `continueConversation: sessionStore ? undefined : continue`:
// with a store the SDK resolves `continue` into `--resume` itself.
#[test]
fn session_store_keeps_continue_off_argv() {
    let flags = flags_for(
        ClaudeAgentOptions::builder()
            .continue_conversation(true)
            .session_store(crate::session_store::InMemorySessionStore::new())
            .build(),
    );
    assert_eq!(flags, ["--session-mirror"]);
}

// Expected settings: TS `EO` (0.3.353) run in node on the same inputs.
#[test]
fn sandbox_merge_matches_ts() {
    let merged = |settings: &str, sandbox_value: serde_json::Value| {
        let mut options = ClaudeAgentOptions::builder()
            .sandbox(sandbox(sandbox_value))
            .build();
        options.settings = Some(settings.to_string());
        let args = args_for(options);
        assert_eq!(args[args.len() - 2], "--settings");
        args[args.len() - 1].clone()
    };
    // The option's `allowedDomains` drops the settings' `network.allow` too,
    // and its `allowWrite` the settings' `filesystem.allow` (TS `Eft`). A
    // `deny` entry without `access` filters `allowRead` like `denyRead`.
    assert_eq!(
        merged(
            r#"{"sandbox":{"filesystem":{"denyRead":["/x"],"disabled":true,"allow":["/w"],"allowWrite":["/w2"],"allowRead":["/tmp/a/b","/tmp/a/*/c","/etc","rel",3]},"network":{"deniedDomains":["z.com"],"httpProxyPort":1,"trustGitOverSsh":true,"allow":["s.com"],"allowedDomains":["s2.com"],"ask":["q.com"]},"ripgrep":{"command":"rg","args":["-x"]},"limits":"network"},"2":0}"#,
            serde_json::json!({
                "enabled": true,
                "filesystem": {
                    "allowWrite": ["/o"],
                    "deny": [{"path": ["/TMP/A/**"]}, {"path": "/etc", "access": "write"}]
                },
                "network": {
                    "allowedDomains": ["o.com"],
                    "deniedDomains": ["z.com", "y.com"],
                    "ask": ["q.com", "r.com"]
                },
                "ripgrep": {"command": "rg2"},
            }),
        ),
        r#"{"2":0,"sandbox":{"filesystem":{"denyRead":["/x"],"allowRead":["/etc",3],"allowWrite":["/o"],"deny":[{"path":["/TMP/A/**"]},{"path":"/etc","access":"write"}]},"network":{"deniedDomains":["z.com","y.com"],"ask":["q.com","r.com"],"allowedDomains":["o.com"]},"ripgrep":{"command":"rg2"},"enabled":true,"failIfUnavailable":true}}"#
    );
    // 0.3.358: `filesystem.ask` paths filter `allowRead` like `deny`, and the
    // two `ask` lists are concatenated.
    assert_eq!(
        merged(
            r#"{"sandbox":{"filesystem":{"allowRead":["/tmp/a/b","/etc"],"ask":["/s"]}}}"#,
            serde_json::json!({"filesystem": {"ask": ["/tmp/a"]}})
        ),
        r#"{"sandbox":{"filesystem":{"allowRead":["/etc"],"ask":["/s","/tmp/a"]}}}"#
    );
    // `limits: "all"` restricts files; a restricting option without `limits`
    // drops the settings' `limits: "network"`.
    assert_eq!(
        merged(
            r#"{"sandbox":{"limits":"network","filesystem":{"disabled":true}}}"#,
            serde_json::json!({"limits": "all"})
        ),
        r#"{"sandbox":{"limits":"all","filesystem":{}}}"#
    );
    assert_eq!(
        merged(
            r#"{"sandbox":{"limits":"network"}}"#,
            serde_json::json!({"credentials": {"preset": "standard"}})
        ),
        r#"{"sandbox":{"credentials":{"preset":"standard"}}}"#
    );
    // A network `allow` list restricts the network: the proxy ports go.
    assert_eq!(
        merged(
            r#"{"sandbox":{"network":{"httpProxyPort":1}}}"#,
            serde_json::json!({"network": {"allow": ["a.com"]}})
        ),
        r#"{"sandbox":{"network":{"allow":["a.com"]}}}"#
    );
    // A `failIfUnavailable` the settings give is kept.
    assert_eq!(
        merged(
            r#"{"sandbox":{"failIfUnavailable":false}}"#,
            serde_json::json!({"enabled": true})
        ),
        r#"{"sandbox":{"failIfUnavailable":false,"enabled":true}}"#
    );

    let failing = |settings: &str| {
        let mut options = ClaudeAgentOptions::builder()
            .sandbox(sandbox(serde_json::json!({"enabled": false})))
            .build();
        options.settings = Some(settings.to_string());
        error_for(options)
    };
    assert_eq!(
        failing("/path/settings.json"),
        "Cannot use both a settings file path and the sandbox option. Include the sandbox configuration in your settings file instead."
    );
    assert_eq!(
        failing(" {oops} "),
        "Invalid JSON provided to the settings option."
    );
}

#[test]
fn settings_delivered_in_initialize_leave_extra_args_settings_alone() {
    let options = ClaudeAgentOptions::builder()
        .settings(r#"{"a":1}"#)
        .settings_delivery(Delivery::Initialize)
        .sandbox(sandbox(serde_json::json!({"enabled": true})))
        .extra_arg("settings", Some("/f.json".into()))
        .build();
    let delivered = super::delivery::init_deliveries(&TransportOptions::from(&options)).settings;
    assert_eq!(
        serde_json::Value::Object(delivered.unwrap()),
        serde_json::json!({"a": 1, "sandbox": {"enabled": true, "failIfUnavailable": true}})
    );
    assert_eq!(
        flags_for(options),
        [
            "--await-initialize",
            "--initialize-fields=settings",
            "--settings",
            "/f.json"
        ]
    );
}

#[test]
fn plugin_type_is_checked_only_on_argv() {
    let remote = || ClaudeAgentOptions::builder().plugin(plugin("remote", "/r", None));
    assert_eq!(
        error_for(remote().build()),
        "Unsupported plugin type: remote"
    );
    assert_eq!(
        flags_for(remote().plugin_delivery(Delivery::Initialize).build()),
        ["--await-initialize"]
    );
}

// Messages: TS `ydt`.
#[test]
fn skill_names_are_validated() {
    // Message, and the TS `Ee` `telemetryMessage` (`None`: a plain `Error`).
    let cases: &[(&str, &str, Option<&str>)] = &[
        ("", "Skill names must be non-empty strings.", None),
        ("\u{feff}", "Skill names must be non-empty strings.", None),
        (" a", "Invalid skill name \" a\": leading or trailing whitespace is not allowed \u{2014} the Skill tool trims the invoked name, so a padded rule can never match. Remove the padding.", Some("skill name with surrounding whitespace rejected")),
        ("\u{feff}a", "leading or trailing whitespace", Some("skill name with surrounding whitespace rejected")),
        ("a(b)", "Invalid skill name \"a(b)\": parentheses, commas, and control characters are not allowed in skill names. Skill names match the skill's directory name (or 'plugin:skill' for plugin-qualified skills); rename the skill if its directory name contains these characters.", Some("invalid skill name rejected")),
        ("a\u{85}", "parentheses, commas, and control characters", Some("invalid skill name rejected")),
        ("*", "Invalid skill name '*': use skills: 'all' to enable every skill.", None),
        ("x__*", "Invalid skill name \"x__*\": wildcard-suffix names are not allowed; list each skill by its exact name.", Some("wildcard-suffix skill name rejected")),
        ("p:*", "wildcard-suffix", Some("wildcard-suffix skill name rejected")),
        ("/a", "Invalid skill name \"/a\": skill names may not start with '/'. Skills are invoked as slash commands, but the skills option takes the skill's canonical name \u{2014} the directory name, or 'plugin:skill'.", Some("skill name with leading slash rejected")),
        ("a\\\\b", "Invalid skill name \"a\\\\\\\\b\": consecutive backslashes are not allowed \u{2014} the permission-rule parser collapses escaped backslashes, so the rule would name a different skill. Rename the skill.", Some("skill name with consecutive backslashes rejected")),
        ("a\\", "Invalid skill name \"a\\\\\": names may not end with an unpaired backslash.", Some("skill name with unpaired trailing backslash rejected")),
    ];
    for (name, message, telemetry) in cases {
        let options = ClaudeAgentOptions::builder()
            .skills(vec![name.to_string()])
            .build();
        let err = build_cli_args(&TransportOptions::from(&options)).expect_err("argv should fail");
        assert!(err.to_string().contains(message), "{name:?}: {err}");
        assert_eq!(err.telemetry_message(), *telemetry, "{name:?}");
    }
    // Allowed: an inner BOM or a space, as TS.
    for name in ["a\u{feff}b", "a b", "plugin:skill"] {
        let options = ClaudeAgentOptions::builder()
            .skills(vec![name.to_string()])
            .build();
        assert!(
            build_cli_args(&TransportOptions::from(&options)).is_ok(),
            "{name:?}"
        );
    }
}

// TS `vU` / `buildInitializeRequest`: every system prompt but the Rust-only
// file form goes in initialize, never on argv.
#[test]
fn system_prompt_goes_in_initialize() {
    use crate::types::{SystemPromptCustom, SystemPromptFile, SystemPromptPreset};
    let sent = |options: &ClaudeAgentOptions| {
        let fields = super::control::ControlCallbacks::from_options(options).initialize_fields;
        assert!(!args_for(options.clone())
            .iter()
            .any(|a| a.contains("system-prompt")));
        (
            fields.get("systemPrompt").cloned(),
            fields.get("appendSystemPrompt").cloned(),
        )
    };
    let json = |v: serde_json::Value| Some(v);
    assert_eq!(
        sent(&ClaudeAgentOptions::default()),
        (json(serde_json::json!([""])), None)
    );
    assert_eq!(
        sent(&ClaudeAgentOptions::builder().system_prompt("sys").build()),
        (json(serde_json::json!(["sys"])), None)
    );
    assert_eq!(
        sent(
            &ClaudeAgentOptions::builder()
                .system_prompt_config(vec!["a".to_string(), "b".to_string()])
                .build()
        ),
        (json(serde_json::json!(["a", "b"])), None)
    );
    let preset = |append: Option<&str>| SystemPromptPreset {
        r#type: "preset".to_string(),
        preset: "claude_code".to_string(),
        append: append.map(str::to_string),
        exclude_dynamic_sections: Some(true),
        snapshot: None,
    };
    let options = ClaudeAgentOptions::builder()
        .system_prompt_preset(preset(Some("")))
        .build();
    assert_eq!(sent(&options), (None, json(serde_json::json!(""))));
    assert_eq!(
        sent(
            &ClaudeAgentOptions::builder()
                .system_prompt_preset(preset(None))
                .build()
        ),
        (None, None)
    );

    // The setters are exclusive; the file form stays on argv.
    let options = ClaudeAgentOptions::builder()
        .system_prompt_preset(preset(Some("x")))
        .system_prompt_file(SystemPromptFile {
            r#type: "file".to_string(),
            path: "/p.md".to_string(),
        })
        .build();
    assert_eq!(options.exclude_dynamic_sections(), None);
    let fields = super::control::ControlCallbacks::from_options(&options).initialize_fields;
    assert!(!fields.contains_key("systemPrompt") && !fields.contains_key("appendSystemPrompt"));
    assert_eq!(flags_for(options), ["--system-prompt-file", "/p.md"]);

    let options = ClaudeAgentOptions::builder()
        .system_prompt_file(SystemPromptFile {
            r#type: "file".to_string(),
            path: "/p.md".to_string(),
        })
        .system_prompt_custom(SystemPromptCustom::new("be terse").with_snapshot(false))
        .build();
    assert!(options.system_prompt_file.is_none());
    assert_eq!(options.system_prompt_snapshot(), Some(false));
    assert_eq!(
        sent(&options),
        (json(serde_json::json!(["be terse"])), None)
    );
}

#[test]
fn serializes_mcp_servers_raw_config() {
    let json_config = r#"{"mcpServers":{"server":{"type":"stdio","command":"test"}}}"#;
    let args = args_for(
        ClaudeAgentOptions::builder()
            .mcp_servers_config(json_config)
            .build(),
    );

    assert_eq!(
        args.windows(2)
            .find(|window| window[0] == "--mcp-config")
            .map(|window| window[1].as_str()),
        Some(json_config)
    );

    let path = "/path/to/mcp-config.json";
    let args = args_for(
        ClaudeAgentOptions::builder()
            .mcp_servers_config(path)
            .build(),
    );
    assert_eq!(
        args.windows(2)
            .find(|window| window[0] == "--mcp-config")
            .map(|window| window[1].as_str()),
        Some(path)
    );
}

#[test]
fn verbatim_prompts_stamps_client_composed() {
    let message = serde_json::json!({
        "type": "user",
        "session_id": "",
        "message": {"role": "user", "content": "hi"},
        "parent_tool_use_id": null,
        "client_composed": false,
    });
    let off = ClaudeAgentOptions::builder().build();
    assert_eq!(off.stamp_user_message(message.clone()), message);

    let on = ClaudeAgentOptions::builder().verbatim_prompts(true).build();
    let stamped = on.stamp_user_message(message);
    assert_eq!(stamped["client_composed"], true);
    assert_eq!(stamped["message"]["content"], "hi");
}

fn tools_preset() -> crate::types::ToolsPreset {
    crate::types::ToolsPreset {
        r#type: "preset".to_string(),
        preset: "claude_code".to_string(),
    }
}

#[test]
fn tools_and_tools_preset_are_last_write_wins() {
    let args = args_for(
        ClaudeAgentOptions::builder()
            .tools_preset(tools_preset())
            .tools(vec!["Read".to_string()])
            .build(),
    );
    assert!(args.iter().any(|a| a == "--tools=Read"), "{args:?}");

    let args = args_for(
        ClaudeAgentOptions::builder()
            .tools(vec!["Read".to_string()])
            .tools_preset(tools_preset())
            .build(),
    );
    let tools: Vec<_> = args.iter().filter(|a| a.starts_with("--tools")).collect();
    assert_eq!(tools, ["--tools=default"]);
}

fn mcp_config_values(args: &[String]) -> Vec<String> {
    args.windows(2)
        .filter(|window| window[0] == "--mcp-config")
        .map(|window| window[1].clone())
        .collect()
}

fn mcp_server_names(config: &str) -> Vec<String> {
    let value: serde_json::Value = serde_json::from_str(config).expect("json config");
    let mut names: Vec<String> = value["mcpServers"]
        .as_object()
        .expect("mcpServers")
        .keys()
        .cloned()
        .collect();
    names.sort();
    names
}

fn external_servers() -> std::collections::HashMap<String, crate::types::MCPServerConfig> {
    let config: crate::types::MCPServerConfig =
        serde_json::from_value(serde_json::json!({"command": "docs-server"})).expect("config");
    std::collections::HashMap::from([("docs".to_string(), config)])
}

/// The in-process server names sent in initialize.
fn sdk_names(options: &ClaudeAgentOptions) -> Option<Vec<String>> {
    super::delivery::init_deliveries(&TransportOptions::from(options)).sdk_mcp_servers
}

// As TS: in-process servers are named in initialize, whatever the MCP
// delivery, and never on `--mcp-config`.
#[test]
fn sdk_mcp_server_survives_later_mcp_servers_map() {
    let options = ClaudeAgentOptions::builder()
        .sdk_mcp_server("local", crate::mcp::SimpleMCPServer::new("local"))
        .mcp_servers(external_servers())
        .mcp_servers_delivery(crate::types::Delivery::Argv)
        .build();
    assert_eq!(sdk_names(&options), Some(vec!["local".to_string()]));
    let configs = mcp_config_values(&args_for(options));
    assert_eq!(configs.len(), 1);
    assert_eq!(mcp_server_names(&configs[0]), vec!["docs"]);
}

#[test]
fn sdk_mcp_server_is_sent_alongside_mcp_servers_config_in_either_order() {
    for options in [
        ClaudeAgentOptions::builder()
            .sdk_mcp_server("local", crate::mcp::SimpleMCPServer::new("local"))
            .mcp_servers_config("/path/mcp.json")
            .build(),
        ClaudeAgentOptions::builder()
            .mcp_servers_config("/path/mcp.json")
            .sdk_mcp_server("local", crate::mcp::SimpleMCPServer::new("local"))
            .build(),
    ] {
        assert_eq!(sdk_names(&options), Some(vec!["local".to_string()]));
        let configs = mcp_config_values(&args_for(options));
        assert_eq!(configs, vec!["/path/mcp.json".to_string()]);
    }
}

#[test]
fn external_mcp_server_with_same_name_replaces_sdk_server() {
    let mut servers = external_servers();
    let docs = servers.remove("docs").unwrap();
    let options = ClaudeAgentOptions::builder()
        .sdk_mcp_server("local", crate::mcp::SimpleMCPServer::new("local"))
        .mcp_servers(std::collections::HashMap::from([(
            "local".to_string(),
            docs,
        )]))
        .mcp_servers_delivery(crate::types::Delivery::Argv)
        .build();
    assert!(options.sdk_mcp_servers.is_empty());
    let configs = mcp_config_values(&args_for(options));
    let value: serde_json::Value = serde_json::from_str(&configs[0]).unwrap();
    assert_eq!(value["mcpServers"]["local"]["command"], "docs-server");
}

// TS `vU`/`nU`: launch fields delivered in initialize leave argv. Expected
// values: the copied TS run in node on the same options.
#[test]
fn launch_fields_in_initialize_leave_argv() {
    use serde_json::json;
    let fields = |options: &ClaudeAgentOptions| {
        super::control::ControlCallbacks::from_options(options).initialize_fields
    };
    let options = ClaudeAgentOptions::builder()
        .disallowed_tools(vec!["Write".into(), "Edit".into()])
        .disallowed_tools_delivery(Delivery::Initialize)
        .add_dir("/a")
        .additional_directories_delivery(Delivery::Initialize)
        .managed_settings(json!({"b": 2}))
        .managed_settings_delivery(Delivery::Initialize)
        .build();
    let sent = fields(&options);
    assert_eq!(sent["managedSettings"], json!({"b": 2}));
    assert_eq!(sent["disallowedTools"], json!(["Write", "Edit"]));
    assert_eq!(sent["additionalDirectories"], json!(["/a"]));
    assert_eq!(
        flags_for(options),
        [
            "--await-initialize",
            "--initialize-fields=disallowedTools,additionalDirectories",
            "--managed-settings-in-initialize"
        ]
    );

    // A plugin the organization requires also goes in initialize and stays
    // on argv, except for a remote session (`sdk-url`).
    let required = SDKPluginConfig {
        required_by_organization: Some(true),
        ..plugin("local", "/p", None)
    };
    let options = ClaudeAgentOptions::builder()
        .plugin(required.clone())
        .plugin(plugin("local", "/q", None))
        .build();
    assert_eq!(
        fields(&options)["plugins"],
        json!([{"type": "local", "path": "/p", "requiredByOrganization": true}])
    );
    assert_eq!(
        flags_for(options),
        ["--await-initialize", "--plugin-dir=/p", "--plugin-dir=/q"]
    );
    let options = ClaudeAgentOptions::builder()
        .plugin(required)
        .extra_arg("sdk-url", Some("wss://x".into()))
        .build();
    assert!(!fields(&options).contains_key("plugins"));
    assert_eq!(
        flags_for(options),
        ["--plugin-dir=/p", "--sdk-url", "wss://x"]
    );

    // `workload` replaces an `extra_args` one in its place.
    let options = ClaudeAgentOptions::builder()
        .extra_arg("workload", Some("w0".into()))
        .extra_arg("x", None)
        .workload("batch")
        .build();
    assert_eq!(flags_for(options), ["--workload", "batch", "--x"]);
}
