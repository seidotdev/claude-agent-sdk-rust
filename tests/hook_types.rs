//! Tests for hook and permission types. Each test pins the exact CLI JSON
//! shape.

use sei_claude_agent_sdk::{
    can_use_tool_shadowed_warning, AsyncHookJSONOutput, BackgroundTaskSummary, CanUseToolCallback,
    CanUseToolShadowedWarning, ClaudeAgentOptions, ClaudeAgentOptionsBuilder, ElicitationAction,
    ElicitationHookSpecificOutput, HookCallback, HookDecision, HookEffort, HookEvent, HookInput,
    HookJSONOutput, HookMatcher, HookOnFailure, HookPermissionDecision, HookSpecificOutput,
    MessageDisplayHookSpecificOutput, PermissionBehavior, PermissionDeniedHookSpecificOutput,
    PermissionMode, PermissionResult, PermissionUpdate, PermissionUpdateDestination,
    PermissionUpdateType, PostToolUseHookSpecificOutput, PreModelSwitchHookSpecificOutput,
    PreToolUseHookSpecificOutput, SessionCronSummary, SessionStartHookSpecificOutput, SkillsConfig,
    SyncHookJSONOutput, UserPromptSubmitHookSpecificOutput, WorktreeCreateHookSpecificOutput,
};
use serde_json::json;

fn noop_hook() -> HookCallback {
    HookCallback::new(|_, _, _| async { Ok(json!({})) })
}

fn allow_all() -> CanUseToolCallback {
    CanUseToolCallback::new(|_, _, _| async { Ok(PermissionResult::allow()) })
}

// --- hook inputs -----------------------------------------------------------

#[test]
fn base_hook_input_carries_prompt_id_and_effort() {
    let raw = json!({
        "hook_event_name": "PostToolUse",
        "session_id": "s",
        "transcript_path": "/t",
        "cwd": "/w",
        "prompt_id": "p-1",
        "effort": {"level": "high"},
        "tool_name": "Bash",
        "tool_input": {},
        "tool_response": "ok",
        "tool_use_id": "tu",
        "duration_ms": 42
    });
    let HookInput::PostToolUse(input) = serde_json::from_value::<HookInput>(raw.clone()).unwrap()
    else {
        panic!("expected PostToolUse");
    };
    assert_eq!(input.base.prompt_id.as_deref(), Some("p-1"));
    assert_eq!(
        input.base.effort,
        Some(serde_json::from_value::<HookEffort>(json!({"level": "high"})).unwrap())
    );
    assert_eq!(input.duration_ms, Some(42));
    assert_eq!(
        serde_json::to_value(HookInput::PostToolUse(input)).unwrap(),
        raw
    );

    // Absent optional fields stay absent.
    let failure: HookInput = serde_json::from_value(json!({
        "hook_event_name": "PostToolUseFailure",
        "session_id": "s", "transcript_path": "/t", "cwd": "/w",
        "tool_name": "Bash", "tool_input": {}, "tool_use_id": "tu", "error": "boom",
        "duration_ms": 7
    }))
    .unwrap();
    let HookInput::PostToolUseFailure(failure) = failure else {
        panic!("expected PostToolUseFailure");
    };
    assert_eq!(failure.duration_ms, Some(7));
    assert!(failure.base.prompt_id.is_none());
    assert!(failure.base.effort.is_none());
}

