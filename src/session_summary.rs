//! TS `foldSessionSummary` (`yE`) and the summary-to-info mapping of a
//! store listing (`WY`).

use crate::session_store::{SessionKey, SessionStoreEntry, SessionSummaryEntry};
use crate::sessions::js_date::js_date_parse;
use crate::sessions::prompt::{prompt_text, PromptMode};
use crate::sessions::SDKSessionInfo;
use serde_json::{Map, Value};

/// Entry field -> summary key, last wins (TS `CYe`).
const LAST_WINS_FIELDS: &[(&str, &str)] = &[
    ("customTitle", "customTitle"),
    ("aiTitle", "aiTitle"),
    ("lastPrompt", "lastPrompt"),
    ("summary", "summaryHint"),
    ("gitBranch", "gitBranch"),
];

/// The keys earlier versions of this crate folded, and TS's names for them.
const LEGACY_KEYS: &[(&str, &str)] = &[
    ("is_sidechain", "isSidechain"),
    ("created_at", "createdAt"),
    ("first_prompt", "firstPrompt"),
    ("first_prompt_locked", "firstPromptLocked"),
    ("command_fallback", "commandFallback"),
    ("custom_title", "customTitle"),
    ("ai_title", "aiTitle"),
    ("last_prompt", "lastPrompt"),
    ("summary_hint", "summaryHint"),
    ("git_branch", "gitBranch"),
];

/// Fold a batch of appended entries into the running summary for `key`
/// (TS `foldSessionSummary`). `data` uses TS's keys, so a summary folded
/// here reads the same in the TS SDK. The result keeps `prev`'s `mtime`;
/// the store stamps its own (TS `options.mtime`).
pub fn fold_session_summary(
    prev: Option<&SessionSummaryEntry>,
    key: &SessionKey,
    entries: &[SessionStoreEntry],
) -> SessionSummaryEntry {
    let mut summary = match prev {
        Some(prev) => SessionSummaryEntry {
            session_id: prev.session_id.clone(),
            mtime: prev.mtime,
            data: current_keys(&prev.data),
        },
        None => SessionSummaryEntry {
            session_id: key.session_id.clone(),
            mtime: 0,
            data: Map::new(),
        },
    };
    for entry in entries {
        fold_entry(&mut summary.data, entry);
    }
    summary
}

/// TS `WY`: the listing row a summary describes, or `None` for a sidechain
/// session or one with nothing to show as its summary.
pub fn summary_entry_to_sdk_info(
    entry: &SessionSummaryEntry,
    project_path: Option<&str>,
) -> Option<SDKSessionInfo> {
    let data = current_keys(&entry.data);
    if data.get("isSidechain") == Some(&Value::Bool(true)) {
        return None;
    }
    let text = |key: &str| {
        data.get(key)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(String::from)
    };
    let first_prompt = if data.get("firstPromptLocked") == Some(&Value::Bool(true)) {
        text("firstPrompt")
    } else {
        text("commandFallback")
    };
    let custom_title = text("customTitle").or_else(|| text("aiTitle"));
    let summary = custom_title
        .clone()
        .or_else(|| text("lastPrompt"))
        .or_else(|| text("summaryHint"))
        .or_else(|| first_prompt.clone())?;

    Some(SDKSessionInfo {
        session_id: entry.session_id.clone(),
        summary,
        last_modified: entry.mtime,
        file_size: None,
        custom_title,
        first_prompt,
        git_branch: text("gitBranch"),
        cwd: text("cwd").or_else(|| {
            project_path
                .filter(|path| !path.is_empty())
                .map(String::from)
        }),
        tag: text("tag"),
        created_at: data.get("createdAt").and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_f64().map(|ms| ms as i64))
        }),
        archived: None,
    })
}

/// `data` with the keys earlier versions of this crate wrote renamed to
/// TS's, so their summaries still list and fold.
fn current_keys(data: &Map<String, Value>) -> Map<String, Value> {
    let mut data = data.clone();
    for (legacy, current) in LEGACY_KEYS {
        if let Some(value) = data.shift_remove(*legacy) {
            data.entry(*current).or_insert(value);
        }
    }
    data
}

fn fold_entry(data: &mut Map<String, Value>, entry: &SessionStoreEntry) {
    if !data.contains_key("isSidechain") {
        let sidechain = entry.get("isSidechain") == Some(&Value::Bool(true));
        data.insert("isSidechain".to_string(), Value::Bool(sidechain));
    }
    if !data.contains_key("createdAt") {
        if let Some(ms) = entry
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(js_date_parse)
        {
            data.insert("createdAt".to_string(), Value::from(ms));
        }
    }
    if !data.contains_key("cwd") {
        if let Some(cwd) = entry
            .get("cwd")
            .and_then(Value::as_str)
            .filter(|cwd| !cwd.is_empty())
        {
            data.insert("cwd".to_string(), Value::from(cwd));
        }
    }
    fold_first_prompt(data, entry);
    for (field, key) in LAST_WINS_FIELDS {
        if let Some(value) = entry.get(*field).and_then(Value::as_str) {
            data.insert((*key).to_string(), Value::from(value));
        }
    }
    let entry_type = entry.get("type").and_then(Value::as_str);
    if entry_type == Some("tag") {
        match entry
            .get("tag")
            .and_then(Value::as_str)
            .filter(|tag| !tag.is_empty())
        {
            Some(tag) => {
                data.insert("tag".to_string(), Value::from(tag));
            }
            None => {
                data.shift_remove("tag");
            }
        }
    }
    if entry_type == Some("relocated") {
        if let Some(cwd) = entry
            .get("relocatedCwd")
            .and_then(Value::as_str)
            .filter(|cwd| !cwd.is_empty())
        {
            data.insert("cwd".to_string(), Value::from(cwd));
        }
    }
}

