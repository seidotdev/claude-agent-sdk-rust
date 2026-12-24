//! Lite (head/tail) session metadata parsing shared by the local-disk and
//! `SessionStore` paths: string scans over the first and last 64 KiB.

use crate::sessions::js_date::js_date_parse;
use crate::sessions::prompt::{
    find_from, is_js_space, js_trim, js_trim_end, prompt_text, PromptMode,
};
use crate::sessions::SDKSessionInfo;
use serde_json::Value;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Size of the head/tail buffer for lite metadata reads.
pub(crate) const LITE_READ_BUF_SIZE: usize = 65536;

/// Result of reading a session file's head, tail, mtime and size.
#[derive(Debug, Clone)]
pub(crate) struct LiteSessionFile {
    pub mtime: i64,
    pub size: i64,
    pub head: String,
    pub tail: String,
}

/// TS `vl`: stat + first/last 64 KiB of a regular file, not followed
/// when it is a link (and not blocking on a FIFO). `None` on any error or
/// for an empty file.
pub(crate) fn read_session_lite(file_path: &Path) -> Option<LiteSessionFile> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(not(unix))]
    if !std::fs::symlink_metadata(file_path).ok()?.is_file() {
        return None;
    }
    let mut file = options.open(file_path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() {
        return None;
    }
    let size = metadata.len();
    let mtime = js_mtime(&metadata);

    let mut head_bytes = Vec::with_capacity(LITE_READ_BUF_SIZE.min(size as usize));
    (&mut file)
        .take(LITE_READ_BUF_SIZE as u64)
        .read_to_end(&mut head_bytes)
        .ok()?;
    if head_bytes.is_empty() {
        return None;
    }
    let head = String::from_utf8_lossy(&head_bytes).into_owned();

    let tail_offset = size.saturating_sub(LITE_READ_BUF_SIZE as u64);
    let tail = if tail_offset == 0 {
        head.clone()
    } else {
        file.seek(SeekFrom::Start(tail_offset)).ok()?;
        let mut tail_bytes = Vec::with_capacity(LITE_READ_BUF_SIZE);
        file.take(LITE_READ_BUF_SIZE as u64)
            .read_to_end(&mut tail_bytes)
            .ok()?;
        String::from_utf8_lossy(&tail_bytes).into_owned()
    };

    Some(LiteSessionFile {
        mtime,
        size: size as i64,
        head,
        tail,
    })
}

/// Node's `stats.mtime.getTime()`: the modification time in milliseconds,
/// rounded (`Math.round`).
pub(crate) fn js_mtime(metadata: &std::fs::Metadata) -> i64 {
    let Ok(modified) = metadata.modified() else {
        return 0;
    };
    let ms = match modified.duration_since(std::time::UNIX_EPOCH) {
        Ok(after) => after.as_secs() as f64 * 1e3 + f64::from(after.subsec_nanos()) / 1e6,
        Err(before) => {
            let before = before.duration();
            -(before.as_secs() as f64 * 1e3 + f64::from(before.subsec_nanos()) / 1e6)
        }
    };
    (ms + 0.5).floor() as i64
}

/// TS `YT`: a raw JSON string body, unescaped when it holds a backslash
/// and parses, else as is.
pub(crate) fn unescape_json_string(raw: &str) -> String {
    if !raw.contains('\\') {
        return raw.to_string();
    }
    match serde_json::from_str::<Value>(&format!("\"{raw}\"")) {
        Ok(Value::String(value)) => value,
        _ => raw.to_string(),
    }
}

/// Scan for the closing quote of a raw JSON string starting at `start`,
/// skipping backslash escapes. Returns the index of the quote, or the scan end.
fn scan_string_end(bytes: &[u8], start: usize) -> (Option<usize>, usize) {
    let mut idx = start;
    while idx < bytes.len() {
        match bytes[idx] {
            b'\\' => idx += 2,
            b'"' => return (Some(idx), idx),
            _ => idx += 1,
        }
    }
    (None, idx)
}

fn field_patterns(key: &str) -> [String; 2] {
    [format!("\"{key}\":\""), format!("\"{key}\": \"")]
}

/// TS `xl`: the value after the first `"key":"` (else the first
/// `"key": "`).
pub(crate) fn first_string_field(text: &str, key: &str) -> Option<String> {
    let bytes = text.as_bytes();
    for pattern in field_patterns(key) {
        let Some(idx) = text.find(&pattern) else {
            continue;
        };
        let value_start = idx + pattern.len();
        if let (Some(end), _) = scan_string_end(bytes, value_start) {
            return Some(unescape_json_string(&text[value_start..end]));
        }
    }
    None
}

