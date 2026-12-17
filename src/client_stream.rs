use std::collections::HashMap;

use claude_codes::io::{ContentDelta, StreamEvent as ApiStreamEvent};
use claude_codes::{ClaudeOutput, ContentBlock, KnownSystemEvent, ToolResultContent};
use serde::Serialize;

use crate::client_types::{MessageResponse, StreamEvent};
use crate::error::error_result_text;
use crate::types::Message;

/// A typed value as a JSON map (`None` unless it serializes to an object).
pub(crate) fn json_map<T: Serialize>(value: &T) -> Option<HashMap<String, serde_json::Value>> {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::Object(map)) => Some(map.into_iter().collect()),
        _ => None,
    }
}

fn object(value: &serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
    value.as_object().cloned().unwrap_or_default()
}

fn tool_result_content(content: &ToolResultContent) -> serde_json::Value {
    match content {
        ToolResultContent::Text(text) => serde_json::Value::String(text.clone()),
        ToolResultContent::Structured(items) => serde_json::Value::Array(items.clone()),
    }
}

pub(crate) fn stream_events_from_message(
    message: &Message,
    fallback_session_id: &str,
) -> Vec<StreamEvent> {
    let Message::Output(output) = message else {
        return Vec::new();
    };
    match output {
        ClaudeOutput::Assistant(assistant) => {
            let content = &assistant.message;
            let mut events = Vec::new();
            for block in &content.content {
                match block {
                    ContentBlock::Text(text) => {
                        events.push(StreamEvent::ContentChunk(text.text.clone()));
                    }
                    ContentBlock::Thinking(thinking) => {
                        events.push(StreamEvent::ThinkingChunk {
                            thinking: thinking.thinking.clone(),
                            signature: Some(thinking.signature.clone()),
                        });
                    }
                    ContentBlock::ToolUse(tool) => {
                        events.push(StreamEvent::ToolUseStart {
                            id: tool.id.clone(),
                            name: tool.name.clone(),
                            input: object(&tool.input),
                        });
                    }
                    ContentBlock::ServerToolUse(tool) => {
                        events.push(StreamEvent::ToolUseStart {
                            id: tool.id.clone(),
                            name: tool.name.clone(),
                            input: object(&tool.input),
                        });
                    }
                    ContentBlock::ToolResult(result) => {
                        events.push(StreamEvent::ToolResult {
                            tool_use_id: result.tool_use_id.clone(),
                            content: result.content.as_ref().map(tool_result_content),
                            is_error: result.is_error,
                        });
                    }
                    ContentBlock::WebSearchToolResult(result) => {
                        events.push(StreamEvent::ToolResult {
                            tool_use_id: result.tool_use_id.clone(),
                            content: Some(result.content.clone()),
                            is_error: None,
                        });
                    }
                    _ => {}
                }
            }
            events.push(StreamEvent::Complete(MessageResponse {
                content: output.text_content().unwrap_or_default(),
                blocks: content.content.clone(),
                model: content.model.clone(),
                stop_reason: content
                    .stop_reason
                    .as_ref()
                    .map(|reason| reason.as_str().to_string()),
                session_id: if assistant.session_id.is_empty() {
                    fallback_session_id.to_string()
                } else {
                    assistant.session_id.clone()
                },
                // The CLI nests per-turn token usage inside `message.usage`.
                usage: content.usage.as_ref().and_then(json_map),
            }));
            events
        }
        ClaudeOutput::RateLimitEvent(event) => {
            vec![StreamEvent::RateLimit(event.rate_limit_info.clone())]
        }
        ClaudeOutput::StreamEvent(event) => {
            stream_events_from_api_event(&event.event, &event.session_id)
        }
        ClaudeOutput::Result(result) if result.is_error => vec![StreamEvent::Error(
            // The same text selection as the ResultError raised after an
            // error result (errors, then result, then subtype, then status).
            serde_json::to_value(output)
                .ok()
                .and_then(|value| value.as_object().map(error_result_text))
                .unwrap_or_else(|| "unknown error".to_string()),
        )],
        ClaudeOutput::Result(result) => vec![StreamEvent::TurnComplete(MessageResponse {
            content: String::new(),
            blocks: Vec::new(),
            model: String::new(),
            stop_reason: result.stop_reason.clone(),
            session_id: result.session_id.clone(),
            usage: result
                .usage
                .as_ref()
                .and_then(json_map)
                .or_else(|| result.model_usage.as_ref().and_then(json_map)),
        })],
        ClaudeOutput::ConversationReset(reset) => {
            vec![StreamEvent::ConversationReset(reset.clone())]
        }
        ClaudeOutput::System(system) => match system.as_known_system_event() {
            Some(KnownSystemEvent::MirrorError(mirror)) => vec![StreamEvent::Error(mirror.error)],
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

fn stream_events_from_api_event(event: &ApiStreamEvent, session_id: &str) -> Vec<StreamEvent> {
    match event {
        ApiStreamEvent::ContentBlockDelta(delta) => match &delta.delta {
            ContentDelta::Text(text) => vec![StreamEvent::ContentChunk(text.text.clone())],
            ContentDelta::Thinking(thinking) => vec![StreamEvent::ThinkingChunk {
                thinking: thinking.thinking.clone(),
                signature: None,
            }],
            _ => Vec::new(),
        },
        ApiStreamEvent::ContentBlockStart(start) => match &start.content_block {
            ContentBlock::ToolUse(tool) => vec![StreamEvent::ToolUseStart {
                id: tool.id.clone(),
                name: tool.name.clone(),
                input: object(&tool.input),
            }],
            ContentBlock::ServerToolUse(tool) => vec![StreamEvent::ToolUseStart {
                id: tool.id.clone(),
                name: tool.name.clone(),
                input: object(&tool.input),
            }],
            _ => Vec::new(),
        },
        ApiStreamEvent::MessageDelta(delta) => match &delta.usage {
            Some(serde_json::Value::Object(usage)) => {
                vec![StreamEvent::Complete(MessageResponse {
                    content: String::new(),
                    blocks: Vec::new(),
                    model: String::new(),
                    stop_reason: delta.delta.stop_reason.clone(),
                    session_id: session_id.to_string(),
                    usage: Some(usage.clone().into_iter().collect()),
                })]
            }
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::internal::parser::parse_message_value;

    #[test]
    fn assistant_message_complete_carries_nested_usage() {
        // The CLI nests usage inside `message.usage`. The Complete event must
        // surface those token counts so downstream providers can report them.
        let raw = serde_json::json!({
            "type": "assistant",
            "message": {
                "id": "msg_1",
                "role": "assistant",
                "model": "claude-sonnet-4-5",
                "stop_reason": "end_turn",
                "usage": {"input_tokens": 11, "output_tokens": 7},
                "content": [{"type": "text", "text": "hi"}]
            },
            "session_id": "sess_1",
            "uuid": "assistant-1"
        });
        let message = parse_message_value(raw).expect("valid assistant message");

        let events = stream_events_from_message(&message, "fallback");
        let complete = events
            .iter()
            .find_map(|event| match event {
                StreamEvent::Complete(response) => Some(response),
                _ => None,
            })
            .expect("expected a Complete event");

        let usage = complete.usage.as_ref().expect("usage should be present");
        assert_eq!(usage.get("input_tokens").and_then(|v| v.as_i64()), Some(11));
        assert_eq!(usage.get("output_tokens").and_then(|v| v.as_i64()), Some(7));
    }

    #[test]
    fn error_result_uses_result_error_text_selection() {
        let message = parse_message_value(serde_json::json!({
            "type": "result", "subtype": "success", "is_error": true,
            "duration_ms": 1, "duration_api_ms": 1, "num_turns": 1, "total_cost_usd": 0.0,
            "session_id": "s", "errors": [], "result": "  API Error: 529 overloaded "
        }))
        .unwrap();
        let events = stream_events_from_message(&message, "fallback");
        assert!(matches!(
            events.as_slice(),
            [StreamEvent::Error(text)] if text == "API Error: 529 overloaded"
        ));
    }

    #[test]
    fn conversation_reset_maps_to_its_own_event() {
        let message = parse_message_value(serde_json::json!({
            "type": "conversation_reset", "new_conversation_id": "c2",
            "uuid": "u", "session_id": "s"
        }))
        .unwrap();
        let events = stream_events_from_message(&message, "fallback");
        assert!(matches!(
            events.as_slice(),
            [StreamEvent::ConversationReset(reset)] if reset.new_conversation_id == "c2"
        ));
    }
}
