//! The prompt text of a transcript entry, as TS `Vs` reads it. The first
//! prompt of a listed session, the summary fold, the fork title and the
//! archive's "prompt sent later" check all go through [`prompt_text`].

use serde_json::{Map, Value};
use std::borrow::Cow;
use std::sync::OnceLock;

/// How [`prompt_text`] reads a plugin's prompt: as stored, or relabeled as
/// the transcript shows it (TS `Mz`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PromptMode {
    Stored,
    Shown,
}

/// The characters JS `\s` and `String.prototype.trim` take as whitespace
/// (WhiteSpace and LineTerminator). Unlike `char::is_whitespace`, U+FEFF is
/// one and U+0085 is not.
pub(crate) fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// JS `String.prototype.trim`.
pub(crate) fn js_trim(text: &str) -> &str {
    text.trim_matches(is_js_space)
}

/// JS `String.prototype.trimStart`.
pub(crate) fn js_trim_start(text: &str) -> &str {
    text.trim_start_matches(is_js_space)
}

/// JS `String.prototype.trimEnd`.
pub(crate) fn js_trim_end(text: &str) -> &str {
    text.trim_end_matches(is_js_space)
}

/// `text.find(needle)` from byte `from`, as JS `indexOf(needle, from)` for a
/// needle that starts with an ASCII character: `None` past the end.
pub(crate) fn find_from(text: &str, needle: &str, from: usize) -> Option<usize> {
    let mut from = from;
    while from < text.len() && !text.is_char_boundary(from) {
        from += 1;
    }
    text.get(from..)?.find(needle).map(|at| at + from)
}

/// TS `Vs`: the prompt text of `entry`, or `None` when it has none (not a
/// user entry, a meta or compact-summary entry, a tool result, or only
/// slash commands, tags and interruption notices). The first
/// `<command-name>` seen is kept in `command_fallback` (TS
/// `commandFallback`), once.
pub(crate) fn prompt_text(
    entry: &Map<String, Value>,
    command_fallback: &mut String,
    mode: PromptMode,
) -> Option<String> {
    if entry.get("type").and_then(Value::as_str) != Some("user") {
        return None;
    }
    let is_true = |key: &str| entry.get(key) == Some(&Value::Bool(true));
    if is_true("isMeta") || is_true("isCompactSummary") {
        return None;
    }
    let message = entry.get("message").filter(|message| js_truthy(message))?;
    let content = message
        .as_object()
        .and_then(|message| message.get("content"));
    let relabeled = match (mode, content) {
        (PromptMode::Shown, Some(Value::String(text))) => {
            plugin_prompt_shown(text, entry.get("pluginPrompt"))
        }
        _ => None,
    };
    let texts: Vec<&str> = match (&relabeled, content) {
        (Some(text), _) => vec![text.as_str()],
        (None, Some(Value::String(text))) => vec![text.as_str()],
        (None, Some(Value::Array(blocks))) => {
            let mut texts = Vec::new();
            for block in blocks.iter().filter_map(Value::as_object) {
                match block.get("type").and_then(Value::as_str) {
                    Some("tool_result") => return None,
                    Some("text") => texts.extend(block.get("text").and_then(Value::as_str)),
                    _ => {}
                }
            }
            texts
        }
        _ => Vec::new(),
    };
    let host_text = entry.get("hostText");
    for (index, &text) in texts.iter().enumerate() {
        let shown = match mode {
            PromptMode::Shown => with_host_text(text, host_text),
            PromptMode::Stored => Cow::Borrowed(text),
        };
        let joined = unwrap_pasted(&shown).replace('\n', " ");
        let text = js_trim(&joined);
        if text.is_empty() {
            continue;
        }
        if relabeled.is_none() {
            if let Some(name) = command_name(text) {
                if command_fallback.is_empty() {
                    *command_fallback = name.to_string();
                }
                continue;
            }
            if let Some(command) = bash_input(text) {
                return Some(format!("! {}", js_trim(command)));
            }
        }
        if skip_pattern().is_match(text) {
            let human = entry
                .get("origin")
                .and_then(Value::as_object)
                .and_then(|origin| origin.get("kind"))
                .and_then(Value::as_str)
                == Some("human");
            let last = texts.last() == Some(&texts[index]);
            let vscode = entry.get("entrypoint").and_then(Value::as_str) == Some("claude-vscode");
            if vscode && human && last && command_fallback.is_empty() {
                *command_fallback = truncate_prompt(text);
            }
            continue;
        }
        return Some(truncate_prompt(text));
    }
    None
}

