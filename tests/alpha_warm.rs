//! Alpha `startup` / `prewarm`: what they write, how a claim settles, and
//! that a spare leaves no process behind.

#![cfg(feature = "unstable-alpha")]

mod support;

use futures::channel::mpsc;
use futures::StreamExt;
use sei_claude_agent_sdk::alpha::{
    prewarm, prewarm_with_transport, startup, startup_with_transport, ClaimOptions, SpareProcess,
};
use sei_claude_agent_sdk::{
    ClaudeAgentOptions, ClaudeSDKError, ErrorMetadata, PermissionMode, QueryPrompt,
};
use serde_json::{json, Value};
use std::time::Duration;
use support::{MockTransport, ReadItem};

const WAIT: Duration = Duration::from_secs(20);

fn requests(transport: &MockTransport) -> Vec<Value> {
    transport
        .lock()
        .writes_of("control_request")
        .into_iter()
        .map(|write| write["request"].clone())
        .collect()
}

fn settings(pairs: &[(&str, Value)]) -> serde_json::Map<String, Value> {
    pairs
        .iter()
        .map(|(key, value)| (key.to_string(), value.clone()))
        .collect()
}

fn claim_at(cwd: &str) -> ClaimOptions {
    let mut claim_options = ClaimOptions::default();
    claim_options.cwd = cwd.to_string();
    claim_options
}

async fn mock_spare(transport: &MockTransport) -> SpareProcess {
    let options = ClaudeAgentOptions::builder().cwd("/tmp").build();
    prewarm_with_transport(options, transport.boxed(), None)
        .await
        .unwrap()
}

#[tokio::test]
async fn startup_initializes_before_the_prompt_then_runs_one_turn() {
    let transport = MockTransport::new();
    let warm = startup_with_transport(ClaudeAgentOptions::default(), transport.boxed(), None)
        .await
        .unwrap();
    assert_eq!(requests(&transport)[0]["subtype"], "initialize");
    assert!(transport.lock().writes_of("user").is_empty());
    let client = warm.query("hi").await.unwrap();
    assert_eq!(transport.lock().writes_of("user").len(), 1);
    // A single user turn: stdin closes once the run ends.
    transport
        .wait_until("stdin closed", |state| state.input_closed)
        .await;
    drop(client);
}

fn user(text: &str) -> Value {
    json!({"type": "user", "session_id": "", "parent_tool_use_id": null,
           "message": {"role": "user", "content": text}})
}

/// A prompt stream the test feeds: each message is written as it comes,
/// and stdin stays open until the stream ends.
async fn assert_streamed_prompt(transport: &MockTransport, tx: mpsc::UnboundedSender<Value>) {
    for (n, text) in ["one", "two"].into_iter().enumerate() {
        tx.unbounded_send(user(text)).unwrap();
        transport
            .wait_until("prompt written", |state| {
                state.writes_of("user").len() == n + 1
            })
            .await;
        transport.push(support::result_frame());
    }
    let prompts: Vec<Value> = transport
        .lock()
        .writes_of("user")
        .iter()
        .map(|w| w["message"]["content"].clone())
        .collect();
    assert_eq!(prompts, [json!("one"), json!("two")]);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!transport.lock().input_closed, "stdin closed mid-stream");
    drop(tx);
    transport
        .wait_until("stdin closed", |state| state.input_closed)
        .await;
}

#[tokio::test]
async fn startup_query_streams_messages_until_the_stream_ends() {
    let transport = MockTransport::new();
    let warm = startup_with_transport(ClaudeAgentOptions::default(), transport.boxed(), None)
        .await
        .unwrap();
    let (tx, rx) = mpsc::unbounded();
    let _client = warm.query(QueryPrompt::messages(rx)).await.unwrap();
    assert_streamed_prompt(&transport, tx).await;
}

