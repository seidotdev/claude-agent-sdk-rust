//! The `Query` control methods of `ClaudeAgentClient`: the request each one
//! writes and how its answer decodes (TS `Query` in sdk.d.ts 0.3.350).

mod support;

use sei_claude_agent_sdk::{
    ClaudeAgentClient, ClaudeAgentOptions, ContextUsageCategoryId, ContextUsageCategoryKind,
    ContextUsageDetail, McpPermissionModeOverride, PermissionMode, PermissionResult,
    ReadFileEncoding, ReloadPluginsOptions, SDKPluginConfig, SetMcpServersOptions,
    SettingsUpdateSource, ThinkingDisplayOverride, UserDialogResult,
};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use support::MockTransport;

/// A connected client whose transport answers `subtype` with `response`
/// (the inner `response` object) and every other request with `{}`.
async fn connected(subtype: &str, response: Value) -> (ClaudeAgentClient, MockTransport) {
    let transport = MockTransport::new();
    answer(&transport, subtype, response);
    transport.lock().auto_control_responses = true;
    let mut client =
        ClaudeAgentClient::with_transport(ClaudeAgentOptions::default(), transport.boxed())
            .unwrap();
    client.connect().await.unwrap();
    (client, transport)
}

fn answer(transport: &MockTransport, subtype: &str, response: Value) {
    transport.lock().canned.insert(
        subtype.to_string(),
        json!({"subtype": "success", "response": response}),
    );
}

/// The `request` of the last control request written.
fn last_request(transport: &MockTransport) -> Value {
    transport
        .lock()
        .writes_of("control_request")
        .last()
        .unwrap()["request"]
        .clone()
}

#[tokio::test]
async fn interrupt_returns_the_receipt_or_none() {
    let (client, transport) = connected(
        "interrupt",
        json!({"still_queued": ["u1", 2], "cancelled": ["u2"]}),
    )
    .await;
    let receipt = client.interrupt().await.unwrap().unwrap();
    assert_eq!(last_request(&transport), json!({"subtype": "interrupt"}));
    assert_eq!(receipt.still_queued, vec!["u1"]);
    assert_eq!(receipt.cancelled, Some(vec!["u2".to_string()]));

    // A CLI without `interrupt_receipt_v1`.
    answer(&transport, "interrupt", json!({}));
    assert!(client.interrupt().await.unwrap().is_none());
}