/// TS `X_`: the value of the last `"key":"` or `"key": "` in `text`. When
/// the last 8 KiB hold a `","key":"`, the scan starts there (TS `Oze`).
pub(crate) fn last_string_field(text: &str, key: &str) -> Option<String> {
    const WINDOW: usize = 8192;
    let patterns = field_patterns(key);
    let bytes = text.as_bytes();
    let near_end = find_from(
        text,
        &format!("\",{}", patterns[0]),
        text.len().saturating_sub(WINDOW),
    )
    .filter(|&at| at > 0 && bytes[at - 1] != b'\\' && !text[..at + 1].ends_with(&patterns[0]));
    near_end
        .and_then(|at| last_value_from(text, &patterns, at + 2))
        .or_else(|| last_value_from(text, &patterns, 0))
        .map(unescape_json_string)
}

/// TS `aK`: of every complete value after `from`, the one whose pattern
/// starts last.
fn last_value_from<'a>(text: &'a str, patterns: &[String; 2], from: usize) -> Option<&'a str> {
    let bytes = text.as_bytes();
    let mut best: Option<(usize, &str)> = None;
    for pattern in patterns {
        let mut search = from;
        while let Some(at) = find_from(text, pattern, search) {
            let value_start = at + pattern.len();
            let (end, scanned) = scan_string_end(bytes, value_start);
            if let Some(end) = end {
                if best.is_none_or(|(best_at, _)| at > best_at) {
                    best = Some((at, &text[value_start..end]));
                }
            }
            search = scanned + 1;
        }
    }
    best.map(|(_, value)| value)
}

/// TS `qT`: scanning lines from the end, the string `key` of the first one
/// that holds `"key":` (and, with `entry_type`, `"type":"<entry_type>"`)
/// and parses as an object (of that type). `older` (TS `Er`) also takes
/// the spaced `"type": "<entry_type>"`, and reads a line that does not
/// parse from its last `{"type":"<entry_type>"` (an entry written after a
/// torn line). The value may be empty.
pub(crate) fn last_line_value(
    text: &str,
    key: &str,
    entry_type: Option<&str>,
    older: bool,
) -> Option<String> {
    let needle = format!("\"{key}\":");
    let types: Vec<String> = match entry_type {
        None => Vec::new(),
        Some(ty) if older => vec![format!("\"type\":\"{ty}\""), format!("\"type\": \"{ty}\"")],
        Some(ty) => vec![format!("\"type\":\"{ty}\"")],
    };
    for line in text.rsplit('\n') {
        if !line.contains(&needle) || !(types.is_empty() || types.iter().any(|t| line.contains(t)))
        {
            continue;
        }
        let mut value = line_value(line, key, entry_type);
        if let (Err(()), true, Some(first)) = (&value, older, types.first()) {
            value = match line.rfind(&format!("{{{first}")) {
                Some(at) if at > 0 && !matches!(line.as_bytes()[at - 1], b':' | b',' | b'[') => {
                    line_value(&line[at..], key, entry_type)
                }
                _ => Err(()),
            };
        }
        if let Ok(Some(value)) = value {
            return Some(value);
        }
    }
    None
}

/// TS `lK`: `Err` when `line` does not parse, else its string `key` when it
/// is an object (of `entry_type`).
fn line_value(line: &str, key: &str, entry_type: Option<&str>) -> Result<Option<String>, ()> {
    let value: Value = serde_json::from_str(line).map_err(|_| ())?;
    let Some(entry) = value.as_object() else {
        return Ok(None);
    };
    if entry_type.is_some_and(|ty| entry.get("type").and_then(Value::as_str) != Some(ty)) {
        return Ok(None);
    }
    Ok(entry.get(key).and_then(Value::as_str).map(String::from))
}

/// TS `Er`: `key` of the last `custom-title`, `ai-title` or `tag` entry.
pub(crate) fn last_entry_value(text: &str, entry_type: &str) -> Option<String> {
    let key = match entry_type {
        "custom-title" => "customTitle",
        "ai-title" => "aiTitle",
        _ => "tag",
    };
    last_line_value(text, key, Some(entry_type), true)
}