#[tokio::test]
async fn streamed_claim_writes_messages_until_the_stream_ends() {
    let transport = MockTransport::new();
    transport.lock().auto_control_responses = true;
    let mut spare = mock_spare(&transport).await;
    let (tx, rx) = mpsc::unbounded();
    let _client = spare
        .claim(QueryPrompt::messages(rx), claim_at("/work"))
        .await
        .unwrap();
    assert_streamed_prompt(&transport, tx).await;
    tokio::time::timeout(WAIT, spare.claimed())
        .await
        .unwrap()
        .unwrap();
}

fn startup_hook(subtype: &str, id: &str) -> Value {
    json!({"type": "system", "subtype": subtype, "hook_id": id,
           "hook_name": "SessionStart:startup", "hook_event": "SessionStart",
           "uuid": "u", "session_id": "s"})
}

/// A CLI that has not answered initialize, with a SessionStart hook running
/// when `hook` is set.
fn stalled(hook: bool) -> MockTransport {
    let transport = MockTransport::new();
    transport.lock().init_response = None;
    if hook {
        transport.push(startup_hook("hook_started", "h1"));
    }
    transport
}

async fn startup_error(
    transport: &MockTransport,
    timeout_ms: Option<u64>,
) -> (ClaudeSDKError, u64) {
    let started = tokio::time::Instant::now();
    let error =
        startup_with_transport(ClaudeAgentOptions::default(), transport.boxed(), timeout_ms)
            .await
            .err()
            .expect("startup times out");
    (error, started.elapsed().as_secs())
}

#[tokio::test(start_paused = true)]
async fn startup_does_not_count_startup_hook_time() {
    let transport = stalled(true);
    let startup = tokio::spawn(startup_with_transport(
        ClaudeAgentOptions::default(),
        transport.boxed(),
        None,
    ));
    tokio::time::sleep(Duration::from_secs(300)).await;
    assert!(!startup.is_finished());
    transport.lock().init_response = Some(json!({"commands": []}));
    transport.push(startup_hook("hook_response", "h1"));
    startup.await.unwrap().unwrap();
}

#[tokio::test(start_paused = true)]
async fn startup_counts_a_stall_an_explicit_timeout_and_hooks_past_ten_minutes() {
    let (error, secs) = startup_error(&stalled(false), None).await;
    let message = error.to_string();
    assert_eq!(secs, 60);
    assert!(
        message.contains("did not complete within 60000ms.")
            && message.contains("reported no SessionStart or Setup hook running"),
        "{message}"
    );
    // TS `oU.expire`'s `_n` fields and `vie`'s marks, with no mark seen.
    assert_eq!(error.error_class(), Some("initialize_timeout"));
    assert_eq!(
        error.telemetry_message(),
        Some("Subprocess initialization did not complete within 60000ms")
    );
    assert_eq!(
        (
            error.startup_mark(),
            error.startup_mark_age_ms(),
            error.startup_hooks_open()
        ),
        (Some("none"), None, Some(0))
    );
    // A value that is passed counts throughout.
    let (_, secs) = startup_error(&stalled(true), Some(1_000)).await;
    assert_eq!(secs, 1);
    // Hook time is not counted for at most 10 minutes.
    let (error, secs) = startup_error(&stalled(true), None).await;
    let message = error.to_string();
    assert_eq!(secs, 660);
    assert!(
        message.contains("Not counted: 600 seconds")
            && message.contains("reported 1 SessionStart hook, which had not finished"),
        "{message}"
    );
    assert_eq!(error.startup_hooks_open(), Some(1));
}

/// A TS `Ee`'s fields: a `telemetryMessage` alone.
fn telemetry_only(telemetry_message: &str) -> Option<Box<ErrorMetadata>> {
    Some(Box::new({
        let mut error_metadata = ErrorMetadata::default();
        error_metadata.telemetry_message = Some(telemetry_message.into());
        error_metadata
    }))
}

fn keep_alive(mark: Value) -> Value {
    json!({"type": "keep_alive", "startup_mark": mark})
}