#[tokio::test]
async fn set_permission_mode_returns_the_mode_in_effect() {
    let (client, transport) = connected("set_permission_mode", json!({"mode": "manual"})).await;
    let mode = client
        .set_permission_mode(PermissionMode::AcceptEdits)
        .await
        .unwrap();
    assert_eq!(
        last_request(&transport),
        json!({"subtype": "set_permission_mode", "mode": "acceptEdits"})
    );
    assert_eq!(mode, Some(PermissionMode::Default));

    answer(
        &transport,
        "set_permission_mode",
        json!({"mode": "nonsense"}),
    );
    assert_eq!(
        client
            .set_permission_mode(PermissionMode::Plan)
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn set_mcp_permission_mode_override_sends_mode_and_returns_warning() {
    let (client, transport) = connected(
        "set_mcp_permission_mode_override",
        json!({"warning": "no server named srv"}),
    )
    .await;
    let warning = client
        .set_mcp_permission_mode_override("srv", Some(McpPermissionModeOverride::Auto))
        .await
        .unwrap();
    assert_eq!(
        last_request(&transport),
        json!({"subtype": "set_mcp_permission_mode_override", "serverName": "srv", "mode": "auto"})
    );
    assert_eq!(warning.as_deref(), Some("no server named srv"));

    answer(&transport, "set_mcp_permission_mode_override", json!({}));
    let warning = client
        .set_mcp_permission_mode_override("srv", None)
        .await
        .unwrap();
    assert!(last_request(&transport)["mode"].is_null());
    assert!(warning.is_none());
}

#[tokio::test]
async fn set_max_thinking_tokens_keeps_clears_or_sets_the_display() {
    let (client, transport) = connected("set_max_thinking_tokens", json!({})).await;
    client
        .set_max_thinking_tokens(Some(1024), None)
        .await
        .unwrap();
    assert_eq!(
        last_request(&transport),
        json!({"subtype": "set_max_thinking_tokens", "max_thinking_tokens": 1024})
    );
    client
        .set_max_thinking_tokens(None, Some(None))
        .await
        .unwrap();
    assert_eq!(
        last_request(&transport),
        json!({"subtype": "set_max_thinking_tokens", "max_thinking_tokens": null, "thinking_display": null})
    );
    client
        .set_max_thinking_tokens(Some(0), Some(Some(ThinkingDisplayOverride::Highlights)))
        .await
        .unwrap();
    assert_eq!(last_request(&transport)["thinking_display"], "highlights");
}

#[tokio::test]
async fn apply_flag_settings_sends_the_settings() {
    let (client, transport) = connected("apply_flag_settings", json!({})).await;
    let settings = json!({"effortLevel": "max", "model": null});
    client
        .apply_flag_settings(settings.as_object().unwrap().clone())
        .await
        .unwrap();
    assert_eq!(
        last_request(&transport),
        json!({"subtype": "apply_flag_settings", "settings": settings})
    );
}

#[tokio::test]
async fn update_settings_sends_source_and_settings() {
    let (client, transport) = connected("update_settings", json!({})).await;
    let settings = json!({"outputStyle": "Explanatory"});
    client
        .update_settings(
            SettingsUpdateSource::LocalSettings,
            settings.as_object().unwrap().clone(),
        )
        .await
        .unwrap();
    assert_eq!(
        last_request(&transport),
        json!({"subtype": "update_settings", "source": "localSettings", "settings": settings})
    );
}

#[tokio::test]
async fn init_accessors_decode_the_initialize_response_and_track_commands_changed() {
    let transport = MockTransport::new();
    transport.lock().init_response = Some(json!({
        "commands": [{"name": "review", "description": "Review", "argumentHint": "<pr>", "builtin": true}],
        "agents": [{"name": "Explore", "description": "Search", "model": "haiku"}],
        "output_style": "default",
        "available_output_styles": ["default"],
        "models": [{"value": "sonnet", "displayName": "Sonnet", "description": "d", "supportsEffort": true, "supportedEffortLevels": ["low", "max"]}],
        "account": {"email": "a@example.com", "apiProvider": "firstParty"},
        "hooks_applied": true
    }));
    let mut client =
        ClaudeAgentClient::with_transport(ClaudeAgentOptions::default(), transport.boxed())
            .unwrap();
    client.connect().await.unwrap();

    let init = client.initialization_result().await.unwrap();
    assert_eq!(init.extra["hooks_applied"], true);
    assert_eq!(init.available_output_styles, vec!["default"]);
    let models = client.supported_models().await.unwrap();
    assert_eq!(models[0].display_name, "Sonnet");
    assert_eq!(models[0].supported_effort_levels.as_ref().unwrap().len(), 2);
    assert_eq!(
        client.supported_agents().await.unwrap()[0].model.as_deref(),
        Some("haiku")
    );
    let account = client.account_info().await.unwrap();
    assert_eq!(account.email.as_deref(), Some("a@example.com"));
    assert_eq!(account.api_provider.as_deref(), Some("firstParty"));
    let commands = client.supported_commands().await.unwrap();
    assert_eq!(commands[0].argument_hint, "<pr>");
    assert_eq!(commands[0].builtin, Some(true));

    transport.push(json!({
        "type": "system", "subtype": "commands_changed", "session_id": "s", "uuid": "u",
        "commands": [{"name": "deploy", "description": "Deploy", "argumentHint": ""}]
    }));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while client.supported_commands().await.unwrap()[0].name != "deploy" {
        assert!(
            tokio::time::Instant::now() < deadline,
            "commands_changed not applied"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // The first initialize response is kept.
    assert_eq!(
        client.initialization_result().await.unwrap().commands[0].name,
        "review"
    );
    // TS keeps answering both after `close`.
    client.disconnect().await.unwrap();
    assert_eq!(
        client.initialization_result().await.unwrap().commands[0].name,
        "review"
    );
    assert_eq!(client.supported_commands().await.unwrap()[0].name, "deploy");
}

/// TS `cleanup` rejects an initialize still waiting for its answer with
/// `uU`, and `initializationResult()` keeps that rejection.
#[tokio::test]
async fn disconnect_before_the_initialize_answer_fails_the_getters_with_ts_text() {
    let transport = MockTransport::new();
    transport.lock().init_response = None;
    let mut client =
        ClaudeAgentClient::with_transport(ClaudeAgentOptions::default(), transport.boxed())
            .unwrap();
    client.connect().await.unwrap();
    client.disconnect().await.unwrap();
    let error = tokio::time::timeout(Duration::from_secs(5), client.initialization_result())
        .await
        .expect("settled at close")
        .unwrap_err();
    assert_eq!(error.to_string(), "Query closed before response received");
}

#[tokio::test]
async fn get_context_usage_sends_detail() {
    let (client, transport) = connected(
        "get_context_usage",
        json!({
            "categories": [
                {"id": "free_space", "name": "Free space", "tokens": 90, "color": "gray", "kind": "free"},
                {"id": "future_row", "name": "New", "tokens": 1, "color": "red", "kind": "used"},
                {"name": "Messages", "tokens": 9, "kind": "used", "isDeferred": false}
            ],
            "totalTokens": 10, "maxTokens": 100, "rawMaxTokens": 100,
            "percentage": 10.0, "model": "m", "isAutoCompactEnabled": true,
            "memoryFiles": [], "mcpTools": [], "agents": [], "gridRows": [],
            "apiUsage": {"input_tokens": 3}
        }),
    )
    .await;
    let usage = client
        .get_context_usage(Some(ContextUsageDetail::Summary))
        .await
        .unwrap();
    assert_eq!(
        last_request(&transport),
        json!({"subtype": "get_context_usage", "detail": "summary"})
    );
    assert_eq!(usage.total_tokens, 10);
    let ids: Vec<_> = usage.categories.iter().map(|c| c.id.clone()).collect();
    assert_eq!(
        ids,
        [
            Some(ContextUsageCategoryId::FreeSpace),
            Some(ContextUsageCategoryId::Other("future_row".to_string())),
            None
        ]
    );
    // TS returns the answer as is: a row without `color` and keys this
    // crate does not name survive.
    assert_eq!(
        usage.categories[2].kind,
        Some(ContextUsageCategoryKind::Used)
    );
    assert_eq!(usage.categories[2].color, None);
    assert_eq!(usage.extra["apiUsage"], json!({"input_tokens": 3}));
    client.get_context_usage(None).await.unwrap();
    assert_eq!(
        last_request(&transport),
        json!({"subtype": "get_context_usage"})
    );
}

#[tokio::test]
async fn usage_experimental_sends_get_usage() {
    let (client, transport) = connected(
        "get_usage",
        json!({"rate_limits_available": false, "rate_limits": null}),
    )
    .await;
    let usage = client
        .usage_experimental_may_change_do_not_rely_on_this_api_yet(true)
        .await
        .unwrap();
    assert_eq!(
        last_request(&transport),
        json!({"subtype": "get_usage", "skip_behaviors": true})
    );
    assert_eq!(usage["rate_limits_available"], false);
}

#[tokio::test]
async fn read_file_decodes_the_answer_and_maps_errors_to_none() {
    let (client, transport) = connected(
        "read_file",
        json!({"contents": "aGk=", "absPath": "/w/a.png", "encoding": "base64"}),
    )
    .await;
    let file = client
        .read_file("a.png", Some(10), Some(ReadFileEncoding::Base64))
        .await
        .unwrap();
    assert_eq!(
        last_request(&transport),
        json!({"subtype": "read_file", "path": "a.png", "max_bytes": 10, "encoding": "base64"})
    );
    assert_eq!(file.abs_path, "/w/a.png");
    assert_eq!(file.encoding.as_deref(), Some("base64"));

    // TS returns the answer unchecked; one that does not decode is kept.
    transport.lock().canned.insert(
        "read_file".into(),
        json!({"subtype": "success", "response": {"contents": 7, "absPath": "/w/b"}}),
    );
    let odd = client.read_file("b", None, None).await.unwrap();
    assert_eq!(odd.extra["contents"], 7);

    transport.lock().canned.insert(
        "read_file".into(),
        json!({"subtype": "error", "error": "permission denied"}),
    );
    assert!(client.read_file("secret", None, None).await.is_none());
    assert_eq!(
        last_request(&transport),
        json!({"subtype": "read_file", "path": "secret"})
    );
}

#[tokio::test]
async fn reload_plugins_sends_options_and_surfaces_the_busy_code() {
    let (client, transport) = connected(
        "reload_plugins",
        json!({
            "commands": [], "agents": [],
            "plugins": [{"name": "p", "path": "/p", "version": "1.0"}],
            "mcpServers": [{"name": "s", "status": "connected"}],
            "error_count": 0, "held": true,
            "cache_impact": {"mcp_servers_added": ["plugin:p:s"], "mcp_servers_removed": [], "lsp_tool_change": null}
        }),
    )
    .await;
    let reloaded = client
        .reload_plugins(ReloadPluginsOptions {
            hold_on_cache_impact: true,
            add_plugins: vec![SDKPluginConfig {
                r#type: "local".into(),
                path: "/p".into(),
                skip_mcp_discovery: None,
                required_by_organization: None,
            }],
            refuse_if_busy: true,
        })
        .await
        .unwrap();
    assert_eq!(
        last_request(&transport),
        json!({
            "subtype": "reload_plugins",
            "hold_on_cache_impact": true,
            "add_plugins": [{"type": "local", "path": "/p"}],
            "refuse_if_busy": true
        })
    );
    assert_eq!(reloaded.held, Some(true));
    assert_eq!(reloaded.plugins[0].version.as_deref(), Some("1.0"));
    assert_eq!(reloaded.mcp_servers[0].name, "s");

    client
        .reload_plugins(ReloadPluginsOptions::default())
        .await
        .unwrap();
    assert_eq!(
        last_request(&transport),
        json!({"subtype": "reload_plugins"})
    );

    transport.lock().canned.insert(
        "reload_plugins".into(),
        json!({"subtype": "error", "error": "session is busy", "error_code": "reload_plugins_busy"}),
    );
    let error = client
        .reload_plugins(ReloadPluginsOptions::default())
        .await
        .unwrap_err();
    assert_eq!(error.error_code(), Some("reload_plugins_busy"));
    assert!(error.to_string().contains("session is busy"), "{error}");
}

#[tokio::test]
async fn reload_skills_and_output_styles_decode() {
    let (client, transport) = connected(
        "reload_skills",
        json!({"skills": [{"name": "s", "description": "d", "argumentHint": ""}]}),
    )
    .await;
    assert_eq!(client.reload_skills().await.unwrap().skills[0].name, "s");
    assert_eq!(
        last_request(&transport),
        json!({"subtype": "reload_skills"})
    );

    answer(
        &transport,
        "reload_output_styles",
        json!({"available_output_styles": ["default", "mine"]}),
    );
    let styles = client.reload_output_styles().await.unwrap();
    assert_eq!(
        last_request(&transport),
        json!({"subtype": "reload_output_styles"})
    );
    assert_eq!(styles.available_output_styles, vec!["default", "mine"]);
}

#[tokio::test]
async fn rewind_files_sends_dry_run_and_returns_the_result() {
    let (client, transport) = connected(
        "rewind_files",
        json!({"canRewind": true, "filesChanged": ["a.rs"], "insertions": 3, "deletions": 1}),
    )
    .await;
    let result = client.rewind_files("msg-1", Some(true)).await.unwrap();
    assert_eq!(
        last_request(&transport),
        json!({"subtype": "rewind_files", "user_message_id": "msg-1", "dry_run": true})
    );
    assert!(result.can_rewind);
    assert_eq!(result.files_changed, Some(vec!["a.rs".to_string()]));
    assert_eq!(result.insertions, Some(3));

    // TS sends `dryRun` as given and leaves it out when unset.
    client.rewind_files("msg-1", Some(false)).await.unwrap();
    assert_eq!(last_request(&transport)["dry_run"], false);
    client.rewind_files("msg-1", None).await.unwrap();
    assert!(last_request(&transport).get("dry_run").is_none());
}

#[tokio::test]
async fn seed_read_state_sends_path_and_mtime() {
    let (client, transport) = connected("seed_read_state", json!({})).await;
    client
        .seed_read_state("/w/a.rs", 1_700_000_000_123)
        .await
        .unwrap();
    assert_eq!(
        last_request(&transport),
        json!({"subtype": "seed_read_state", "path": "/w/a.rs", "mtime": 1_700_000_000_123u64})
    );
}

#[tokio::test]
async fn read_mcp_resource_decodes_contents() {
    let (client, transport) = connected(
        "mcp_read_resource",
        json!({"contents": [{"uri": "ui://w", "mimeType": "text/html", "text": "<p>", "_meta": {"ui": {}}}]}),
    )
    .await;
    let resource = client.read_mcp_resource("srv", "ui://w").await.unwrap();
    assert_eq!(
        last_request(&transport),
        json!({"subtype": "mcp_read_resource", "serverName": "srv", "uri": "ui://w"})
    );
    let item = &resource.contents[0];
    assert_eq!(item.mime_type.as_deref(), Some("text/html"));
    assert!(item.meta.as_ref().unwrap().contains_key("ui"));
}

#[tokio::test]
async fn background_tasks_defaults_to_true() {
    let (client, transport) = connected("background_tasks", json!({})).await;
    assert!(client.background_tasks(None).await.unwrap());
    assert_eq!(
        last_request(&transport),
        json!({"subtype": "background_tasks"})
    );
    answer(
        &transport,
        "background_tasks",
        json!({"backgrounded": false}),
    );
    assert!(!client
        .background_tasks(Some("toolu_1".into()))
        .await
        .unwrap());
    assert_eq!(
        last_request(&transport),
        json!({"subtype": "background_tasks", "tool_use_id": "toolu_1"})
    );
}

#[tokio::test]
async fn dropping_a_control_call_sends_control_cancel_request() {
    let transport = MockTransport::new();
    let mut client =
        ClaudeAgentClient::with_transport(ClaudeAgentOptions::default(), transport.boxed())
            .unwrap();
    client.connect().await.unwrap();
    // Never answered: no timeout, as TS; the caller gives up.
    let gave_up = tokio::time::timeout(Duration::from_millis(50), client.reload_skills()).await;
    assert!(gave_up.is_err());
    let request_id = transport
        .lock()
        .writes_of("control_request")
        .last()
        .unwrap()["request_id"]
        .clone();
    transport
        .wait_until("cancel", |s| {
            s.writes_of("control_cancel_request")
                .iter()
                .any(|w| w["request_id"] == request_id)
        })
        .await;
}

fn permission_request(id: &str) -> Value {
    json!({
        "request_id": id,
        "request": {
            "subtype": "can_use_tool",
            "tool_name": "Bash",
            "input": {"command": "pwd"},
            "permission_suggestions": []
        }
    })
}

/// A client whose `can_use_tool` counts calls and waits for `release`;
/// `dropped` is set when a callback future is dropped unfinished.
async fn blocked_permission_client(
    transport: &MockTransport,
    calls: Arc<AtomicUsize>,
    release: Arc<tokio::sync::Notify>,
    dropped: Arc<AtomicBool>,
) -> ClaudeAgentClient {
    struct SetOnDrop(Arc<AtomicBool>, bool);
    impl Drop for SetOnDrop {
        fn drop(&mut self) {
            if !self.1 {
                self.0.store(true, Ordering::SeqCst);
            }
        }
    }
    let options = ClaudeAgentOptions::builder()
        .can_use_tool(move |_, _, _| {
            let (calls, release, dropped) = (calls.clone(), release.clone(), dropped.clone());
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                let mut guard = SetOnDrop(dropped, false);
                release.notified().await;
                guard.1 = true;
                Ok(PermissionResult::allow())
            }
        })
        .build();
    let mut client = ClaudeAgentClient::with_transport(options, transport.boxed()).unwrap();
    client.connect().await.unwrap();
    let mut first = permission_request("perm-1");
    first["type"] = json!("control_request");
    transport.push(first);
    // `reinitialize_with_replay` answers the next initialize.
    transport.lock().init_response = None;
    client
}

/// `reinitialize`, answered with the CLI's replay of `replay` (beside the
/// inner `response`, as the CLI sends it).
async fn reinitialize_with_replay(
    client: &mut ClaudeAgentClient,
    transport: &MockTransport,
    replay: Value,
) -> sei_claude_agent_sdk::InitializationResult {
    let initialize_ids = |s: &support::MockState| {
        s.writes_of("control_request")
            .into_iter()
            .filter(|w| w["request"]["subtype"] == "initialize")
            .map(|w| w["request_id"].clone())
            .collect::<Vec<_>>()
    };
    let respond = async {
        transport
            .wait_until("reinitialize", |s| initialize_ids(s).len() == 2)
            .await;
        let id = initialize_ids(&transport.lock())[1].clone();
        transport.push(json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": id,
                "response": {"commands": [], "output_style": "fresh"},
                "pending_permission_requests": [replay]
            }
        }));
    };
    let (result, ()) = tokio::join!(client.reinitialize(), respond);
    result.unwrap()
}