/// TS `HW` (0.3.358): `text` as the transcript shows it, with each
/// `hostText` item's `text` replaced by its `shown` text (TS `S1e`, first
/// occurrence only). The original is kept when the result starts with a tag
/// (TS `_1e`) and the original does not.
fn with_host_text<'a>(text: &'a str, host_text: Option<&Value>) -> Cow<'a, str> {
    let Some(host_text) = host_text.filter(|value| js_truthy(value)) else {
        return Cow::Borrowed(text);
    };
    let mut replaced = text.to_string();
    if let Value::Array(items) = host_text {
        for item in items.iter().filter_map(Value::as_object) {
            let Some(find) = item
                .get("text")
                .and_then(Value::as_str)
                .filter(|t| !t.is_empty())
            else {
                continue;
            };
            let shown = item.get("shown").and_then(Value::as_str).unwrap_or("");
            replaced = replaced.replacen(find, shown, 1);
        }
    }
    let trimmed = js_trim(&replaced);
    // TS `_1e`: `^([^\n]*\n)?<(?!pasted_content )`.
    let tag_at = |rest: &str| {
        rest.strip_prefix('<')
            .is_some_and(|after| !after.starts_with("pasted_content "))
    };
    let starts_with_tag = tag_at(trimmed)
        || trimmed
            .split_once('\n')
            .is_some_and(|(_, rest)| tag_at(rest));
    if starts_with_tag && !text.starts_with('<') {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(trimmed.to_string())
    }
}

/// TS `yK`: the first entry with prompt text, else the first
/// `<command-name>` seen, else `""`.
pub(crate) fn first_prompt_in_entries(entries: &[Map<String, Value>], mode: PromptMode) -> String {
    let mut command_fallback = String::new();
    for entry in entries {
        if let Some(prompt) = prompt_text(entry, &mut command_fallback, mode) {
            return prompt;
        }
    }
    command_fallback
}

/// JS truthiness of a JSON value.
fn js_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// JS `/<command-name>(.*?)<\/command-name>/`: `.` stops at a line
/// terminator.
fn command_name(text: &str) -> Option<&str> {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new("<command-name>([^\r\n\u{2028}\u{2029}]*?)</command-name>")
            .expect("valid regex")
    });
    re.captures(text)
        .and_then(|captures| captures.get(1))
        .map(|name| name.as_str())
}

/// JS `/<bash-input>([\s\S]*?)<\/bash-input>/`: the text between the first
/// `<bash-input>` and the first `</bash-input>` after it.
fn bash_input(text: &str) -> Option<&str> {
    const OPEN: &str = "<bash-input>";
    let start = text.find(OPEN)? + OPEN.len();
    let end = text[start..].find("</bash-input>")? + start;
    Some(&text[start..end])
}

/// TS `LBe`, `/^(?:\s*<[a-z][\w-]*[\s>]|\[Request interrupted by user[^\]]*\])/`
/// without the `u` flag: JS `\s`, ASCII `\w`.
fn skip_pattern() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        const SPACE: &str = "\t\n\u{b}\u{c}\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}";
        regex::Regex::new(&format!(
            r"^(?:[{SPACE}]*<[a-z][A-Za-z0-9_-]*[{SPACE}>]|\[Request interrupted by user[^\]]*\])"
        ))
        .expect("valid regex")
    })
}

/// TS `Fz`: past 200 UTF-16 units, the first 200 (less a split surrogate
/// pair, TS `Ks`), trimmed, plus U+2026.
pub(crate) fn truncate_prompt(text: &str) -> String {
    const LIMIT: usize = 200;
    if text.encode_utf16().count() <= LIMIT {
        return text.to_string();
    }
    let (mut units, mut end) = (0, 0);
    for (at, c) in text.char_indices() {
        if units + c.len_utf16() > LIMIT {
            break;
        }
        units += c.len_utf16();
        end = at + c.len_utf8();
    }
    format!("{}\u{2026}", js_trim(&text[..end]))
}