/// TS `AYe`: the first prompt, once found, and the first `<command-name>`.
fn fold_first_prompt(data: &mut Map<String, Value>, entry: &SessionStoreEntry) {
    let truthy = |value: Option<&Value>| match value {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Number(n)) => n.as_f64().is_some_and(|n| n != 0.0),
        Some(_) => true,
    };
    if truthy(data.get("firstPromptLocked")) {
        return;
    }
    let had_fallback = truthy(data.get("commandFallback"));
    let mut fallback = match data.get("commandFallback") {
        Some(Value::String(text)) => text.clone(),
        Some(other) if had_fallback => other.to_string(),
        _ => String::new(),
    };
    let prompt = prompt_text(entry, &mut fallback, PromptMode::Stored);
    if !had_fallback && !fallback.is_empty() {
        data.insert("commandFallback".to_string(), Value::from(fallback));
    }
    if let Some(prompt) = prompt {
        data.insert("firstPrompt".to_string(), Value::from(prompt));
        data.insert("firstPromptLocked".to_string(), Value::Bool(true));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> SessionKey {
        SessionKey {
            project_key: "proj".to_string(),
            session_id: "session".to_string(),
            subpath: None,
        }
    }

    #[test]
    fn folds_first_prompt_and_last_wins_fields() {
        let entries = vec![
            serde_json::json!({
                "type": "user",
                "timestamp": "2026-05-08T10:00:00Z",
                "cwd": "/repo",
                "message": {"content": "<command-name>init</command-name>"}
            })
            .as_object()
            .unwrap()
            .clone(),
            serde_json::json!({
                "type": "user",
                "lastPrompt": "latest prompt",
                "gitBranch": "main",
                "message": {"content": [{"type": "text", "text": "Real prompt"}]}
            })
            .as_object()
            .unwrap()
            .clone(),
        ];

        let summary = fold_session_summary(None, &key(), &entries);

        assert_eq!(summary.session_id, "session");
        assert_eq!(summary.data["createdAt"], 1_778_234_400_000i64);
        assert_eq!(summary.data["cwd"], "/repo");
        assert_eq!(summary.data["commandFallback"], "init");
        assert_eq!(summary.data["firstPrompt"], "Real prompt");
        assert_eq!(summary.data["lastPrompt"], "latest prompt");
        assert_eq!(summary.data["gitBranch"], "main");
    }

    #[test]
    fn summaries_folded_with_the_old_keys_still_list_and_fold() {
        let old = SessionSummaryEntry {
            session_id: "session".to_string(),
            mtime: 7,
            data: serde_json::json!({
                "is_sidechain": false, "created_at": 5, "cwd": "/repo",
                "first_prompt": "old prompt", "first_prompt_locked": true, "custom_title": "Old title",
            })
            .as_object()
            .unwrap()
            .clone(),
        };
        let info = summary_entry_to_sdk_info(&old, None).unwrap();
        assert_eq!(info.summary, "Old title");
        assert_eq!(info.first_prompt.as_deref(), Some("old prompt"));
        assert_eq!(info.created_at, Some(5));

        let entry = serde_json::json!({"type": "user", "timestamp": "2026-05-08T10:00:00Z",
            "message": {"content": "new prompt"}});
        let folded =
            fold_session_summary(Some(&old), &key(), &[entry.as_object().unwrap().clone()]);
        assert_eq!(folded.data["firstPrompt"], "old prompt");
        assert_eq!(folded.data["createdAt"], 5);
        assert!(folded.data.get("first_prompt").is_none());
    }

    #[test]
    fn tag_entries_set_and_clear_tag() {
        let set_tag = serde_json::json!({"type": "tag", "tag": "important"})
            .as_object()
            .unwrap()
            .clone();
        let clear_tag = serde_json::json!({"type": "tag", "tag": ""})
            .as_object()
            .unwrap()
            .clone();

        let with_tag = fold_session_summary(None, &key(), &[set_tag]);
        assert_eq!(with_tag.data["tag"], "important");

        let without_tag = fold_session_summary(Some(&with_tag), &key(), &[clear_tag]);
        assert!(without_tag.data.get("tag").is_none());
    }
}