#[test]
fn stop_inputs_carry_background_tasks_and_session_crons() {
    let raw = json!({
        "hook_event_name": "Stop",
        "session_id": "s", "transcript_path": "/t", "cwd": "/w",
        "stop_hook_active": false,
        "last_assistant_message": "done",
        "background_tasks": [
            {"id": "b1", "type": "shell", "status": "running", "description": "build",
             "command": "make"},
            {"id": "b2", "type": "subagent", "status": "running", "description": "d",
             "agent_type": "reviewer"},
            {"id": "b3", "type": "monitor", "status": "running", "description": "d",
             "server": "srv", "tool": "watch"},
            {"id": "b4", "type": "workflow", "status": "pending", "description": "d",
             "name": "wf"}
        ],
        "session_crons": [
            {"id": "c1", "schedule": "0 9 * * 1-5", "recurring": true, "prompt": "standup"}
        ]
    });
    let HookInput::Stop(stop) = serde_json::from_value::<HookInput>(raw.clone()).unwrap() else {
        panic!("expected Stop");
    };
    assert_eq!(stop.last_assistant_message.as_deref(), Some("done"));
    let tasks = stop.background_tasks.as_ref().unwrap();
    assert_eq!(tasks[0].r#type, "shell");
    assert_eq!(tasks[0].command.as_deref(), Some("make"));
    assert_eq!(tasks[1].agent_type.as_deref(), Some("reviewer"));
    assert_eq!(tasks[3].name.as_deref(), Some("wf"));
    assert_eq!(
        stop.session_crons.as_ref().unwrap()[0],
        serde_json::from_value::<SessionCronSummary>(json!({
            "id": "c1",
            "schedule": "0 9 * * 1-5",
            "recurring": true,
            "prompt": "standup",
        }))
        .unwrap()
    );
    assert_eq!(serde_json::to_value(HookInput::Stop(stop)).unwrap(), raw);

    let sub: HookInput = serde_json::from_value(json!({
        "hook_event_name": "SubagentStop",
        "session_id": "s", "transcript_path": "/t", "cwd": "/w",
        "stop_hook_active": true, "agent_id": "a", "agent_transcript_path": "/a",
        "agent_type": "x",
        "last_assistant_message": "bye",
        "background_tasks": [],
        "session_crons": []
    }))
    .unwrap();
    let HookInput::SubagentStop(sub) = sub else {
        panic!("expected SubagentStop");
    };
    assert_eq!(sub.last_assistant_message.as_deref(), Some("bye"));
    assert_eq!(sub.background_tasks, Some(vec![]));
    assert_eq!(sub.session_crons, Some(vec![]));

    let minimal: BackgroundTaskSummary = serde_json::from_value(json!({
        "id": "b",
        "type": "shell",
        "status": "running",
        "description": "d",
    }))
    .unwrap();
    assert_eq!(
        serde_json::to_value(&minimal).unwrap(),
        json!({"id": "b", "type": "shell", "status": "running", "description": "d"})
    );
}

// --- hook events / matcher -------------------------------------------------

#[test]
fn hook_event_names() {
    // Every TS HOOK_EVENTS name round-trips through the typed enum.
    assert_eq!(sei_claude_agent_sdk::HOOK_EVENTS.len(), 35);
    for name in sei_claude_agent_sdk::HOOK_EVENTS {
        let event = HookEvent::from(*name);
        assert!(!matches!(event, HookEvent::Other(_)), "{name}");
        assert_eq!(event.as_str(), *name);
        assert_eq!(serde_json::to_value(&event).unwrap(), json!(name));
        assert_eq!(String::from(event), *name);
    }
    assert_eq!(
        HookEvent::PreSkillShellCommand.as_str(),
        "PreSkillShellCommand"
    );
    assert_eq!(
        serde_json::from_value::<HookEvent>(json!("FutureEvent")).unwrap(),
        HookEvent::Other("FutureEvent".into())
    );

    // The builder accepts both typed events and raw strings.
    let options = ClaudeAgentOptionsBuilder::default()
        .hook(HookEvent::PreToolUse, HookMatcher::new(noop_hook()))
        .hook("SessionStart", HookMatcher::new(noop_hook()))
        .build();
    assert!(options.hooks.contains_key("PreToolUse"));
    assert!(options.hooks.contains_key("SessionStart"));
}

#[test]
fn hook_matcher_on_failure_builder_and_wire_values() {
    let matcher = HookMatcher::new(noop_hook()).on_failure(HookOnFailure::Block);
    assert_eq!(matcher.on_failure, Some(HookOnFailure::Block));
    assert!(matcher.blocks_on_failure());

    let cont = HookMatcher::new(noop_hook()).on_failure("continue");
    assert_eq!(cont.on_failure, Some(HookOnFailure::Continue));
    assert!(!cont.blocks_on_failure());
    assert!(!HookMatcher::new(noop_hook()).blocks_on_failure());

    // Unknown values pass through and count as block (as the CLI reads them).
    let other = HookMatcher::new(noop_hook()).on_failure("fail-closed");
    assert_eq!(
        other.on_failure,
        Some(HookOnFailure::Other("fail-closed".into()))
    );
    assert!(other.blocks_on_failure());

    assert_eq!(
        serde_json::to_value(HookOnFailure::Block).unwrap(),
        json!("block")
    );
    assert_eq!(
        serde_json::to_value(HookOnFailure::Continue).unwrap(),
        json!("continue")
    );
    assert_eq!(
        serde_json::from_value::<HookOnFailure>(json!("x")).unwrap(),
        HookOnFailure::Other("x".into())
    );
}

// --- hook inputs ---------------------------------------------------------------

fn base_wire(event: &str) -> serde_json::Value {
    json!({
        "hook_event_name": event,
        "session_id": "s",
        "transcript_path": "/t.jsonl",
        "cwd": "/w",
        "agent_id": "a1",
        "model": "claude-opus-4-1[1m]",
        "context_window": {"context_window_size": 1000000}
    })
}

fn with(event: &str, fields: serde_json::Value) -> serde_json::Value {
    let mut value = base_wire(event);
    for (key, field) in fields.as_object().unwrap() {
        value[key] = field.clone();
    }
    value
}

#[test]
fn hook_input_decodes_typed_events_and_keeps_unknown_keys() {
    let pre = with(
        "PreToolUse",
        json!({"tool_name": "mcp__x__y", "tool_input": {}, "tool_use_id": "tu",
               "mcp_server": {"name": "x", "source": "sdk"}, "future_key": 7}),
    );
    let HookInput::PreToolUse(input) = serde_json::from_value(pre.clone()).unwrap() else {
        panic!("expected PreToolUse");
    };
    assert_eq!(input.base.agent_id.as_deref(), Some("a1"));
    assert_eq!(input.base.model.as_deref(), Some("claude-opus-4-1[1m]"));
    assert_eq!(
        input
            .base
            .context_window
            .as_ref()
            .unwrap()
            .context_window_size,
        1_000_000
    );
    assert_eq!(input.mcp_server.as_ref().unwrap().source, "sdk");
    assert_eq!(input.extra.get("future_key"), Some(&json!(7)));
    // Serializing restores the tag and every key, unknown ones included.
    assert_eq!(
        serde_json::to_value(HookInput::PreToolUse(input)).unwrap(),
        pre
    );

    let end: HookInput =
        serde_json::from_value(with("SessionEnd", json!({"reason": "logout"}))).unwrap();
    assert!(matches!(&end, HookInput::SessionEnd(i) if i.reason == "logout"));
    assert_eq!(end.hook_event(), HookEvent::SessionEnd);

    let skill: HookInput = serde_json::from_value(with(
        "PreSkillShellCommand",
        json!({"tool_name": "Bash", "tool_input": {"command": "ls"}, "tool_use_id": "tu",
               "command_name": "deploy", "invoked_by": "claude"}),
    ))
    .unwrap();
    assert!(matches!(skill, HookInput::PreSkillShellCommand(i) if i.invoked_by == "claude"));

    let display: HookInput = serde_json::from_value(with(
        "MessageDisplay",
        json!({"turn_id": "t", "message_id": "m", "index": 2, "final": true, "delta": "hi"}),
    ))
    .unwrap();
    assert!(matches!(display, HookInput::MessageDisplay(i) if i.r#final && i.index == 2));

    // A known event with a malformed payload is an error, not Unknown.
    assert!(serde_json::from_value::<HookInput>(with("SessionEnd", json!({}))).is_err());
}

#[test]
fn hook_input_unknown_event_falls_back_to_raw_json() {
    let raw = with("FutureEvent", json!({"x": 1}));
    let input: HookInput = serde_json::from_value(raw.clone()).unwrap();
    assert!(matches!(&input, HookInput::Unknown(value) if *value == raw));
    assert_eq!(input.hook_event(), HookEvent::Other("FutureEvent".into()));
    assert_eq!(serde_json::to_value(&input).unwrap(), raw);
    // No hook_event_name at all.
    assert!(matches!(
        serde_json::from_value::<HookInput>(json!({"a": 1})).unwrap(),
        HookInput::Unknown(_)
    ));
}

// --- hook-specific outputs ---------------------------------------------------

#[test]
fn hook_specific_output_serializes_hook_event_name() {
    let mut pre_output = PreToolUseHookSpecificOutput::default();
    pre_output.permission_decision = Some(HookPermissionDecision::Defer);
    pre_output.permission_decision_reason = Some("why".into());
    pre_output.updated_input = Some(serde_json::Map::from_iter([("a".to_string(), json!(1))]));
    pre_output.additional_context = Some("ctx".into());
    let pre: HookSpecificOutput = pre_output.into();
    assert_eq!(pre.hook_event_name(), "PreToolUse");
    assert_eq!(
        serde_json::to_value(&pre).unwrap(),
        json!({
            "hookEventName": "PreToolUse",
            "permissionDecision": "defer",
            "permissionDecisionReason": "why",
            "updatedInput": {"a": 1},
            "additionalContext": "ctx"
        })
    );

    let mut post_output = PostToolUseHookSpecificOutput::default();
    post_output.classifier_context = Some("cc".into());
    post_output.updated_tool_output = Some(json!({"stdout": "x"}));
    post_output.updated_mcp_tool_output = Some(json!([1]));
    let post = HookSpecificOutput::from(post_output);
    assert_eq!(
        serde_json::to_value(&post).unwrap(),
        json!({
            "hookEventName": "PostToolUse",
            "classifierContext": "cc",
            "updatedToolOutput": {"stdout": "x"},
            "updatedMCPToolOutput": [1]
        })
    );

    let mut prompt_output = UserPromptSubmitHookSpecificOutput::default();
    prompt_output.session_title = Some("t".into());
    prompt_output.suppress_original_prompt = Some(true);
    let prompt = HookSpecificOutput::from(prompt_output);
    assert_eq!(
        serde_json::to_value(&prompt).unwrap(),
        json!({"hookEventName": "UserPromptSubmit", "sessionTitle": "t",
               "suppressOriginalPrompt": true})
    );

    let mut start_output = SessionStartHookSpecificOutput::default();
    start_output.additional_context = Some("c".into());
    start_output.initial_user_message = Some("hi".into());
    start_output.watch_paths = Some(vec!["/x".into()]);
    start_output.reload_skills = Some(true);
    let start = HookSpecificOutput::from(start_output);
    assert_eq!(
        serde_json::to_value(&start).unwrap(),
        json!({"hookEventName": "SessionStart", "additionalContext": "c",
               "initialUserMessage": "hi", "watchPaths": ["/x"], "reloadSkills": true})
    );

    let mut denied_output = PermissionDeniedHookSpecificOutput::default();
    denied_output.retry = Some(true);
    let denied = HookSpecificOutput::from(denied_output);
    assert_eq!(
        serde_json::to_value(&denied).unwrap(),
        json!({"hookEventName": "PermissionDenied", "retry": true})
    );

    let mut switch_output = PreModelSwitchHookSpecificOutput::default();
    switch_output.permission_decision = Some(PermissionBehavior::Deny);
    let switch = HookSpecificOutput::from(switch_output);
    assert_eq!(
        serde_json::to_value(&switch).unwrap(),
        json!({"hookEventName": "PreModelSwitch", "permissionDecision": "deny"})
    );

    let mut elicit_output = ElicitationHookSpecificOutput::default();
    elicit_output.action = Some(ElicitationAction::Accept);
    elicit_output.content = Some(serde_json::Map::from_iter([("k".to_string(), json!("v"))]));
    let elicit = HookSpecificOutput::from(elicit_output);
    assert_eq!(
        serde_json::to_value(&elicit).unwrap(),
        json!({"hookEventName": "Elicitation", "action": "accept", "content": {"k": "v"}})
    );

    let mut worktree_output = WorktreeCreateHookSpecificOutput::default();
    worktree_output.worktree_path = "/wt".into();
    let worktree = HookSpecificOutput::from(worktree_output);
    assert_eq!(
        serde_json::to_value(&worktree).unwrap(),
        json!({"hookEventName": "WorktreeCreate", "worktreePath": "/wt"})
    );

    let mut display_output = MessageDisplayHookSpecificOutput::default();
    display_output.display_content = Some("shown".into());
    let display = HookSpecificOutput::from(display_output);
    assert_eq!(
        serde_json::to_value(&display).unwrap(),
        json!({"hookEventName": "MessageDisplay", "displayContent": "shown"})
    );

    // Every remaining event name round-trips through the tag.
    for name in [
        "PostToolUseFailure",
        "Notification",
        "SubagentStart",
        "UserPromptExpansion",
        "PostToolBatch",
        "Stop",
        "SubagentStop",
        "PostModelSwitch",
        "ElicitationResult",
        "CwdChanged",
        "FileChanged",
    ] {
        let value = json!({"hookEventName": name});
        let parsed: HookSpecificOutput = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(parsed.hook_event_name(), name);
        assert_eq!(serde_json::to_value(&parsed).unwrap(), value);
    }
    let permission: HookSpecificOutput = serde_json::from_value(json!({
        "hookEventName": "PermissionRequest",
        "decision": {"behavior": "allow"}
    }))
    .unwrap();
    assert_eq!(permission.hook_event_name(), "PermissionRequest");
}

#[test]
fn hook_json_output_uses_cli_keys() {
    let mut pre_deny = PreToolUseHookSpecificOutput::default();
    pre_deny.permission_decision = Some(HookPermissionDecision::Deny);
    let mut sync = SyncHookJSONOutput::default();
    sync.continue_ = Some(false);
    sync.suppress_output = Some(true);
    sync.stop_reason = Some("stop".into());
    sync.decision = Some(HookDecision::Block);
    sync.system_message = Some("warn".into());
    sync.terminal_sequence = Some("\u{7}".into());
    sync.reason = Some("because".into());
    sync.hook_specific_output = Some(pre_deny.into());
    let value: serde_json::Value = HookJSONOutput::from(sync).into();
    assert_eq!(
        value,
        json!({
            "continue": false,
            "suppressOutput": true,
            "stopReason": "stop",
            "decision": "block",
            "systemMessage": "warn",
            "terminalSequence": "\u{7}",
            "reason": "because",
            "hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "deny"}
        })
    );
    assert_eq!(
        serde_json::Value::from(SyncHookJSONOutput::default()),
        json!({})
    );

    let mut async_out = AsyncHookJSONOutput::default();
    async_out.async_ = true;
    async_out.async_timeout = Some(5000);
    assert_eq!(
        serde_json::Value::from(async_out),
        json!({"async": true, "asyncTimeout": 5000})
    );
    assert_eq!(
        serde_json::Value::from(AsyncHookJSONOutput::default()),
        json!({"async": true})
    );

    assert!(matches!(
        serde_json::from_value::<HookJSONOutput>(json!({"async": true})).unwrap(),
        HookJSONOutput::Async(_)
    ));
    assert!(matches!(
        serde_json::from_value::<HookJSONOutput>(json!({"continue": true})).unwrap(),
        HookJSONOutput::Sync(_)
    ));
}

// --- permission updates ------------------------------------------------------

#[test]
fn permission_enums_round_trip_with_other_fallback() {
    assert_eq!(
        serde_json::to_value(PermissionBehavior::Ask).unwrap(),
        json!("ask")
    );
    assert_eq!(
        serde_json::from_value::<PermissionBehavior>(json!("maybe")).unwrap(),
        PermissionBehavior::Other("maybe".into())
    );
    for (dest, wire) in [
        (PermissionUpdateDestination::UserSettings, "userSettings"),
        (
            PermissionUpdateDestination::ProjectSettings,
            "projectSettings",
        ),
        (PermissionUpdateDestination::LocalSettings, "localSettings"),
        (PermissionUpdateDestination::Session, "session"),
        (PermissionUpdateDestination::CliArg, "cliArg"),
    ] {
        assert_eq!(serde_json::to_value(&dest).unwrap(), json!(wire));
        assert_eq!(PermissionUpdateDestination::from(wire), dest);
    }
    for (kind, wire) in [
        (PermissionUpdateType::AddRules, "addRules"),
        (PermissionUpdateType::ReplaceRules, "replaceRules"),
        (PermissionUpdateType::RemoveRules, "removeRules"),
        (PermissionUpdateType::SetMode, "setMode"),
        (PermissionUpdateType::AddDirectories, "addDirectories"),
        (PermissionUpdateType::RemoveDirectories, "removeDirectories"),
    ] {
        assert_eq!(serde_json::to_value(&kind).unwrap(), json!(wire));
        assert_eq!(String::from(kind), wire);
    }

    // The enums are the PermissionUpdate field types.
    let mut typed = PermissionUpdate::new(PermissionUpdateType::AddRules);
    typed.behavior = Some(PermissionBehavior::Deny);
    typed.rules = Some(vec![]);
    typed.destination = Some(PermissionUpdateDestination::ProjectSettings);
    assert_eq!(
        serde_json::to_value(&typed).unwrap(),
        json!({"type": "addRules", "rules": [], "behavior": "deny",
               "destination": "projectSettings"})
    );
}

// --- can_use_tool shadowing ----------------------------------------------------

fn with_callback(allowed: &[&str]) -> ClaudeAgentOptions {
    let mut options = ClaudeAgentOptions::builder()
        .allowed_tools(allowed.iter().map(|s| s.to_string()).collect())
        .build();
    options.can_use_tool = Some(allow_all());
    options
}

#[test]
fn can_use_tool_shadowed_warning_cases() {
    // Expected texts from TS `kpt` (sdk.mjs 0.3.352) run under node.
    // No callback: never warns.
    let options = ClaudeAgentOptions::builder()
        .allowed_tools(vec!["Read".into()])
        .permission_mode(PermissionMode::BypassPermissions)
        .build();
    assert_eq!(can_use_tool_shadowed_warning(&options), None);

    let mut bypass = with_callback(&[]);
    bypass.permission_mode = Some(PermissionMode::BypassPermissions);
    assert_eq!(
        can_use_tool_shadowed_warning(&bypass),
        Some(CanUseToolShadowedWarning::new(
            "canUseTool will not be invoked: permissionMode 'bypassPermissions' \
             auto-approves every tool call (except explicit deny rules) before the \
             callback is consulted. To gate every tool call, use a PreToolUse hook \
             instead."
        ))
    );

    // Only non-empty entries without `(` count, kept in order with repeats.
    let shadowed = with_callback(&[
        "Read",
        "Read()",
        "Write(*)",
        "Bash(ls:*)",
        "   ",
        "(x)",
        "Edit(",
        "Read",
        "",
    ]);
    assert_eq!(
        can_use_tool_shadowed_warning(&shadowed).unwrap().message,
        "canUseTool will not be invoked for: Read,    , Read. Bare allowedTools entries \
         auto-approve the whole tool before the callback is consulted. To gate every tool \
         call, use a PreToolUse hook; or remove the bare names from allowedTools so they fall \
         through to canUseTool. Allow rules from settings files can also shadow the callback \
         but are not visible here."
    );

    assert_eq!(
        can_use_tool_shadowed_warning(&with_callback(&["Bash(git:*)"])),
        None
    );
    // `skills` does not add an implicit entry.
    let mut skills = with_callback(&["Bash(ls)"]);
    skills.skills = Some(SkillsConfig::All);
    assert_eq!(can_use_tool_shadowed_warning(&skills), None);
}