/// TS `Uz`: `text` with each well-formed `<pasted_content id="xxxx">` block
/// replaced by its body (TS `PBe`).
pub(crate) fn unwrap_pasted(text: &str) -> Cow<'_, str> {
    const OPEN: &str = "<pasted_content id=\"";
    let bytes = text.as_bytes();
    let mut parts: Vec<&str> = Vec::new();
    let (mut kept, mut search) = (0, 0);
    let mut blocks = 0;
    while let Some(open) = find_from(text, OPEN, search) {
        let id_at = open + OPEN.len();
        let id = bytes.get(id_at..id_at + 4);
        let is_id = id.is_some_and(|id| id.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
        if !is_id || !text[id_at + 4..].starts_with("\">\n") {
            search = id_at;
            continue;
        }
        let body_at = id_at + 7;
        let close = format!("</pasted_content id=\"{}\">", &text[id_at..id_at + 4]);
        let Some(close_at) = find_from(text, &format!("\n{close}"), body_at - 1).map(|at| at + 1)
        else {
            break;
        };
        let mut start = open;
        for _ in 0..2 {
            if start > kept && bytes[start - 1] == b'\n' {
                start -= 1;
            }
        }
        if start > kept {
            parts.push(&text[kept..start]);
        }
        kept = close_at + close.len();
        for _ in 0..2 {
            if bytes.get(kept) == Some(&b'\n') {
                kept += 1;
            }
        }
        // An empty body: the closing line follows the opening one (JS `slice` gives "").
        parts.push(text.get(body_at..close_at - 1).unwrap_or(""));
        blocks += 1;
        search = kept;
    }
    if blocks == 0 {
        return Cow::Borrowed(text);
    }
    if kept < text.len() {
        parts.push(&text[kept..]);
    }
    Cow::Owned(parts.concat())
}

