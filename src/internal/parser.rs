//! Wire JSON -> [`Message`], using `claude_codes::ClaudeOutput`.
//!
//! - Not an object, or no string `type`: a [`MessageParseError`].
//! - A `type` `ClaudeOutput` knows: [`Message::Output`], or a
//!   [`MessageParseError`] (serde error and raw data) when its payload does
//!   not parse.
//! - Any other `type`: [`Message::Unknown`] with the raw value.
//!
//! Control frames never get here: the runtime routes them first.

use claude_codes::ClaudeOutput;
use serde::Deserialize;
use serde_json::Value;

use crate::error::{ClaudeSDKError, MessageParseError, Result};
use crate::types::Message;

pub fn parse_message_line(line: &str) -> Result<Message> {
    let value = serde_json::from_str::<Value>(line)?;
    parse_message_value(value)
}

pub fn parse_message_value(value: Value) -> Result<Message> {
    let Some(message_type) = value.get("type").and_then(Value::as_str) else {
        let reason = if value.is_object() {
            "CLI message has no string 'type' field".to_string()
        } else {
            format!("CLI message is not a JSON object: {value}")
        };
        return Err(parse_error(reason, &value));
    };
    let parsed = if user_session_id_needs_fallback(&value) {
        let mut normalized = value.clone();
        normalized["session_id"] = Value::Null;
        if let Some(object) = normalized.as_object_mut() {
            object.remove("sessionId");
        }
        ClaudeOutput::deserialize(&normalized)
    } else {
        ClaudeOutput::deserialize(&value)
    };
    match parsed {
        Ok(output) => Ok(Message::Output(output)),
        Err(_) if !is_known_type(message_type) => Ok(Message::Unknown(value)),
        Err(error) => Err(parse_error(
            format!("Failed to parse CLI '{message_type}' message: {error}"),
            &value,
        )),
    }
}

/// TS `SDKUserMessage.session_id` may be absent or any string (TS `query()`
/// writes `""`), but `claude_codes::UserMessage` needs a UUID or `null`.
/// Such a user message parses with `session_id: None`.
fn user_session_id_needs_fallback(value: &Value) -> bool {
    if value.get("type").and_then(Value::as_str) != Some("user") {
        return false;
    }
    let id = value.get("session_id").or_else(|| value.get("sessionId"));
    !id.is_some_and(|id| {
        id.is_null()
            || id
                .as_str()
                .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
    })
}

/// Whether `ClaudeOutput` knows this top-level `type`. Its Deserialize impl
/// answers `unknown_variant` for an unknown `type`; probing a bare
/// `{"type": ..}` keeps a payload's nested unknown variant from looking alike.
fn is_known_type(message_type: &str) -> bool {
    let probe = ClaudeOutput::deserialize(&serde_json::json!({ "type": message_type }));
    let unknown = format!("unknown variant `{message_type}`");
    !probe.is_err_and(|error| error.to_string().starts_with(&unknown))
}

fn parse_error(reason: impl Into<String>, value: &Value) -> ClaudeSDKError {
    let mut error = MessageParseError::new(reason);
    if let Value::Object(data) = value {
        error = error.with_data(data.clone());
    }
    ClaudeSDKError::MessageParse(error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn known_message_parses_to_output() {
        let message = parse_message_value(json!({
            "type": "assistant",
            "message": {
                "id": "msg_1", "role": "assistant", "model": "claude-sonnet-4-5",
                "content": [{"type": "text", "text": "hi"}]
            },
            "session_id": "s1"
        }))
        .unwrap();
        let Message::Output(ClaudeOutput::Assistant(assistant)) = message else {
            panic!("expected assistant output, got {message:?}");
        };
        assert_eq!(assistant.message.id, "msg_1");
    }

    #[test]
    fn unknown_top_level_type_keeps_raw_json() {
        let raw = json!({"type": "brand_new_event", "payload": {"x": 1}});
        let message = parse_message_value(raw.clone()).unwrap();
        assert!(matches!(message, Message::Unknown(ref value) if *value == raw));
    }

    #[test]
    fn corrupt_known_message_is_a_parse_error() {
        let raw = json!({"type": "assistant", "session_id": "s1"});
        let Err(ClaudeSDKError::MessageParse(error)) = parse_message_value(raw.clone()) else {
            panic!("expected a MessageParseError");
        };
        assert!(error.message.contains("'assistant'"), "{}", error.message);
        assert!(
            error.message.contains("missing field `message`"),
            "{}",
            error.message
        );
        assert_eq!(error.data.map(Value::Object), Some(raw));
    }

    #[test]
    fn user_session_id_accepts_every_ts_form() {
        let uuid = "11111111-1111-4111-8111-111111111111";
        let cases = [
            (None, None),
            (Some(json!(null)), None),
            (Some(json!("")), None),
            (Some(json!("default")), None),
            (Some(json!(uuid)), Some(uuid)),
        ];
        for (key, replay) in [
            ("session_id", false),
            ("session_id", true),
            ("sessionId", false),
        ] {
            for (session_id, expected) in &cases {
                let mut raw = json!({
                    "type": "user",
                    "message": {"role": "user", "content": "hi"},
                    "parent_tool_use_id": null
                });
                if replay {
                    raw["isReplay"] = json!(true);
                    raw["uuid"] = json!(uuid);
                }
                if let Some(session_id) = session_id {
                    raw[key] = session_id.clone();
                }
                let message =
                    parse_message_value(raw.clone()).unwrap_or_else(|e| panic!("{raw}: {e}"));
                let Message::Output(ClaudeOutput::User(user)) = message else {
                    panic!("expected user output for {raw}");
                };
                assert_eq!(
                    user.session_id.map(|id| id.to_string()).as_deref(),
                    *expected,
                    "{raw}"
                );
            }
        }
    }

    #[test]
    fn missing_or_non_string_type_and_non_objects_are_parse_errors() {
        for raw in [json!({"subtype": "x"}), json!({"type": 5}), json!([1, 2])] {
            assert!(
                matches!(
                    parse_message_value(raw.clone()),
                    Err(ClaudeSDKError::MessageParse(_))
                ),
                "{raw}"
            );
        }
    }
}