#[tokio::test]
async fn reinitialize_replay_of_an_inflight_request_is_skipped() {
    let transport = MockTransport::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let release = Arc::new(tokio::sync::Notify::new());
    let dropped = Arc::new(AtomicBool::new(false));
    let mut client =
        blocked_permission_client(&transport, calls.clone(), release.clone(), dropped).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while calls.load(Ordering::SeqCst) == 0 {
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    let fresh =
        reinitialize_with_replay(&mut client, &transport, permission_request("perm-1")).await;
    assert_eq!(fresh.output_style, "fresh");

    release.notify_one();
    let answers = |s: &support::MockState| {
        s.writes_of("control_response")
            .into_iter()
            .filter(|w| w["response"]["request_id"] == "perm-1")
            .collect::<Vec<_>>()
    };
    transport
        .wait_until("the answer", |s| !answers(s).is_empty())
        .await;
    // TS `handleControlRequest` skips the duplicate: one callback, one answer.
    tokio::time::sleep(Duration::from_millis(20)).await;
    let written = answers(&transport.lock());
    assert_eq!(written.len(), 1);
    assert_eq!(written[0]["response"]["response"]["behavior"], "allow");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn reinitialize_replay_drops_the_fields_ts_clears() {
    let transport = MockTransport::new();
    let (tx, mut contexts) = tokio::sync::mpsc::unbounded_channel();
    let options = ClaudeAgentOptions::builder()
        .can_use_tool(move |_, _, context| {
            let _ = tx.send(context);
            async { Ok(PermissionResult::allow()) }
        })
        .build();
    let mut client = ClaudeAgentClient::with_transport(options, transport.boxed()).unwrap();
    client.connect().await.unwrap();
    transport.lock().init_response = None;
    let mut replay = permission_request("perm-2");
    for key in [
        "server_policy_ask_only",
        "plan_floor_ask_only",
        "checked_call_ask_only",
        "turn_in_own_words",
        "no_sandbox",
        "non_blocking",
    ] {
        replay["request"][key] = json!(true);
    }
    replay["request"]["ask_only_false_cause"] = json!("cause");
    replay["request"]["decision_reason_type"] = json!("rule");
    reinitialize_with_replay(&mut client, &transport, replay).await;

    let context = contexts.recv().await.unwrap();
    // TS `processPendingPermissionRequests` clears these on a replay ...
    assert_eq!(context.server_policy_ask_only, None);
    assert_eq!(context.plan_floor_ask_only, None);
    assert_eq!(context.checked_call_ask_only, None);
    assert_eq!(context.ask_only_false_cause, None);
    assert!(!context.turn_in_own_words);
    assert!(!context.no_sandbox);
    // ... and keeps the rest.
    assert!(context.non_blocking);
    assert_eq!(context.decision_reason_type.as_deref(), Some("rule"));
}

#[tokio::test]
async fn disconnect_with_a_replayed_request_in_flight_leaves_no_waiter() {
    let transport = MockTransport::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let release = Arc::new(tokio::sync::Notify::new());
    let dropped = Arc::new(AtomicBool::new(false));
    let mut client =
        blocked_permission_client(&transport, calls.clone(), release, dropped.clone()).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while calls.load(Ordering::SeqCst) == 0 {
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    reinitialize_with_replay(&mut client, &transport, permission_request("perm-1")).await;

    tokio::time::timeout(Duration::from_secs(5), client.disconnect())
        .await
        .expect("disconnect does not wait for the callback")
        .unwrap();
    assert!(dropped.load(Ordering::SeqCst), "callback was cancelled");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(transport.lock().response_for("perm-1").is_none());
}

#[tokio::test]
async fn reinitialize_answers_replayed_user_dialog_requests() {
    let transport = MockTransport::new();
    let options = ClaudeAgentOptions::builder()
        .on_user_dialog(|request, options| async move {
            assert_eq!(
                request.dialog_kind.as_deref(),
                Some("refusal_fallback_prompt")
            );
            assert_eq!(options.request_id, "dialog-1");
            Ok(Some(UserDialogResult::Completed {
                result: json!({"choice": "retry"}),
            }))
        })
        .supported_dialog_kinds(vec!["refusal_fallback_prompt".into()])
        .build();
    let mut client = ClaudeAgentClient::with_transport(options, transport.boxed()).unwrap();
    client.connect().await.unwrap();
    transport.lock().init_response = None;

    let initialize_ids = |s: &support::MockState| {
        s.writes_of("control_request")
            .into_iter()
            .filter(|w| w["request"]["subtype"] == "initialize")
            .map(|w| w["request_id"].clone())
            .collect::<Vec<_>>()
    };
    let respond = async {
        transport
            .wait_until("reinitialize", |s| initialize_ids(s).len() == 2)
            .await;
        let id = initialize_ids(&transport.lock())[1].clone();
        transport.push(json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": id,
                "response": {"commands": []},
                "pending_user_dialog_requests": [{
                    "request_id": "dialog-1",
                    "request": {
                        "subtype": "request_user_dialog",
                        "dialog_kind": "refusal_fallback_prompt",
                        "payload": {}
                    }
                }]
            }
        }));
    };
    let (result, ()) = tokio::join!(client.reinitialize(), respond);
    result.unwrap();
    transport
        .wait_until("dialog answered", |s| s.response_for("dialog-1").is_some())
        .await;
    assert_eq!(
        transport.lock().response_for("dialog-1").unwrap()["response"]["response"],
        json!({"behavior": "completed", "result": {"choice": "retry"}})
    );
}