/// TS `ph.readMessages` keeps the last `startup_mark` that is a string of at
/// most 64 UTF-16 units; `vie` reports it and its age on the timeout.
#[tokio::test(start_paused = true)]
async fn startup_timeout_reports_the_last_startup_mark_and_its_age() {
    let transport = stalled(false);
    transport.push(keep_alive(json!("early")));
    let startup = tokio::spawn(startup_with_transport(
        ClaudeAgentOptions::default(),
        transport.boxed(),
        None,
    ));
    tokio::time::sleep(Duration::from_secs(20)).await;
    // 64 UTF-16 units (128 bytes): kept.
    let kept = "\u{1F389}".repeat(32);
    transport.push(keep_alive(json!(kept)));
    tokio::time::sleep(Duration::from_secs(10)).await;
    // 66 units in 33 chars, and a number: ignored.
    transport.push(keep_alive(json!("\u{1F389}".repeat(33))));
    transport.push(keep_alive(json!(5)));
    let error = startup.await.unwrap().err().expect("startup times out");
    assert_eq!(error.startup_mark(), Some(kept.as_str()));
    assert_eq!(error.startup_mark_age_ms(), Some(40_000));
}

#[tokio::test]
async fn claim_writes_overlay_claim_and_options_in_ts_order_then_the_prompt() {
    let transport = MockTransport::new();
    {
        let mut state = transport.lock();
        state.auto_control_responses = true;
        state.canned.insert(
            "claim_session".to_string(),
            json!({"subtype": "success", "response": {
                "cwd": "/canonical", "session_id": "s1", "parked_ms": 7, "sdk_mcp_settled": true,
                "initialize": {"commands": [{"name": "x", "description": "", "argumentHint": ""}]}
            }}),
        );
        state.canned.insert(
            "set_model".to_string(),
            json!({"subtype": "error", "error": "unknown model"}),
        );
    }
    let mut spare = mock_spare(&transport).await;

    // Hook keys are refused before anything is sent; the spare stays claimable.
    let refused = spare
        .claim("hi", {
            let mut claim_options = claim_at("/work");
            claim_options.settings = Some(settings(&[("hooks", json!({}))]));
            claim_options
        })
        .await;
    assert_eq!(
        refused.err().unwrap().telemetry_message(),
        Some("SpareProcess.claim(): hook settings cannot be applied at claim")
    );
    assert_eq!(requests(&transport).len(), 1);

    let client = spare
        .claim("hi", {
            let mut claim_options = claim_at("/work");
            claim_options.model = Some("bad".to_string());
            claim_options.permission_mode = Some(PermissionMode::Plan);
            claim_options.settings = Some(settings(&[
                ("effortLevel", json!("high")),
                ("model", json!("opus")),
            ]));
            claim_options
        })
        .await
        .unwrap();
    let error = tokio::time::timeout(WAIT, spare.claimed())
        .await
        .unwrap()
        .unwrap_err();
    // `model` was refused: the session runs without it.
    assert!(
        error
            .message
            .starts_with("option_not_applied: model: unknown model"),
        "{error}"
    );
    assert_eq!(error.metadata, telemetry_only("option_not_applied"));
    let claim = error.claim.expect("option_not_applied carries the claim");
    assert_eq!(
        (claim.session_id.as_str(), claim.cwd.as_str()),
        ("s1", "/canonical")
    );

    let sent = requests(&transport);
    let subtypes: Vec<&str> = sent
        .iter()
        .map(|r| r["subtype"].as_str().unwrap())
        .collect();
    assert_eq!(
        subtypes,
        [
            "initialize",
            "apply_flag_settings",
            "claim_session",
            "set_model",
            "apply_flag_settings"
        ]
    );
    assert_eq!(sent[1]["settings"], json!({"effortLevel": "high"}));
    assert_eq!(
        sent[2],
        json!({"subtype": "claim_session", "cwd": "/work", "sdk_mcp_servers": [],
               "include_initialize": true, "permission_mode": "plan"})
    );
    assert_eq!(sent[4]["settings"], json!({"model": "opus"}));
    // With an overlay the prompt follows the answers, once.
    let log = transport.lock().log.clone();
    let last_request = log.iter().rposition(|e| e == "write:control_request");
    assert!(
        transport.lock().position("write:user") > last_request,
        "{log:?}"
    );
    assert_eq!(transport.lock().writes_of("user").len(), 1);
    assert_eq!(
        client.initialization_result().await.unwrap().commands.len(),
        1
    );
    assert!(spare.claim("again", claim_at("/work")).await.is_err());
}

