//! The archived mark (TS `archiveSession` / `unarchiveSession`) and the
//! `includeProgrammatic` filter of `listSessions`.
//!
//! The mark lives beside the transcript in `<project>/<session_id>/archived.json`
//! as `{"archived":bool,"at":ISO,"by":"sdk"}`; the transcript is never touched.

use crate::sessions::lite::{
    command_name, extract_json_string_field, extract_last_json_string_field, iso_to_epoch_ms,
    LiteSessionFile,
};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Largest `archived.json` the readers accept, as TS.
const MAX_RECORD_BYTES: u64 = 4096;

/// A parsed `archived.json`.
pub(crate) struct ArchiveRecord {
    archived: bool,
    at_ms: i64,
}

fn record_path(transcript: &Path, session_id: &str) -> PathBuf {
    transcript.with_file_name(session_id).join("archived.json")
}

/// The record beside `transcript`, or `None` when absent, too large or invalid.
pub(crate) fn read_record(transcript: &Path, session_id: &str) -> Option<ArchiveRecord> {
    let path = record_path(transcript, session_id);
    if std::fs::metadata(&path).ok()?.len() > MAX_RECORD_BYTES {
        return None;
    }
    let value: Value = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    let archived = value.get("archived")?.as_bool()?;
    let at = chrono::DateTime::parse_from_rfc3339(value.get("at")?.as_str()?).ok()?;
    Some(ArchiveRecord {
        archived,
        at_ms: at.timestamp_millis(),
    })
}

/// TS `SDKSessionInfo.archived`: absent without a record, and `false` once a
/// human prompt was sent after the archive time.
pub(crate) fn archived_flag(record: Option<ArchiveRecord>, lite: &LiteSessionFile) -> Option<bool> {
    let record = record?;
    if !record.archived {
        return Some(false);
    }
    let later = |text: &str| has_prompt_after(text, record.at_ms);
    Some(!(later(&lite.tail) || (lite.head != lite.tail && later(&lite.head))))
}