fn mcp_call(request_id: &str, server: &str, method: &str, params: Value) -> Value {
    json!({
        "type": "control_request",
        "request_id": request_id,
        "request": {
            "subtype": "mcp_message",
            "server_name": server,
            "message": {"jsonrpc": "2.0", "id": 1, "method": method, "params": params}
        }
    })
}

/// The `mcp_response` written for `request_id`, once it is there.
async fn mcp_response(transport: &MockTransport, request_id: &str) -> Value {
    transport
        .wait_until(request_id, |state| state.response_for(request_id).is_some())
        .await;
    transport.lock().response_for(request_id).unwrap()["response"]["response"]["mcp_response"]
        .clone()
}

/// TS `handleMcpControlRequest` and `sendMcpServerMessageToCli`: two
/// `mcp_message` requests with one JSON-RPC id share a slot. The first
/// answer settles the later request, the earlier request is never
/// answered, and the second answer goes to the CLI as a new `mcp_message`.
#[tokio::test]
async fn mcp_answers_route_by_server_and_id_as_ts() {
    use sei_claude_agent_sdk::mcp::{async_tool, create_sdk_mcp_server};
    let gates: Arc<[tokio::sync::Notify; 2]> = Arc::new(Default::default());
    let started = Arc::new(tokio::sync::Notify::new());
    let (gates_rx, started_tx) = (Arc::clone(&gates), Arc::clone(&started));
    let wait = async_tool("wait", "waits", json!({"n": "number"}), move |args| {
        let (gates, started) = (Arc::clone(&gates_rx), Arc::clone(&started_tx));
        async move {
            let n = args["n"].as_u64().unwrap() as usize;
            started.notify_one();
            gates[n].notified().await;
            sei_claude_agent_sdk::SdkMcpToolResult::text(n.to_string())
        }
    });
    let options = ClaudeAgentOptions::builder()
        .sdk_mcp_server("a", create_sdk_mcp_server("a", vec![wait]))
        .build();
    let transport = MockTransport::new();
    let mut client = ClaudeAgentClient::with_transport(options, transport.boxed()).unwrap();
    client.connect().await.unwrap();

    transport.push(mcp_call(
        "r0",
        "a",
        "tools/call",
        json!({"name": "wait", "arguments": {"n": 0}}),
    ));
    started.notified().await;
    transport.push(mcp_call(
        "r1",
        "a",
        "tools/call",
        json!({"name": "wait", "arguments": {"n": 1}}),
    ));
    started.notified().await;

    gates[0].notify_one();
    let answer = mcp_response(&transport, "r1").await;
    assert_eq!(answer["result"]["content"][0]["text"], "0");

    gates[1].notify_one();
    transport
        .wait_until("late answer", |state| {
            state
                .writes_of("control_request")
                .iter()
                .any(|w| w["request"]["subtype"] == "mcp_message")
        })
        .await;
    let forwarded = last_request(&transport);
    assert_eq!(forwarded["server_name"], "a");
    assert_eq!(forwarded["message"]["id"], 1);
    assert_eq!(forwarded["message"]["result"]["content"][0]["text"], "1");
    assert!(transport.lock().response_for("r0").is_none());
}