#[tokio::test]
async fn refused_claim_answers_the_prompt_with_not_claimed() {
    let transport = MockTransport::new();
    let mut spare = mock_spare(&transport).await;
    let client = spare.claim("hi", claim_at("/work")).await.unwrap();
    // Without an overlay the prompt goes before the claim's answer, as TS.
    assert_eq!(transport.lock().writes_of("user").len(), 1);
    // TS `claimSession`: the initialize answer now waits for the claim's.
    assert!(
        tokio::time::timeout(Duration::from_millis(50), client.initialization_result())
            .await
            .is_err()
    );
    let claim_id = transport
        .lock()
        .writes_of("control_request")
        .into_iter()
        .find(|w| w["request"]["subtype"] == "claim_session")
        .unwrap()["request_id"]
        .clone();
    transport.push(json!({"type": "control_response", "response": {
        "subtype": "error", "request_id": claim_id, "error": "not_a_spare: no claim awaited",
        "error_code": "not_a_spare"}}));
    let mut not_claimed = support::error_result_frame();
    not_claimed["subtype"] = json!("error_during_execution");
    not_claimed["errors"] = json!(["not_claimed: not_a_spare"]);
    transport.push(not_claimed);
    transport.push_item(ReadItem::Eof);

    let error = tokio::time::timeout(WAIT, spare.claimed())
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(error.message, "not_a_spare: no claim awaited");
    assert!(error.claim.is_none());
    // TS rejects `claimed` with the claim request's own error.
    assert_eq!(
        error.metadata.as_deref(),
        Some(&{
            let mut error_metadata = ErrorMetadata::default();
            error_metadata.telemetry_message =
                Some("Claude Code control request failed (claim_session)".into());
            error_metadata.error_class = Some("control_request_failed".into());
            error_metadata.error_code = Some("not_a_spare".into());
            error_metadata
        })
    );
    // A refused claim leaves the parked process's answer.
    let parked = tokio::time::timeout(WAIT, client.initialization_result()).await;
    assert!(parked.unwrap().unwrap().commands.is_empty());
    let messages: Vec<_> = client.receive_response().collect().await;
    assert!(
        format!("{messages:?}").contains("not_claimed"),
        "{messages:?}"
    );
    tokio::time::timeout(WAIT, spare.exited()).await.unwrap();
}

#[tokio::test]
async fn refused_claim_with_an_overlay_never_sends_the_prompt() {
    let transport = MockTransport::new();
    {
        let mut state = transport.lock();
        state.auto_control_responses = true;
        state.canned.insert(
            "claim_session".to_string(),
            json!({"subtype": "error", "error": "permission_mode_not_claimable: bypassPermissions"}),
        );
    }
    let mut spare = mock_spare(&transport).await;
    let mut options = claim_at("/work");
    options.settings = Some(settings(&[("effortLevel", json!("high"))]));
    let _client = spare.claim("hi", options).await.unwrap();
    let error = tokio::time::timeout(WAIT, spare.claimed())
        .await
        .unwrap()
        .unwrap_err();
    assert!(error.message.starts_with("permission_mode_not_claimable"));
    // The process is let go: stdin closes so it exits once it has answered.
    transport
        .wait_until("stdin closed", |state| state.input_closed)
        .await;
    assert!(transport.lock().writes_of("user").is_empty());
}

