//! Alpha `startup` / `prewarm`: what they write and how a claim settles.

mod support;

use sei_claude_agent_sdk::alpha::{prewarm_with_transport, startup_with_transport, ClaimOptions};
use sei_claude_agent_sdk::{ClaudeAgentOptions, PermissionMode};
use serde_json::{json, Value};
use support::MockTransport;

fn requests(transport: &MockTransport) -> Vec<Value> {
    transport
        .lock()
        .writes_of("control_request")
        .into_iter()
        .map(|write| write["request"].clone())
        .collect()
}

#[tokio::test]
async fn startup_initializes_before_the_prompt() {
    let transport = MockTransport::new();
    let warm = startup_with_transport(ClaudeAgentOptions::default(), transport.boxed(), None)
        .await
        .unwrap();
    assert_eq!(requests(&transport)[0]["subtype"], "initialize");
    assert!(transport.lock().writes_of("user").is_empty());
    let client = warm.query("hi").await.unwrap();
    assert_eq!(transport.lock().writes_of("user").len(), 1);
    drop(client);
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
    let options = ClaudeAgentOptions {
        cwd: Some("/tmp".to_string()),
        ..Default::default()
    };
    let mut spare = prewarm_with_transport(options, transport.boxed(), None)
        .await
        .unwrap();

    // Hook keys are refused before anything is sent; the spare stays claimable.
    let mut hooks = serde_json::Map::new();
    hooks.insert("hooks".to_string(), json!({}));
    let refused = spare
        .claim(
            "hi",
            ClaimOptions {
                cwd: "/work".to_string(),
                settings: Some(hooks),
                ..Default::default()
            },
        )
        .await;
    assert!(refused.is_err());
    assert_eq!(requests(&transport).len(), 1);

    let mut settings = serde_json::Map::new();
    settings.insert("effortLevel".to_string(), json!("high"));
    settings.insert("model".to_string(), json!("opus"));
    let claimed = spare
        .claim(
            "hi",
            ClaimOptions {
                cwd: "/work".to_string(),
                model: Some("bad".to_string()),
                permission_mode: Some(PermissionMode::Plan),
                settings: Some(settings),
                ..Default::default()
            },
        )
        .await
        .unwrap();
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
    assert_eq!(claimed.claim.session_id, "s1");
    assert_eq!(claimed.claim.cwd, "/canonical");
    assert_eq!(claimed.options_not_applied.len(), 1);
    assert!(claimed.options_not_applied[0].starts_with("model: "));
    assert_eq!(
        claimed
            .client
            .initialization_result()
            .unwrap()
            .commands
            .len(),
        1
    );
    assert_eq!(transport.lock().writes_of("user").len(), 1);
    assert!(spare.claim("again", ClaimOptions::default()).await.is_err());
}

/// Live: a spare from the real CLI takes a claim and answers the prompt.
#[tokio::test]
#[ignore]
async fn real_claude_cli_prewarm_and_claim() {
    use futures::StreamExt;
    let mut spare = sei_claude_agent_sdk::alpha::prewarm(ClaudeAgentOptions::default(), None)
        .await
        .unwrap();
    let cwd = std::env::temp_dir().to_string_lossy().into_owned();
    let claimed = spare
        .claim(
            "Reply with the single word: pong",
            ClaimOptions {
                cwd,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(!claimed.claim.session_id.is_empty());
    let mut client = claimed.client;
    let messages: Vec<_> = client.receive_response().collect().await;
    assert!(messages.iter().all(|m| m.is_ok()), "{messages:?}");
    client.disconnect().await.unwrap();
}