/// TS `Mz` (`xBe`): a plugin's prompt, stored as `The <plugin> plugin sent a
/// message:\n<text><notice>`, shown as `Prompt from the <plugin> plugin:
/// <text>`. `None` when `text` is not that shape.
fn plugin_prompt_shown(text: &str, plugin_prompt: Option<&Value>) -> Option<String> {
    const NOTICE: &str = "\n\nThis is how Claude Code surfaces a prompt a plugin submits between turns \u{2014} it starts this turn in the user's place. Address the message above.";
    const SUFFIX: &str = " plugin sent a message:\n";
    let plugin_text = plugin_prompt?
        .as_object()?
        .get("text")?
        .as_str()
        .filter(|text| !text.is_empty())?;
    let header = &text[..text.find('\n').map_or(0, |at| at + 1)];
    let rest = text.strip_prefix(header)?;
    let label = header.strip_prefix("The ")?.strip_suffix(SUFFIX)?;
    let shaped = !label.is_empty()
        && rest
            .strip_prefix(plugin_text)
            .is_some_and(|notice| notice == NOTICE);
    shaped.then(|| format!("Prompt from the {label} plugin: {plugin_text}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Expected values from TS `Vs` (0.3.352) run in node; the `hostText`
    /// cases follow TS `HW` (0.3.358).
    #[test]
    fn prompt_text_matches_ts_at_the_boundaries() {
        const NOTICE: &str = "\n\nThis is how Claude Code surfaces a prompt a plugin submits between turns \u{2014} it starts this turn in the user's place. Address the message above.";
        let a = |n: usize| "a".repeat(n);
        let user = |content: Value| json!({"type": "user", "message": {"role": "user", "content": content}});
        let with = |mut entry: Value, extra: Value| {
            entry
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            entry
        };
        let plugin = with(
            user(json!(format!(
                "The review plugin sent a message:\ndo it{NOTICE}"
            ))),
            json!({"pluginPrompt": {"text": "do it"}}),
        );
        let host = with(
            user(json!("run /deploy now")),
            json!({"hostText": [{"text": "/deploy", "shown": "Deploy"}, {"text": ""}, 3]}),
        );
        let stored = PromptMode::Stored;
        let cases: Vec<(Value, PromptMode, Option<String>, &str)> = vec![
            (user(json!(a(200))), stored, Some(a(200)), ""),
            (user(json!(a(201))), stored, Some(format!("{}\u{2026}", a(200))), ""),
            (user(json!(format!("{}\u{1f600}", a(199)))), stored, Some(format!("{}\u{2026}", a(199))), ""),
            (user(json!(format!("{}\u{1f600}x", a(198)))), stored, Some(format!("{}\u{1f600}\u{2026}", a(198))), ""),
            (user(json!(format!("{}{}b", a(195), " ".repeat(10)))), stored, Some(format!("{}\u{2026}", a(195))), ""),
            (
                user(json!("see:\n\n<pasted_content id=\"0a1f\">\nhello\nworld\n</pasted_content id=\"0a1f\">\n\nthanks")),
                stored,
                Some("see:hello worldthanks".into()),
                "",
            ),
            (user(json!("<pasted_content id=\"0A1F\">\nhello\n</pasted_content id=\"0A1F\">")), stored, None, ""),
            (user(json!("<pasted_content id=\"beef\">\n</pasted_content id=\"beef\">\nafter")), stored, Some("after".into()), ""),
            (
                user(json!("x <pasted_content id=\"beef\">\nbody")),
                stored,
                Some("x <pasted_content id=\"beef\"> body".into()),
                "",
            ),
            (
                user(json!("<pasted_content id=\"12ab\">\n<command-name>/review</command-name>\n</pasted_content id=\"12ab\">")),
                stored,
                None,
                "/review",
            ),
            (user(json!("<bash-input> git status </bash-input>")), stored, Some("! git status".into()), ""),
            (user(json!("</bash-input>ls<bash-input>")), stored, Some("</bash-input>ls<bash-input>".into()), ""),
            (user(json!("<command-name>a\rb</command-name> hi")), stored, None, ""),
            (user(json!("<ide_opened_file>f</ide_opened_file> please")), stored, None, ""),
            (user(json!("<Foo> hi")), stored, Some("<Foo> hi".into()), ""),
            (user(json!("[Request interrupted by user for tool use]")), stored, None, ""),
            (user(json!("[Request interrupted by user")), stored, Some("[Request interrupted by user".into()), ""),
            (user(json!("\u{85}hi")), stored, Some("\u{85}hi".into()), ""),
            (user(json!("\u{feff}hi")), stored, Some("hi".into()), ""),
            (user(json!([{"type": "text", "text": "hi"}, {"type": "tool_result", "content": "x"}])), stored, None, ""),
            (
                with(
                    user(json!([{"type": "text", "text": "<ide_selection>x</ide_selection>"}])),
                    json!({"entrypoint": "claude-vscode", "origin": {"kind": "human"}}),
                ),
                stored,
                None,
                "<ide_selection>x</ide_selection>",
            ),
            (plugin.clone(), PromptMode::Shown, Some("Prompt from the review plugin: do it".into()), ""),
            (
                plugin,
                stored,
                Some("The review plugin sent a message: do it  This is how Claude Code surfaces a prompt a plugin submits between turns \u{2014} it starts this turn in the user's place. Address the message above.".into()),
                "",
            ),
            (with(user(json!("hi")), json!({"isMeta": true})), stored, None, ""),
            // 0.3.358 `HW`: shown, each `hostText` item's text becomes its `shown`.
            (host.clone(), PromptMode::Shown, Some("run Deploy now".into()), ""),
            (host, stored, Some("run /deploy now".into()), ""),
            // A result that would start with a tag keeps the original text.
            (
                with(user(json!("Note <x> y")), json!({"hostText": [{"text": "Note ", "shown": ""}]})),
                PromptMode::Shown,
                Some("Note <x> y".into()),
                "",
            ),
        ];
        for (entry, mode, prompt, fallback) in cases {
            let mut command_fallback = String::new();
            let got = prompt_text(entry.as_object().unwrap(), &mut command_fallback, mode);
            assert_eq!(
                (got, command_fallback.as_str()),
                (prompt, fallback),
                "{entry}"
            );
        }
    }
}