#[tokio::test]
async fn refused_overlay_closes_the_claimed_process_without_the_prompt() {
    let transport = MockTransport::new();
    {
        let mut state = transport.lock();
        state.auto_control_responses = true;
        state.canned.insert(
            "apply_flag_settings".to_string(),
            json!({"subtype": "error", "error": "invalid effortLevel"}),
        );
    }
    let mut spare = mock_spare(&transport).await;
    let mut options = claim_at("/work");
    options.settings = Some(settings(&[("effortLevel", json!("x"))]));
    let _client = spare.claim("hi", options).await.unwrap();
    let error = tokio::time::timeout(WAIT, spare.claimed())
        .await
        .unwrap()
        .unwrap_err();
    assert!(error
        .message
        .starts_with("settings_not_applied: invalid effortLevel"));
    assert_eq!(error.metadata, telemetry_only("settings_not_applied"));
    assert!(error.claim.is_some());
    tokio::time::timeout(WAIT, spare.exited()).await.unwrap();
    assert!(transport.lock().closed);
    assert!(transport.lock().writes_of("user").is_empty());
}

#[tokio::test]
async fn unclaimed_spare_that_exits_rejects_claimed_and_claim() {
    let transport = MockTransport::new();
    let mut spare = mock_spare(&transport).await;
    transport.push_item(ReadItem::Eof);
    tokio::time::timeout(WAIT, spare.exited()).await.unwrap();
    let error = spare.claimed().await.unwrap_err();
    assert!(error.message.starts_with("spare_exited"), "{error}");
    assert!(spare.claim("hi", claim_at("/work")).await.is_err());
}

#[tokio::test]
async fn closing_an_unclaimed_spare_rejects_claimed() {
    let transport = MockTransport::new();
    let mut spare = mock_spare(&transport).await;
    spare.close().await.unwrap();
    let error = spare.claimed().await.unwrap_err();
    assert!(error.message.starts_with("spare_closed"), "{error}");
    tokio::time::timeout(WAIT, spare.exited()).await.unwrap();
    assert!(spare.claim("hi", claim_at("/work")).await.is_err());
}

