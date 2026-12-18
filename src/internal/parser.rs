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
use crate::types::{Message, SdkUserMessage};

/// Parse one line as TS `JSON.parse` does (see the crate's `json_parse`
/// notes on numbers and lone surrogates), then as [`parse_message_value`].
pub fn parse_message_line(line: &str) -> Result<Message> {
    let value = match crate::sessions::js::json_parse(line) {
        Some(value) => value,
        // serde_json's grammar is the same; it only words the error.
        None => serde_json::from_str::<Value>(line)?,
    };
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
    if message_type == "user" {
        return parse_user(value);
    }
    match ClaudeOutput::deserialize(&value) {
        Ok(output) => Ok(Message::Output(output)),
        Err(_) if !is_known_type(message_type) => Ok(Message::Unknown(value)),
        Err(error) => Err(known_type_error(message_type, error, &value)),
    }
}

/// TS `SDKUserMessage.session_id` may be absent or any string (TS `query()`
/// writes `""`), but `claude_codes::UserMessage` holds only a UUID: parse the
/// payload without it and keep the string beside it.
fn parse_user(value: Value) -> Result<Message> {
    let mut payload = value.clone();
    let object = payload.as_object_mut().expect("has a string type");
    let camel = object.remove("sessionId");
    // `claude_codes` requires the key, so it gets `null`.
    let snake = object.insert("session_id".into(), Value::Null);
    let session_id = Option::<String>::deserialize(snake.or(camel).unwrap_or(Value::Null))
        .map_err(|error| known_type_error("user", error, &value))?;
    match ClaudeOutput::deserialize(&payload) {
        Ok(ClaudeOutput::User(payload)) => Ok(Message::User(SdkUserMessage {
            payload,
            session_id,
        })),
        Ok(other) => unreachable!("a user message parsed as {other:?}"),
        Err(error) => Err(known_type_error("user", error, &value)),
    }
}

fn known_type_error(
    message_type: &str,
    error: impl std::fmt::Display,
    value: &Value,
) -> ClaudeSDKError {
    parse_error(
        format!("Failed to parse CLI '{message_type}' message: {error}"),
        value,
    )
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
    fn user_session_id_is_kept_as_received_and_round_trips() {
        let uuid = "11111111-1111-4111-8111-111111111111";
        let cases = [None, Some(""), Some("default"), Some(uuid)];
        for (key, replay) in [
            ("session_id", false),
            ("session_id", true),
            ("sessionId", false),
        ] {
            for session_id in cases {
                let mut raw = json!({
                    "type": "user",
                    "message": {"role": "user", "content": [{"type": "text", "text": "hi"}]}
                });
                if replay {
                    raw["isReplay"] = json!(true);
                    raw["uuid"] = json!(uuid);
                }
                if let Some(session_id) = session_id {
                    raw[key] = json!(session_id);
                }
                let message =
                    parse_message_value(raw.clone()).unwrap_or_else(|e| panic!("{raw}: {e}"));
                let Message::User(ref user) = message else {
                    panic!("expected a user message for {raw}");
                };
                assert_eq!(user.session_id.as_deref(), session_id, "{raw}");
                assert_eq!(user.payload.session_id, None, "{raw}");
                assert_eq!(user.payload.is_replay, replay.then_some(true), "{raw}");

                let mut expected = raw.clone();
                if let Some(id) = expected.as_object_mut().unwrap().remove("sessionId") {
                    expected["session_id"] = id;
                }
                assert_eq!(serde_json::to_value(&message).unwrap(), expected, "{raw}");
            }
        }
    }

    #[test]
    fn user_null_session_id_is_absent_and_a_non_string_one_is_corrupt() {
        let raw = json!({"type": "user", "message": {"role": "user", "content": "hi"}, "session_id": null});
        let Ok(Message::User(user)) = parse_message_value(raw) else {
            panic!("expected a user message");
        };
        assert_eq!(user.session_id, None);

        let raw =
            json!({"type": "user", "message": {"role": "user", "content": "hi"}, "session_id": 7});
        assert!(matches!(
            parse_message_value(raw),
            Err(ClaudeSDKError::MessageParse(error)) if error.message.contains("'user'")
        ));
        let raw = json!({"type": "user", "session_id": "s"});
        assert!(matches!(
            parse_message_value(raw),
            Err(ClaudeSDKError::MessageParse(error)) if error.message.contains("missing field `message`")
        ));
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