#[tokio::test]
async fn set_mcp_servers_swaps_the_table_while_a_tool_call_is_in_flight() {
    use sei_claude_agent_sdk::mcp::{async_tool, create_sdk_mcp_server};
    use sei_claude_agent_sdk::types::MCPServerConfig as ExternalConfig;
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let (started_tx, release_rx) = (Arc::clone(&started), Arc::clone(&release));
    let slow = async_tool("slow", "waits", json!({}), move |_| {
        let (started, release) = (Arc::clone(&started_tx), Arc::clone(&release_rx));
        async move {
            started.notify_one();
            release.notified().await;
            sei_claude_agent_sdk::SdkMcpToolResult::text("old server")
        }
    });
    let options = ClaudeAgentOptions::builder()
        .sdk_mcp_server("a", create_sdk_mcp_server("a", vec![slow]))
        .build();
    let transport = MockTransport::new();
    answer(
        &transport,
        "mcp_set_servers",
        json!({"added": ["b"], "removed": ["a"], "errors": {"ext": "boom"}}),
    );
    transport.lock().auto_control_responses = true;
    let mut client = ClaudeAgentClient::with_transport(options, transport.boxed()).unwrap();
    client.connect().await.unwrap();

    transport.push(mcp_call("call", "a", "tools/call", json!({"name": "slow"})));
    started.notified().await;

    let b = create_sdk_mcp_server("b", vec![]).with_timeout(5000);
    let external = ExternalConfig::Http {
        url: "https://example.test/mcp".into(),
        headers: None,
        tools: None,
        timeout: None,
        always_load: None,
    };
    let result = client
        .set_mcp_servers(
            [("ext".to_string(), external)].into(),
            [("b".to_string(), b)].into(),
        )
        .await
        .unwrap();
    assert_eq!(result.added, ["b"]);
    assert_eq!(result.removed, ["a"]);
    assert_eq!(result.errors["ext"], "boom");
    assert_eq!(
        last_request(&transport),
        json!({"subtype": "mcp_set_servers", "servers": {
            "b": {"type": "sdk", "name": "b", "timeout": 5000},
            "ext": {"type": "http", "url": "https://example.test/mcp"}
        }})
    );

    // The call that was running finishes on the server it started on.
    release.notify_one();
    let done = mcp_response(&transport, "call").await;
    assert_eq!(done["result"]["content"][0]["text"], "old server");
    // New requests route to the new table.
    transport.push(mcp_call("gone", "a", "tools/list", json!({})));
    transport
        .wait_until("gone", |state| state.response_for("gone").is_some())
        .await;
    assert_eq!(
        transport.lock().response_for("gone").unwrap()["response"]["error"],
        "SDK MCP server not found: a"
    );
    transport.push(mcp_call("new", "b", "ping", json!({})));
    assert_eq!(mcp_response(&transport, "new").await["result"], json!({}));
}