#[cfg(unix)]
async fn wait_for_exit(pid: &str) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while support::pid_alive(pid) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "CLI {pid} still running"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A refused claim lets the real process go while the session is still held.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn refused_claim_lets_the_cli_process_exit() {
    let (dir, script) = support::fake_cli(
        r#"printf '%s' "$$" > "$(dirname "$0")/pid"
answer_init
read -r overlay
printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s","response":{}}}\n' "$(request_id "$overlay")"
read -r claim
printf '{"type":"control_response","response":{"subtype":"error","request_id":"%s","error":"cwd_not_found: /nope"}}\n' "$(request_id "$claim")"
drain_stdin
"#,
    );
    let options = ClaudeAgentOptions::builder()
        .cli_path(script.to_string_lossy().to_string())
        .cwd(dir.to_string_lossy().to_string())
        .build();
    let mut spare = prewarm(options, None).await.unwrap();
    let pid = std::fs::read_to_string(dir.join("pid")).unwrap();
    let mut options = claim_at("/nope");
    options.settings = Some(settings(&[("effortLevel", json!("high"))]));
    let client = spare.claim("hi", options).await.unwrap();
    let error = tokio::time::timeout(WAIT, spare.claimed())
        .await
        .unwrap()
        .unwrap_err();
    assert!(error.message.starts_with("cwd_not_found"), "{error}");
    tokio::time::timeout(WAIT, spare.exited()).await.unwrap();
    wait_for_exit(&pid).await;
    drop(client);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `startup` asks the CLI for its start-up marks (TS `readsStartupMarks`)
/// and reports the last one when initialize times out.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn startup_asks_the_cli_for_startup_marks() {
    let (dir, script) = support::fake_cli(
        r#"printf '%s' "${CLAUDE_CODE_SDK_READS_STARTUP_MARKS-unset}" > "$(dirname "$0")/marks"
printf '{"type":"keep_alive","startup_mark":"plugins_loaded"}\n'
drain_stdin
"#,
    );
    let options = ClaudeAgentOptions::builder()
        .cli_path(script.to_string_lossy().to_string())
        .cwd(dir.to_string_lossy().to_string())
        .build();
    let error = startup(options, Some(3_000))
        .await
        .err()
        .expect("startup times out");
    assert_eq!(std::fs::read_to_string(dir.join("marks")).unwrap(), "1");
    assert_eq!(error.startup_mark(), Some("plugins_loaded"));
    assert!(error.startup_mark_age_ms().is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Dropping an unclaimed spare ends its process and removes its parking
/// directory.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dropped_spare_leaves_no_process_or_parking_directory() {
    let (dir, script) = support::fake_cli(
        r#"printf '%s' "$$" > "$(dirname "$0")/pid"
answer_init
drain_stdin
"#,
    );
    let config = dir.join("config");
    let mut env: std::collections::HashMap<String, String> = std::env::vars().collect();
    env.insert(
        "CLAUDE_CONFIG_DIR".to_string(),
        config.to_string_lossy().to_string(),
    );
    let options = ClaudeAgentOptions::builder()
        .cli_path(script.to_string_lossy().to_string())
        .env(env)
        .build();
    let spare = prewarm(options, None).await.unwrap();
    let pid = std::fs::read_to_string(dir.join("pid")).unwrap();
    let spares = config.join("spares");
    assert_eq!(std::fs::read_dir(&spares).unwrap().count(), 1);
    let exited = spare.exited();
    drop(spare);
    tokio::time::timeout(WAIT, exited).await.unwrap();
    wait_for_exit(&pid).await;
    let deadline = tokio::time::Instant::now() + WAIT;
    while std::fs::read_dir(&spares).unwrap().count() > 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "parking directory left"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Live: a spare from the real CLI takes a claim, answers the prompt, and
/// exits after the turn.
#[tokio::test]
#[ignore]
async fn real_claude_cli_prewarm_and_claim() {
    let mut spare = prewarm(ClaudeAgentOptions::default(), None).await.unwrap();
    let cwd = std::env::temp_dir().to_string_lossy().into_owned();
    let client = spare
        .claim("Reply with the single word: pong", claim_at(&cwd))
        .await
        .unwrap();
    let claim = spare.claimed().await.unwrap();
    assert!(!claim.session_id.is_empty());
    let messages: Vec<_> = client.receive_response().collect().await;
    assert!(messages.iter().all(|m| m.is_ok()), "{messages:?}");
    tokio::time::timeout(Duration::from_secs(60), spare.exited())
        .await
        .expect("the process exits after the single turn");
}

/// Live: a streamed claim runs each message as its own turn and the process
/// exits once the stream has ended.
#[tokio::test]
#[ignore]
async fn real_claude_cli_streamed_claim() {
    let mut spare = prewarm(ClaudeAgentOptions::default(), None).await.unwrap();
    let cwd = std::env::temp_dir().to_string_lossy().into_owned();
    let (tx, rx) = mpsc::unbounded();
    let client = spare
        .claim(QueryPrompt::messages(rx), claim_at(&cwd))
        .await
        .unwrap();
    for word in ["ping", "pong"] {
        tx.unbounded_send(user(&format!("Reply with the single word: {word}")))
            .unwrap();
        let messages: Vec<_> = client.receive_response().collect().await;
        assert!(
            format!("{messages:?}").to_lowercase().contains(word),
            "{messages:?}"
        );
    }
    spare.claimed().await.unwrap();
    drop(tx);
    tokio::time::timeout(Duration::from_secs(60), spare.exited())
        .await
        .expect("the process exits once the stream has ended");
}

/// Live: the real CLI refuses a claim on a missing folder and answers the
/// prompt with a `not_claimed` error result.
#[tokio::test]
#[ignore]
async fn real_claude_cli_refused_claim_gets_not_claimed() {
    let mut spare = prewarm(ClaudeAgentOptions::default(), None).await.unwrap();
    let missing = std::env::temp_dir().join(format!("no-such-{}", uuid::Uuid::new_v4()));
    let client = spare
        .claim("hi", claim_at(&missing.to_string_lossy()))
        .await
        .unwrap();
    let error = spare.claimed().await.unwrap_err();
    assert!(error.claim.is_none(), "{error:?}");
    let messages: Vec<_> = client.receive_response().collect().await;
    assert!(
        format!("{messages:?}").contains("not_claimed"),
        "{error}: {messages:?}"
    );
    tokio::time::timeout(Duration::from_secs(60), spare.exited())
        .await
        .expect("the refused spare exits");
}