/// Write the mark for `transcript` (TS writes `0600` under a `0700` folder).
pub(crate) fn write_record(
    transcript: &Path,
    session_id: &str,
    archived: bool,
) -> std::io::Result<()> {
    let path = record_path(transcript, session_id);
    let dir = path.parent().expect("record path has a parent");
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)?;
    let body = serde_json::json!({
        "archived": archived,
        "at": chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string(),
        "by": "sdk",
    })
    .to_string();
    // Write a sibling and rename, so a reader never sees a half-written record.
    let tmp = dir.join(format!(".archived.json.{}", uuid::Uuid::new_v4()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = options
        .open(&tmp)
        .and_then(|mut file| std::io::Write::write_all(&mut file, body.as_bytes()))
        .and_then(|()| std::fs::rename(&tmp, &path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

fn has_prompt_after(text: &str, at_ms: i64) -> bool {
    text.split('\n').any(|line| {
        (line.contains("\"user\"") || line.contains("\"queued_command\""))
            && !line.contains("\"tool_result\"")
            && serde_json::from_str::<Value>(line)
                .ok()
                .and_then(|entry| human_prompt_ms(&entry))
                .is_some_and(|ms| ms > at_ms)
    })
}

/// The time of an entry that is a prompt a person sent (TS `oVe`): a `user`
/// entry or a `queued_command` attachment, from a human origin, with text, an
/// image or a document and no tool result.
fn human_prompt_ms(entry: &Value) -> Option<i64> {
    let entry = entry.as_object()?;
    let timestamp = entry.get("timestamp")?.as_str()?;
    let unset = |object: &Map<String, Value>, key: &str| {
        matches!(object.get(key), None | Some(Value::Bool(false)))
    };
    let (content, origin) = match entry.get("type")?.as_str()? {
        "user" => {
            let flags = [
                "isCompactSummary",
                "isSidechain",
                "isVirtual",
                "isVisibleInTranscriptOnly",
                "isMeta",
                "textNotTyped",
                "handedOff",
                "queueSkipAttachments",
            ];
            let typed_ok = flags.iter().all(|key| unset(entry, key))
                && ["persist", "wakeupSource", "scheduledTaskId"]
                    .iter()
                    .all(|key| !entry.contains_key(*key))
                && matches!(entry.get("toolUseResult"), None | Some(Value::Null))
                && matches!(entry.get("promptSource"), None | Some(Value::String(_)))
                && entry.get("turnOrigin").is_none_or(|origin| {
                    matches!(origin.as_str(), Some("human" | "sdk" | "unknown"))
                });
            if !typed_ok {
                return None;
            }
            let message = entry.get("message")?.as_object()?;
            (message.get("content"), entry.get("origin"))
        }
        "attachment" => {
            let attachment = entry.get("attachment")?.as_object()?;
            let mode_ok = attachment
                .get("commandMode")
                .is_none_or(|mode| matches!(mode.as_str(), Some("prompt" | "bash")));
            if !unset(entry, "isSidechain")
                || attachment.get("type")?.as_str()? != "queued_command"
                || !unset(attachment, "isMeta")
                || !mode_ok
            {
                return None;
            }
            (attachment.get("prompt"), attachment.get("origin"))
        }
        _ => return None,
    };
    let origin = match origin {
        None => None,
        Some(origin) => Some(origin.as_object()?.get("kind")?.as_str()?),
    };
    if origin.is_some_and(|kind| kind != "human") {
        return None;
    }
    let blocks: Vec<&Map<String, Value>> = match content {
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_object()
                    .filter(|block| block.get("type").is_some_and(Value::is_string))
            })
            .collect::<Option<Vec<_>>>()
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    fn block_type(block: &Map<String, Value>) -> Option<&str> {
        block.get("type").and_then(Value::as_str)
    }
    if blocks
        .iter()
        .any(|block| block_type(block) == Some("tool_result"))
    {
        return None;
    }
    let texts: Vec<&str> = match content {
        Some(Value::String(text)) => vec![text.trim_start()],
        _ => blocks
            .iter()
            .map(|block| {
                block
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim_start()
            })
            .collect(),
    };
    let is_prompt = if origin.is_some() {
        texts.iter().any(|text| !text.is_empty())
            && !texts.iter().any(|text| text.starts_with("<command-name>"))
    } else {
        typed_prompt_text(content)
            || texts
                .iter()
                .any(|text| text.starts_with("<command-message>"))
    } || blocks
        .iter()
        .any(|block| matches!(block_type(block), Some("image" | "document")));
    if is_prompt {
        iso_to_epoch_ms(timestamp)
    } else {
        None
    }
}

/// Whether TS `Gs` finds prompt text in `content`: a text that is neither a
/// slash command, a leading XML-like tag nor an interruption notice.
// shortcut: TS first unwraps pasted-text blocks (`Sz`); a prompt that is only
// such a block reads as no prompt here. Port `Sz` if that case shows up.
fn typed_prompt_text(content: Option<&Value>) -> bool {
    static SKIP: OnceLock<regex::Regex> = OnceLock::new();
    let skip = SKIP.get_or_init(|| {
        regex::Regex::new(r"^(?:\s*<[a-z][\w-]*[\s>]|\[Request interrupted by user[^\]]*\])")
            .expect("valid regex")
    });
    let texts: Vec<&str> = match content {
        Some(Value::String(text)) => vec![text.as_str()],
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_object)
            .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|block| block.get("text").and_then(Value::as_str))
            .collect(),
        _ => Vec::new(),
    };
    texts.into_iter().any(|text| {
        let text = text.replace('\n', " ");
        let text = text.trim();
        !text.is_empty()
            && command_name(text).is_none()
            && ((text.contains("<bash-input>") && text.contains("</bash-input>"))
                || !skip.is_match(text))
    })
}

/// TS `Zz`: an SDK entrypoint, a nested terminal session or a daemon session.
pub(crate) fn is_programmatic(lite: &LiteSessionFile) -> bool {
    let (head, tail) = (lite.head.as_str(), lite.tail.as_str());
    let entrypoint = extract_json_string_field(head, "entrypoint")
        .or_else(|| extract_last_json_string_field(tail, "entrypoint"));
    if matches!(entrypoint.as_deref(), Some("sdk-cli" | "sdk-ts" | "sdk-py")) {
        return true;
    }
    const PARENT: &str = "\"parentUuid\":";
    let nested = |text: &str, at: usize| {
        let line = &text[at..text[at..].find('\n').map_or(text.len(), |end| at + end)];
        line.rfind("\"userType\":")
            .is_some_and(|start| line[start..].contains("\"nestedSession\":true"))
    };
    if let Some(first) = head.find(PARENT) {
        if nested(head, first) && nested(tail, tail.rfind(PARENT).unwrap_or(0)) {
            return true;
        }
    }
    let line = head
        .split('\n')
        .find(|line| line.contains(PARENT))
        .unwrap_or(head);
    matches!(
        extract_json_string_field(line, "sessionKind").as_deref(),
        Some("daemon" | "daemon-worker")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn lite(lines: &[Value]) -> LiteSessionFile {
        let text = lines
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        LiteSessionFile {
            mtime: 0,
            size: text.len() as i64,
            head: text.clone(),
            tail: text,
        }
    }

    fn user(text: &str, timestamp: &str) -> Value {
        json!({"type": "user", "timestamp": timestamp, "message": {"content": text}})
    }

    #[test]
    fn a_later_human_prompt_unarchives() {
        let record = || {
            Some(ArchiveRecord {
                archived: true,
                at_ms: iso_to_epoch_ms("2026-01-02T00:00:00Z").unwrap(),
            })
        };
        let before = lite(&[user("hi", "2026-01-01T00:00:00Z")]);
        assert_eq!(archived_flag(record(), &before), Some(true));
        let after = lite(&[user("hi again", "2026-01-03T00:00:00Z")]);
        assert_eq!(archived_flag(record(), &after), Some(false));
        // Not a typed prompt: meta lines, command output, tool results, other origins.
        for line in [
            json!({"type": "user", "isMeta": true, "timestamp": "2026-01-03T00:00:00Z", "message": {"content": "x"}}),
            user(
                "<local-command-stdout>x</local-command-stdout>",
                "2026-01-03T00:00:00Z",
            ),
            json!({"type": "user", "timestamp": "2026-01-03T00:00:00Z", "message": {"content": [{"type": "tool_result", "content": "x"}]}}),
            json!({"type": "user", "origin": {"kind": "task"}, "timestamp": "2026-01-03T00:00:00Z", "message": {"content": "x"}}),
        ] {
            assert_eq!(archived_flag(record(), &lite(&[line])), Some(true));
        }
        let queued = json!({"type": "attachment", "timestamp": "2026-01-03T00:00:00Z",
            "attachment": {"type": "queued_command", "prompt": "go", "origin": {"kind": "human"}}});
        assert_eq!(archived_flag(record(), &lite(&[queued])), Some(false));
        assert_eq!(archived_flag(None, &after), None);
    }

    #[test]
    fn programmatic_sessions_are_recognized() {
        let line = |extra: Value| {
            let mut entry = json!({"type": "user", "parentUuid": null});
            entry
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            lite(&[entry])
        };
        assert!(is_programmatic(&line(json!({"entrypoint": "sdk-ts"}))));
        assert!(!is_programmatic(&line(json!({"entrypoint": "cli"}))));
        assert!(is_programmatic(&line(
            json!({"userType": "external", "nestedSession": true})
        )));
        assert!(is_programmatic(&line(
            json!({"sessionKind": "daemon-worker"})
        )));
    }
}