#[tokio::test]
async fn set_mcp_servers_replaces_a_registered_servers_tool_policy_but_not_its_timeout() {
    use sei_claude_agent_sdk::mcp::create_sdk_mcp_server;
    let policy = |value: Value| serde_json::from_value(value).unwrap();
    let options = ClaudeAgentOptions::builder()
        .sdk_mcp_server(
            "a",
            create_sdk_mcp_server("a", vec![])
                .with_timeout(5000)
                .with_tool_policies(policy(
                    json!([{"name": "x", "permission_policy": "always_deny"}]),
                )),
        )
        .build();
    let transport = MockTransport::new();
    answer(
        &transport,
        "mcp_set_servers",
        json!({"added": [], "removed": [], "errors": {}}),
    );
    transport.lock().auto_control_responses = true;
    let mut client = ClaudeAgentClient::with_transport(options, transport.boxed()).unwrap();
    client.connect().await.unwrap();

    let again = create_sdk_mcp_server("a", vec![])
        .with_timeout(9000)
        .with_tool_policies(Vec::new());
    client
        .set_mcp_servers(Default::default(), [("a".to_string(), again)].into())
        .await
        .unwrap();
    assert_eq!(
        last_request(&transport),
        json!({"subtype": "mcp_set_servers", "servers": {
            "a": {"type": "sdk", "name": "a", "timeout": 5000, "tools": []}
        }})
    );
}