/// TS `ZT`: the string `key` of the first line that holds `"key":` and
/// parses as an object with it.
fn first_line_value(text: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\":");
    text.split('\n')
        .filter(|line| line.contains(&needle))
        .find_map(|line| match serde_json::from_str::<Value>(line) {
            Ok(Value::Object(entry)) => entry.get(key)?.as_str().map(String::from),
            _ => None,
        })
}

/// The working directory a transcript records: the last `relocated`
/// entry's, else the first `cwd` line's (TS `AK`, `Q_ ?? ZT`). An empty one
/// counts.
pub(crate) fn recorded_cwd(lite: &LiteSessionFile) -> Option<String> {
    last_line_value(&lite.tail, "relocatedCwd", Some("relocated"), false)
        .or_else(|| first_line_value(&lite.head, "cwd"))
}

/// TS `Y2`: the session a `continued-in` entry in `tail` hands over to,
/// unless a later entry carries on here (an assistant turn that ended, TS
/// `g2e`, or a prompt). `None` when the handover names no valid id.
pub(crate) fn continued_in(tail: &str) -> Option<String> {
    const MARK: &str = "\"type\":\"continued-in\"";
    if !tail.contains(MARK) {
        return None;
    }
    for line in tail.rsplit('\n') {
        let marked = line.contains(MARK);
        let message = line.contains("\"type\":\"user\"") || line.contains("\"type\":\"assistant\"");
        if !(marked || message) {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let entry = value.as_object();
        if marked {
            if let Some(Value::String(id)) = entry
                .filter(|entry| entry.get("type").and_then(Value::as_str) == Some("continued-in"))
                .and_then(|entry| entry.get("continuedInSessionId"))
            {
                return crate::sessions::paths::is_valid_uuid(id).then(|| id.clone());
            }
        }
        if message && entry.is_some_and(carries_on) {
            return None;
        }
    }
    None
}

/// TS `g2e`: an assistant entry with a `stop_reason` that is no API error
/// (when it has TS `f2e`'s shape), else an entry with prompt text.
fn carries_on(entry: &serde_json::Map<String, Value>) -> bool {
    let error = entry.get("isApiErrorMessage");
    let message = entry.get("message");
    let assistant_shape = entry.get("type").and_then(Value::as_str) == Some("assistant")
        && matches!(error, None | Some(Value::Bool(_)))
        && match message {
            None => true,
            Some(Value::Object(message)) => matches!(
                message.get("stop_reason"),
                None | Some(Value::Null | Value::String(_))
            ),
            _ => false,
        };
    if assistant_shape {
        return error != Some(&Value::Bool(true))
            && matches!(
                message.and_then(|message| message.get("stop_reason")),
                Some(Value::String(_))
            );
    }
    prompt_text(entry, &mut String::new(), PromptMode::Stored).is_some()
}

fn user_lines(text: &str) -> impl Iterator<Item = &str> {
    text.split('\n')
        .filter(|line| line.contains("\"type\":\"user\"") || line.contains("\"type\": \"user\""))
}

/// TS `tS`: the prompt of the first user line of `head` that has one, else
/// the first `<command-name>` seen, else `""`.
pub(crate) fn first_prompt_from_head(head: &str, mode: PromptMode) -> String {
    let mut command_fallback = String::new();
    for line in user_lines(head) {
        if line.contains("\"tool_result\"")
            || line.contains("\"isMeta\":true")
            || line.contains("\"isMeta\": true")
            || line.contains("\"isCompactSummary\":true")
            || line.contains("\"isCompactSummary\": true")
        {
            continue;
        }
        let Ok(Value::Object(entry)) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if let Some(prompt) = prompt_text(&entry, &mut command_fallback, mode) {
            return prompt;
        }
    }
    command_fallback
}

/// TS `SK`: `"Image"` or `"Document"` for a session whose first such user
/// line (no tool result, not meta) sends one, else `""`.
fn attachment_summary(head: &str) -> &'static str {
    for line in user_lines(head) {
        if line.contains("\"tool_result\"")
            || line.contains("\"isMeta\":true")
            || line.contains("\"isMeta\": true")
        {
            continue;
        }
        if line.contains("\"type\":\"image\"") || line.contains("\"type\": \"image\"") {
            return "Image";
        }
        if line.contains("\"type\":\"document\"") || line.contains("\"type\": \"document\"") {
            return "Document";
        }
    }
    ""
}