#[tokio::test]
async fn set_mcp_servers_with_options_can_connect_in_background() {
    let (client, transport) = connected(
        "mcp_set_servers",
        json!({"added": [], "removed": [], "errors": {}}),
    )
    .await;
    let options = SetMcpServersOptions {
        connect_in_background: true,
    };
    client
        .set_mcp_servers_with_options(Default::default(), Default::default(), options)
        .await
        .unwrap();
    assert_eq!(
        last_request(&transport),
        json!({"subtype": "mcp_set_servers", "servers": {}, "connect_in_background": true})
    );
}

#[tokio::test]
async fn set_mcp_servers_failure_keeps_the_table_usable() {
    use sei_claude_agent_sdk::mcp::create_sdk_mcp_server;
    let options = ClaudeAgentOptions::builder()
        .sdk_mcp_server("a", create_sdk_mcp_server("a", vec![]))
        .build();
    let transport = MockTransport::new();
    transport.lock().canned.insert(
        "mcp_set_servers".into(),
        json!({"subtype": "error", "error": "bad config"}),
    );
    transport.lock().auto_control_responses = true;
    let mut client = ClaudeAgentClient::with_transport(options, transport.boxed()).unwrap();
    client.connect().await.unwrap();

    let b = create_sdk_mcp_server("b", vec![]);
    let error = client
        .set_mcp_servers(Default::default(), [("b".to_string(), b)].into())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("bad config"), "{error}");
    // As TS, the table already changed and keeps serving.
    transport.push(mcp_call("b", "b", "ping", json!({})));
    assert_eq!(mcp_response(&transport, "b").await["result"], json!({}));
    transport.push(mcp_call("a", "a", "ping", json!({})));
    transport
        .wait_until("a", |state| state.response_for("a").is_some())
        .await;
    assert_eq!(
        transport.lock().response_for("a").unwrap()["response"]["error"],
        "SDK MCP server not found: a"
    );
}