/// TS `EK`: the text of the first user line that relays another session's
/// message (TS `bze`, `/<cross-session-message\b[^>]*>(?:\\n)+(?!<\/)((?:[^"\\]|\\[^n])+)/`
/// on the raw line), sanitized as a title.
fn cross_session_summary(head: &str) -> String {
    for line in user_lines(head) {
        if let Some(raw) = cross_session_text(line) {
            if !line.contains("\"tool_result\"") {
                return sanitize_title(&unescape_json_string(raw));
            }
        }
    }
    String::new()
}

fn cross_session_text(line: &str) -> Option<&str> {
    const TAG: &str = "<cross-session-message";
    let bytes = line.as_bytes();
    let mut search = 0;
    while let Some(at) = find_from(line, TAG, search) {
        search = at + 1;
        let after = at + TAG.len();
        if bytes
            .get(after)
            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
        {
            continue;
        }
        let Some(gt) = line[after..].find('>').map(|gt| after + gt + 1) else {
            continue;
        };
        let mut pos = gt;
        while line[pos..].starts_with("\\n") {
            pos += 2;
        }
        if pos == gt || line[pos..].starts_with("</") {
            continue;
        }
        let start = pos;
        while let Some(&b) = bytes.get(pos) {
            match b {
                b'"' => break,
                b'\\' => match line[pos + 1..].chars().next() {
                    Some(next) if next != 'n' => pos += 1 + next.len_utf8(),
                    _ => break,
                },
                _ => pos += 1,
            }
        }
        if pos > start {
            return Some(&line[start..pos]);
        }
    }
    None
}

/// TS `z_`: a title as shown: trimmed, cut to 200 code points, each run of
/// control or format characters and line or paragraph separators turned
/// into a space (a run of format characters holding a zero-width joiner or
/// non-joiner beside a non-ASCII, non-space character keeps its first one,
/// TS `VBe`),
/// trimmed again.
pub(crate) fn sanitize_title(text: &str) -> String {
    use unicode_general_category::{get_general_category, GeneralCategory};
    let category = |c: char| get_general_category(c);
    let is_hidden = |c: char| {
        matches!(
            category(c),
            GeneralCategory::Control | GeneralCategory::Format
        ) || matches!(c, '\u{2028}' | '\u{2029}')
    };
    let chars: Vec<char> = js_trim(text).chars().take(200).collect();
    let mut out = String::new();
    let mut at = 0;
    while at < chars.len() {
        if !is_hidden(chars[at]) {
            out.push(chars[at]);
            at += 1;
            continue;
        }
        let start = at;
        while at < chars.len() && is_hidden(chars[at]) {
            at += 1;
        }
        let run = &chars[start..at];
        let joiner = run
            .iter()
            .all(|&c| category(c) == GeneralCategory::Format)
            .then(|| {
                run.iter()
                    .copied()
                    .find(|c| matches!(c, '\u{200c}' | '\u{200d}'))
            })
            .flatten();
        let letter = |c: Option<&char>| c.is_some_and(|&c| !c.is_ascii() && !is_js_space(c));
        let beside_letter =
            letter(start.checked_sub(1).and_then(|i| chars.get(i))) || letter(chars.get(at));
        match joiner {
            Some(joiner) if beside_letter => out.push(joiner),
            _ => out.push(' '),
        }
    }
    js_trim(&out).to_string()
}

/// TS `Tc` (`i2e`): the title in the `custom-title.json` beside a transcript, as
/// shown ([`sanitize_title`]); `None` when absent, invalid or empty.
pub(crate) fn sidecar_title(transcript: &Path, session_id: &str) -> Option<String> {
    let path = transcript
        .with_file_name(session_id)
        .join("custom-title.json");
    let bytes = std::fs::read(path).ok()?;
    let value: Value = serde_json::from_str(&String::from_utf8_lossy(&bytes)).ok()?;
    let title = value.as_object()?.get("customTitle")?.as_str()?;
    Some(sanitize_title(title)).filter(|title| !title.is_empty())
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|value| !value.is_empty())
}

/// TS `Bl`: a session's info from its head and tail. `None` for a
/// sidechain session and one with nothing to show as its summary.
/// `sidecar_title` is the `custom-title.json` title (TS `Tc`), which ranks
/// below a title in the tail and above one in the head.
pub(crate) fn parse_session_info_from_lite(
    session_id: &str,
    lite: &LiteSessionFile,
    project_path: Option<&str>,
    sidecar_title: Option<String>,
) -> Option<SDKSessionInfo> {
    let head = lite.head.as_str();
    let tail = lite.tail.as_str();

    let first_line = head.split('\n').next().unwrap_or_default();
    if first_line.contains("\"isSidechain\":true") || first_line.contains("\"isSidechain\": true") {
        return None;
    }

    let custom_title = non_empty(last_entry_value(tail, "custom-title"))
        .or_else(|| non_empty(sidecar_title))
        .or_else(|| non_empty(last_entry_value(head, "custom-title")))
        .or_else(|| non_empty(last_entry_value(tail, "ai-title")))
        .or_else(|| non_empty(last_entry_value(head, "ai-title")));
    let first_prompt = non_empty(Some(first_prompt_from_head(head, PromptMode::Stored)));
    let created_at = non_empty(first_string_field(head, "timestamp"))
        .and_then(|timestamp| js_date_parse(&timestamp));
    let summary = custom_title
        .clone()
        .or_else(|| non_empty(last_line_value(tail, "lastPrompt", None, false)))
        .or_else(|| non_empty(last_line_value(tail, "summary", None, false)))
        .or_else(|| first_prompt.clone())
        .or_else(|| non_empty(Some(attachment_summary(head).to_string())))
        .or_else(|| non_empty(Some(cross_session_summary(head))))
        // 0.3.358: a session of voice-call turns only.
        .or_else(|| {
            [head, tail]
                .iter()
                .any(|text| {
                    text.contains(r#""subtype":"voice_call_talk""#)
                        || text.contains(r#""subtype": "voice_call_talk""#)
                })
                .then(|| "Voice call".to_string())
        })?;

    let git_branch = non_empty(last_string_field(tail, "gitBranch"))
        .or_else(|| non_empty(first_string_field(head, "gitBranch")));
    let cwd = non_empty(last_line_value(
        tail,
        "relocatedCwd",
        Some("relocated"),
        false,
    ))
    .or_else(|| non_empty(first_string_field(head, "cwd")))
    .or_else(|| non_empty(project_path.map(String::from)));
    let tag = non_empty(last_entry_value(tail, "tag"));

    Some(SDKSessionInfo {
        session_id: session_id.to_string(),
        summary,
        last_modified: lite.mtime,
        file_size: Some(lite.size),
        custom_title,
        first_prompt,
        git_branch,
        cwd,
        tag,
        created_at,
        archived: None,
    })
}

/// TS `IU`: compact JSON, one entry per line, `\n`-joined plus a trailing
/// newline.
pub(crate) fn entries_to_jsonl(entries: &[serde_json::Map<String, Value>]) -> String {
    let mut out = String::new();
    for entry in entries {
        out.push_str(&serde_json::to_string(entry).expect("JSON values always serialize"));
        out.push('\n');
    }
    out
}

/// Head/tail slices of an in-memory JSONL string (TS `PU`).
pub(crate) fn jsonl_to_lite(jsonl: &str, mtime: i64) -> LiteSessionFile {
    let bytes = jsonl.as_bytes();
    let size = bytes.len();
    let head = String::from_utf8_lossy(&bytes[..size.min(LITE_READ_BUF_SIZE)]).into_owned();
    let tail = if size > LITE_READ_BUF_SIZE {
        String::from_utf8_lossy(&bytes[size - LITE_READ_BUF_SIZE..]).into_owned()
    } else {
        head.clone()
    };
    LiteSessionFile {
        mtime,
        size: size as i64,
        head,
        tail,
    }
}

/// TS `pft`: the last line's `timestamp`, else now.
pub(crate) fn mtime_from_jsonl_tail(jsonl: &str) -> i64 {
    let trimmed = js_trim_end(jsonl);
    let last_line = &trimmed[trimmed.rfind('\n').map(|idx| idx + 1).unwrap_or(0)..];
    serde_json::from_str::<Value>(last_line)
        .ok()
        .and_then(|value| {
            value
                .get("timestamp")
                .and_then(Value::as_str)
                .and_then(js_date_parse)
        })
        .unwrap_or_else(|| chrono::Utc::now().timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Expected values from TS `xl`, `X_` and `Er` (0.3.352) run in node.
    #[test]
    fn field_readers_match_ts() {
        let fields = [
            (
                "{\"gitBranch\":\"one\"}\n{\"gitBranch\": \"two\"}\n{\"gitBranch\":\"th\\\"ree\"}",
                Some("one"),
                Some("th\"ree"),
            ),
            // The last value by position, whichever spacing it uses.
            (
                "{\"gitBranch\": \"two\"}\n{\"gitBranch\":\"one\"}",
                Some("one"),
                Some("one"),
            ),
            (
                "{\"gitBranch\":\"x\\u00e9\"}",
                Some("x\u{e9}"),
                Some("x\u{e9}"),
            ),
            ("{\"gitBranch\":\"open", None, None),
        ];
        for (text, first, last) in fields {
            assert_eq!(
                first_string_field(text, "gitBranch").as_deref(),
                first,
                "{text}"
            );
            assert_eq!(
                last_string_field(text, "gitBranch").as_deref(),
                last,
                "{text}"
            );
        }
        let entries = [
            // Only a `custom-title` entry names the title.
            (
                "{\"type\":\"custom-title\",\"customTitle\":\"A\"}\n{\"customTitle\":\"untyped\",\"type\":\"user\"}",
                "custom-title",
                Some("A"),
            ),
            // The last one wins, even when empty.
            (
                "{\"type\":\"custom-title\",\"customTitle\":\"A\"}\n{\"type\":\"custom-title\",\"customTitle\":\"\"}",
                "custom-title",
                Some(""),
            ),
            // A torn line is read from its last entry.
            (
                "{\"type\":\"user\",\"message\":{\"content\":\"tor{\"type\":\"custom-title\",\"customTitle\":\"B\"}",
                "custom-title",
                Some("B"),
            ),
            ("{\"type\": \"tag\", \"tag\": \"spaced\"}", "tag", Some("spaced")),
        ];
        for (text, entry_type, value) in entries {
            assert_eq!(
                last_entry_value(text, entry_type).as_deref(),
                value,
                "{text}"
            );
        }
    }

    /// Old transcripts escape non-ASCII as `\uXXXX`, new ones hold raw UTF-8.
    /// Both must read the same, also when a multi-byte char straddles the
    /// head's end or the tail's start.
    #[test]
    fn lite_reads_escaped_and_raw_utf8_split_at_window_edges() {
        let escape = |json: String| {
            json.chars()
                .map(|c| {
                    if c.is_ascii() {
                        return c.to_string();
                    }
                    let mut units = [0u16; 2];
                    c.encode_utf16(&mut units)
                        .iter()
                        .map(|unit| format!("\\u{unit:04x}"))
                        .collect()
                })
                .collect::<String>()
        };
        let line = |content: &str| {
            serde_json::json!({"type": "user", "message": {"content": content}}).to_string()
        };
        let build = |pad_head: usize, pad_tail: usize| {
            [
                line("Caf\u{e9} prompt"),
                line(&format!(
                    "{}{}",
                    "x".repeat(pad_head),
                    "\u{e9}".repeat(40_000)
                )),
                line(&format!(
                    "{}{}",
                    "\u{1f600}".repeat(20_000),
                    "x".repeat(pad_tail)
                )),
                serde_json::json!({"type": "custom-title", "customTitle": "Caf\u{e9} title"})
                    .to_string(),
            ]
            .join("\n")
                + "\n"
        };
        let raw = (0..4)
            .flat_map(|head| (0..4).map(move |tail| build(head, tail)))
            .find(|text| {
                !text.is_char_boundary(LITE_READ_BUF_SIZE)
                    && !text.is_char_boundary(text.len() - LITE_READ_BUF_SIZE)
            })
            .expect("some padding splits a char at both window edges");

        let dir = std::env::temp_dir().join(format!("claude-rust-lite-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        for text in [raw.clone(), escape(raw)] {
            let path = dir.join("s.jsonl");
            std::fs::write(&path, &text).unwrap();
            for lite in [read_session_lite(&path).unwrap(), jsonl_to_lite(&text, 0)] {
                let info = parse_session_info_from_lite("s", &lite, None, None).unwrap();
                assert_eq!(info.custom_title.as_deref(), Some("Caf\u{e9} title"));
                assert_eq!(info.first_prompt.as_deref(), Some("Caf\u{e9} prompt"));
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_session_of_voice_call_turns_is_titled_voice_call() {
        let jsonl =
            r#"{"type":"system","subtype":"voice_call_talk","timestamp":"2026-12-01T00:00:00Z"}"#;
        let info = parse_session_info_from_lite("s", &jsonl_to_lite(jsonl, 0), None, None).unwrap();
        assert_eq!(info.summary, "Voice call");
        let other = jsonl.replace("voice_call_talk", "other");
        assert!(parse_session_info_from_lite("s", &jsonl_to_lite(&other, 0), None, None).is_none());
    }
}
