//! The CLI's settings-file parse (TS `Qi` for user, project and local
//! files, after managed-only keys are dropped): the depth cut, the
//! sanitizers (`Fs`), then the zod settings schema.
//!
//! The schema is data: `settings_schema.json`, which
//! `parity/extract_settings_schema.mjs` reads out of the TS bundle without
//! running it. This file interprets it with zod 4's semantics and holds the
//! bundle's custom functions (preprocess, transform, refine) as named
//! builtins, and the sanitizers, ported by hand.

use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::sync::OnceLock;

type JsonMap = Map<String, Value>;

/// The values nest at most this deep (TS `Ir`).
const MAX_DEPTH: usize = 64;
/// Hook events whose hooks may guard permissions (TS `Si`).
const GUARD_EVENTS: [&str; 3] = ["PreToolUse", "PermissionRequest", "PreSkillShellCommand"];
/// Keys whose values are not scanned for misplaced hooks (TS `Zm`).
const UNSCANNED: [&str; 9] = [
    "mcpServers",
    "managedMcpServers",
    "lspServers",
    "pluginConfigs",
    "enabledPlugins",
    "extraKnownMarketplaces",
    "env",
    "skillOverrides",
    "modelSettings",
];

pub(super) struct Schema {
    pub(super) doc: Value,
    /// Hook event names (TS `De`), from the `hooks` record's keys.
    hook_events: Vec<String>,
    /// Keys whose `null` value is dropped before parsing (TS `cl`).
    null_dropped: Vec<String>,
}

/// The keys honored only from managed settings that a file outside it
/// refuses at parse (TS `$O`), or, with `anyone_else`, also every other
/// non-admin source (TS `Xl`).
pub(super) fn refused_at_parse(anyone_else: bool) -> impl Iterator<Item = &'static str> {
    schema().doc["registry"]
        .as_object()
        .expect("registry")
        .iter()
        .filter(move |(_, entry)| match entry["refusedAtParse"].as_str() {
            Some(who) => entry["from"] == "managed" && (!anyone_else || who == "anyone_else"),
            None => false,
        })
        .map(|(key, _)| key.as_str())
}

pub(super) fn schema() -> &'static Schema {
    static SCHEMA: OnceLock<Schema> = OnceLock::new();
    SCHEMA.get_or_init(|| {
        let doc: Value =
            serde_json::from_str(include_str!("settings_schema.json")).expect("settings schema");
        let shape = doc["shape"].as_object().expect("shape");
        let hook_events = enum_values(&find(&shape["hooks"], "record")["key"]);
        let mut null_dropped: Vec<String> = [
            "strictKnownMarketplaces",
            "blockedMarketplaces",
            "strictPluginOnlyCustomization",
        ]
        .map(String::from)
        .to_vec();
        for row in doc["restrictive"].as_array().expect("restrictive") {
            let path = row["path"].as_array().expect("path");
            let Some(key) = path.first().and_then(Value::as_str) else {
                continue;
            };
            let simple = row["restrictive"].is_boolean() || row["restrictive"].is_string();
            if path.len() == 1
                && simple
                && !["strictPluginOnlyCustomization", "disableAllHooks"].contains(&key)
                && shape.get(key).is_some_and(|field| field["t"] != "catch")
            {
                null_dropped.push(key.to_string());
            }
        }
        Schema {
            doc,
            hook_events,
            null_dropped,
        }
    })
}

/// The first node of kind `t` under `node`, through wrappers.
pub(super) fn find<'a>(node: &'a Value, t: &str) -> &'a Value {
    let mut node = node;
    while node["t"] != t {
        node = match node["t"].as_str() {
            Some("optional" | "nullable" | "catch" | "check" | "default") => &node["inner"],
            Some("pipe") if node["in"]["t"] == "transform" => &node["out"],
            Some("pipe") => &node["in"],
            other => panic!("no {t} under {other:?}"),
        };
    }
    node
}

fn enum_values(node: &Value) -> Vec<String> {
    find(node, "enum")["values"]
        .as_array()
        .expect("values")
        .iter()
        .filter_map(|v| v.as_str().map(String::from))
        .collect()
}

pub(super) fn field(key: &str) -> &'static Value {
    &schema().doc["shape"][key]
}

/// TS `Qi` for a user, project or local settings document (managed-only
/// keys already dropped): the parsed settings, or `None` when the file does
/// not load (a schema error or a fatal sanitizer error).
pub(crate) fn parse_settings_document(doc: JsonMap) -> Option<JsonMap> {
    let (mut doc, cut) = depth_cut(doc);
    // TS `Hs`: a cut inside `hooks` written as nested arrays is fatal.
    if cut.contains("hooks") && doc.get("hooks").is_some_and(Value::is_array) {
        return None;
    }
    if !sanitize(&mut doc, false) {
        return None;
    }
    // TS `forDocument`: a passthrough object of the fields present.
    let input = Value::Object(doc);
    match parse_object_fields(
        input.as_object().expect("object"),
        schema().doc["shape"].as_object().expect("shape"),
        "passthrough",
        true,
    ) {
        Ok(Some(Value::Object(out))) => Some(out),
        _ => None,
    }
}

// ---- depth cut (TS `ts` / `vT`) --------------------------------------------

/// Copy `doc` with every container nested deeper than [`MAX_DEPTH`]
/// replaced by `null` (left out when it is an object holding only empty
/// objects); also the top-level keys a cut fell under.
pub(super) fn depth_cut(doc: JsonMap) -> (JsonMap, HashSet<String>) {
    fn copy(value: Value, depth: usize, top: &str, cut: &mut HashSet<String>) -> Option<Value> {
        let container = |v: &Value| v.is_object() || v.is_array();
        match value {
            Value::Object(map) => {
                let mut out = JsonMap::new();
                for (key, child) in map {
                    if container(&child) && depth >= MAX_DEPTH {
                        cut.insert(top.to_string());
                        if !all_empty_objects(&child) {
                            out.insert(key, Value::Null);
                        }
                    } else if let Some(child) = copy(child, depth + 1, top, cut) {
                        out.insert(key, child);
                    }
                }
                Some(Value::Object(out))
            }
            Value::Array(items) => Some(Value::Array(
                items
                    .into_iter()
                    .map(|child| {
                        if container(&child) && depth >= MAX_DEPTH {
                            cut.insert(top.to_string());
                            Value::Null
                        } else {
                            copy(child, depth + 1, top, cut).unwrap_or(Value::Null)
                        }
                    })
                    .collect(),
            )),
            other => Some(other),
        }
    }
    let mut cut = HashSet::new();
    let mut out = JsonMap::new();
    for (key, value) in doc {
        let copied = if value.is_object() || value.is_array() {
            copy(value, 2, &key.clone(), &mut cut)
        } else {
            Some(value)
        };
        if let Some(value) = copied {
            out.insert(key, value);
        }
    }
    (out, cut)
}

/// TS `vT`: an object whose values are all such objects.
pub(super) fn all_empty_objects(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|map| map.values().all(all_empty_objects))
}

// ---- zod interpreter -------------------------------------------------------

/// A parse result: `Ok(None)` is JS `undefined`; `Err` is a failed parse.
pub(super) type Parsed = Result<Option<Value>, ()>;

/// TS zod `optin` / `optout`: may the key be absent going in / coming out.
pub(super) fn optional_in(node: &Value) -> bool {
    match node["t"].as_str() {
        Some("optional" | "catch" | "default" | "undefined") => true,
        Some("nullable" | "check") => optional_in(&node["inner"]),
        Some("pipe") => optional_in(&node["in"]),
        Some("union") => node["options"]
            .as_array()
            .is_some_and(|o| o.iter().any(optional_in)),
        _ => false,
    }
}
pub(super) fn optional_out(node: &Value) -> bool {
    match node["t"].as_str() {
        Some("optional" | "undefined") => true,
        Some("nullable" | "check" | "catch") => optional_out(&node["inner"]),
        Some("pipe") => optional_out(&node["out"]),
        Some("union") => node["options"]
            .as_array()
            .is_some_and(|o| o.iter().any(optional_out)),
        _ => false,
    }
}

fn parse_object_fields(input: &JsonMap, shape: &JsonMap, mode: &str, present_only: bool) -> Parsed {
    let mut out = JsonMap::new();
    for (key, node) in shape {
        let present = input.contains_key(key);
        if !present && present_only {
            continue;
        }
        if !present {
            if optional_in(node) && optional_out(node) {
                continue;
            }
            match parse(node, None) {
                Ok(value) if optional_in(node) => {
                    if let Some(value) = value {
                        out.insert(key.clone(), value);
                    }
                }
                Err(()) if optional_in(node) && optional_out(node) => {}
                _ => return Err(()),
            }
            continue;
        }
        if let Some(value) = parse(node, input.get(key).cloned())? {
            out.insert(key.clone(), value);
        }
    }
    let unknown = input.iter().filter(|(key, _)| !shape.contains_key(*key));
    match mode {
        "passthrough" => {
            for (key, value) in unknown {
                if key != "__proto__" {
                    out.insert(key.clone(), value.clone());
                }
            }
        }
        "strict" if unknown.clone().next().is_some() => return Err(()),
        _ => {}
    }
    Ok(Some(Value::Object(out)))
}

pub(super) fn parse(node: &Value, input: Option<Value>) -> Parsed {
    let fail = Err(());
    match node["t"].as_str().unwrap_or("") {
        "optional" => match input {
            None => Ok(None),
            some => parse(&node["inner"], some),
        },
        "nullable" => match input {
            Some(Value::Null) => Ok(Some(Value::Null)),
            other => parse(&node["inner"], other),
        },
        "catch" => match parse(&node["inner"], input) {
            Ok(value) => Ok(value),
            Err(()) if node["sentinel"] == true => {
                let mut caught = node["value"].as_object().cloned().unwrap_or_default();
                caught.insert(CAUGHT.into(), Value::Bool(true));
                Ok(Some(Value::Object(caught)))
            }
            Err(()) => Ok(node.get("value").cloned()),
        },
        "default" => match input {
            None => Ok(node.get("value").cloned()),
            some => parse(&node["inner"], some),
        },
        "pipe" => {
            if node["in"]["t"] == "transform" {
                let value = transform(&node["in"], input, Some(&node["out"]))?;
                return parse(&node["out"], value);
            }
            let value = parse(&node["in"], input)?;
            parse(&node["out"], value)
        }
        "transform" => transform(node, input, None),
        "check" => {
            let value = parse(&node["inner"], input)?;
            if refine(node, value.as_ref()) {
                Ok(value)
            } else {
                fail
            }
        }
        "union" => {
            for option in node["options"].as_array().into_iter().flatten() {
                if let Ok(value) = parse(option, input.clone()) {
                    return Ok(value);
                }
            }
            fail
        }
        "unknown" | "any" => Ok(input),
        "never" => fail,
        "undefined" => input.map_or(Ok(None), |_| fail),
        "null" => match input {
            Some(Value::Null) => Ok(Some(Value::Null)),
            _ => fail,
        },
        "boolean" => match input {
            Some(Value::Bool(b)) => Ok(Some(Value::Bool(b))),
            _ => fail,
        },
        "literal" | "enum" => match input {
            Some(value)
                if node["values"]
                    .as_array()
                    .is_some_and(|values| values.contains(&value)) =>
            {
                Ok(Some(value))
            }
            _ => fail,
        },
        "string" => {
            let text = match input {
                Some(Value::String(text)) => text,
                Some(other) if node["coerce"] == true => js_string(&other),
                None if node["coerce"] == true => "undefined".into(),
                _ => return fail,
            };
            string_checks(node, text).map(|s| Some(Value::String(s)))
        }
        "number" => {
            let Some(Value::Number(n)) = input else {
                return fail;
            };
            let x = n.as_f64().unwrap_or(f64::NAN);
            for check in checks(node) {
                let arg = check.get(1).and_then(Value::as_f64).unwrap_or(0.0);
                let ok = match check[0].as_str().unwrap_or("") {
                    "int" => x.fract() == 0.0 && x.abs() <= 9_007_199_254_740_991.0,
                    "gt" => x > arg,
                    "gte" => x >= arg,
                    "lt" => x < arg,
                    "lte" => x <= arg,
                    _ => false,
                };
                if !ok {
                    return fail;
                }
            }
            Ok(Some(Value::Number(n)))
        }
        "array" => {
            let Some(Value::Array(items)) = input else {
                return fail;
            };
            if !length_checks(node, items.len()) {
                return fail;
            }
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                // JS keeps an `undefined` element; JSON has none to keep.
                out.push(parse(&node["items"], Some(item))?.unwrap_or(Value::Null));
            }
            Ok(Some(Value::Array(out)))
        }
        "object" => {
            let Some(Value::Object(map)) = input else {
                return fail;
            };
            parse_object_fields(
                &map,
                node["shape"].as_object().expect("shape"),
                node["mode"].as_str().unwrap_or("strip"),
                false,
            )
        }
        "record" => {
            let Some(Value::Object(map)) = input else {
                return fail;
            };
            let mut out = JsonMap::new();
            for (key, value) in map {
                let Some(Value::String(key)) = parse(&node["key"], Some(Value::String(key)))?
                else {
                    return fail;
                };
                if let Some(value) = parse(&node["value"], Some(value))? {
                    out.insert(key, value);
                }
            }
            Ok(Some(Value::Object(out)))
        }
        // Not in the schema of this release; refuse rather than guess.
        _ => fail,
    }
}

/// The key a `.catch(<object>)` sentinel carries until the transform that
/// filters it by identity (TS `gE`) drops it.
const CAUGHT: &str = "\u{0}caught";

fn checks(node: &Value) -> impl Iterator<Item = &Vec<Value>> {
    node["checks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_array)
}

fn length_checks(node: &Value, len: usize) -> bool {
    checks(node).all(|check| {
        let arg = check.get(1).and_then(Value::as_u64).unwrap_or(0) as usize;
        match check[0].as_str().unwrap_or("") {
            "min" => len >= arg,
            "max" => len <= arg,
            "length" => len == arg,
            _ => true,
        }
    })
}

fn string_checks(node: &Value, mut text: String) -> Result<String, ()> {
    for check in checks(node) {
        let ok = match check[0].as_str().unwrap_or("") {
            "min" | "max" | "length" => {
                let len = text.encode_utf16().count();
                let arg = check[1].as_u64().unwrap_or(0) as usize;
                match check[0].as_str() {
                    Some("min") => len >= arg,
                    Some("max") => len <= arg,
                    _ => len == arg,
                }
            }
            "regex" => js_regex(
                check[1]["source"].as_str().unwrap_or(""),
                check[1]["flags"].as_str().unwrap_or(""),
            )
            .is_match(&text),
            "startsWith" => text.starts_with(check[1].as_str().unwrap_or("")),
            "endsWith" => text.ends_with(check[1].as_str().unwrap_or("")),
            "includes" => text.contains(check[1].as_str().unwrap_or("")),
            "url" => {
                // zod 4: the trimmed text, without tabs and newlines, when it parses.
                let trimmed = js_trim(&text).to_string();
                if url::Url::parse(&trimmed).is_err() {
                    false
                } else {
                    text = trimmed.replace(['\t', '\n', '\r'], "");
                    true
                }
            }
            _ => false,
        };
        if !ok {
            return Err(());
        }
    }
    Ok(text)
}

/// A JS regular expression as a Rust one: `\d` and `\w` are ASCII in JS,
/// and a bare `[` inside a class is a literal there.
fn js_regex(source: &str, flags: &str) -> regex::Regex {
    regex::Regex::new(&js_regex_source(source, flags))
        .unwrap_or_else(|err| panic!("schema regex {source}: {err}"))
}

fn js_regex_source(source: &str, flags: &str) -> String {
    let mut out = String::new();
    if flags.contains('i') {
        out.push_str("(?i)");
    }
    let mut in_class = false;
    let mut chars = source.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('d') if in_class => out.push_str("0-9"),
                Some('d') => out.push_str("[0-9]"),
                Some('w') if in_class => out.push_str("A-Za-z0-9_"),
                Some('w') => out.push_str("[A-Za-z0-9_]"),
                Some('/') => out.push('/'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push_str("\\\\"),
            },
            '[' if in_class => out.push_str("\\["),
            '[' => {
                in_class = true;
                out.push('[');
                if chars.as_str().starts_with('^') {
                    out.push('^');
                    chars.next();
                }
                if chars.as_str().starts_with(']') {
                    out.push_str("\\]");
                    chars.next();
                }
            }
            ']' if in_class => {
                in_class = false;
                out.push(']');
            }
            other => out.push(other),
        }
    }
    out
}

/// JS `String(value)` for JSON values.
fn js_string(value: &Value) -> String {
    match value {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => js_number(n),
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .map(|item| match item {
                Value::Null => String::new(),
                other => js_string(other),
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".into(),
    }
}

fn js_number(n: &serde_json::Number) -> String {
    if n.is_i64() || n.is_u64() {
        return n.to_string();
    }
    let x = n.as_f64().unwrap_or(f64::NAN);
    if x.fract() == 0.0 && x.abs() < 1e21 {
        return format!("{x:.0}");
    }
    // Rust's shortest round-trip digits; JS writes the exponent as e+N.
    let text = format!("{x}");
    if x.abs() >= 1e21 || (x != 0.0 && x.abs() < 1e-6) {
        let text = format!("{x:e}");
        return match text.split_once('e') {
            Some((m, e)) if !e.starts_with('-') => format!("{m}e+{e}"),
            _ => text,
        };
    }
    text
}

/// JS `String.prototype.trim`.
fn js_trim(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

fn plain_object(value: Option<&Value>) -> Option<&JsonMap> {
    value.and_then(Value::as_object)
}

fn arg<'a>(node: &'a Value, slot: &str) -> &'a Value {
    &node["args"][slot]
}

// ---- builtins: preprocess and transform ------------------------------------

fn transform(node: &Value, input: Option<Value>, out: Option<&Value>) -> Parsed {
    let name = node["fn"].as_str().unwrap_or("");
    let value = input;
    Ok(match name {
        "identity" => value,
        "null-to-undefined" => value.filter(|v| !v.is_null()),
        "cap-int32" => value.map(|v| cap(v, 2_147_483_647.0)),
        "cap-retries" => value.map(|v| cap(v, 5.0)),
        "continue-or-refuse" => match value {
            None => None,
            Some(Value::String(s)) if s == "continue" || s == "refuse" => Some(Value::String(s)),
            Some(_) => Some(json!("refuse")),
        },
        "continue-or-block" => Some(match value {
            Some(Value::String(s)) if s == "continue" => Value::String(s),
            _ => json!("block"),
        }),
        "policy-helper-slot" => match value {
            Some(Value::Null) => None,
            Some(v) if arg(node, "c0") != "default" && unset_helper_entry(&v) => None,
            other => other,
        },
        "attribution-boolean" => value.map(|v| match v {
            Value::Bool(true) => json!({}),
            Value::Bool(false) => json!({"commit": "", "pr": "", "sessionUrl": false}),
            other => other,
        }),
        "manual-mode-to-default" => value.map(|v| {
            if v == "manual" {
                json!("default")
            } else {
                v
            }
        }),
        "constant-http" => Some(json!("http")),
        "fold-request-timeout" => value.map(|v| match v {
            Value::Object(mut map) => {
                let request = map.remove("request_timeout_ms");
                if !map.contains_key("timeout") {
                    if let Some(request) = request {
                        map.insert("timeout".into(), cap(request, 300_000.0));
                    }
                }
                Value::Object(map)
            }
            other => other,
        }),
        "hook-input-depth" => value.map(|v| {
            if deeper_than(&v, 256) {
                json!({"claude-code/input-too-deep": true})
            } else {
                v
            }
        }),
        "known-surfaces" => value.map(|v| match v {
            Value::Array(items) => Value::Array(
                items
                    .into_iter()
                    .filter(|item| {
                        ["skills", "agents", "hooks", "mcp"]
                            .iter()
                            .any(|s| item == *s)
                    })
                    .collect(),
            ),
            other => other,
        }),
        "drop-caught-entries" => value.map(|v| match v {
            Value::Array(items) => Value::Array(
                items
                    .into_iter()
                    .filter(|item| item.get(CAUGHT).is_none())
                    .collect(),
            ),
            other => other,
        }),
        "dot-to-dot-slash" => value.map(|v| if v == "." { json!("./") } else { v }),
        "object-or-undefined" => value.filter(Value::is_object),
        "lowercase-uuid" => value.map(|v| match v {
            Value::String(s) if is_uuid(&s) => Value::String(s.to_lowercase()),
            other => other,
        }),
        "known-providers" => value.map(|v| match v {
            Value::Array(items) => Value::Array(
                items
                    .into_iter()
                    .filter(|item| item.as_str().is_some_and(|s| PROVIDERS.contains(&s)))
                    .collect(),
            ),
            other => other,
        }),
        "network-allow-rule-fallback" => value.map(|v| {
            if out.is_some_and(|schema| parse(schema, Some(v.clone())).is_ok()) {
                v
            } else {
                json!({"domain": rule_hosts(&v), "when": "false"})
            }
        }),
        "network-ask-deny-rule-fallback" => value.map(|v| {
            if out.is_some_and(|schema| parse(schema, Some(v.clone())).is_ok()) {
                v
            } else {
                json!({
                    "domain": rule_hosts(&v),
                    "reason": "A network rule in settings can't be read, so it holds the whole site",
                    "yesLasts": "request",
                })
            }
        }),
        "credential-deny-entry-cleanup" => value.map(clean_deny_entry),
        "absolute-path-or-undefined" => {
            value.filter(|v| v.as_str().is_some_and(host_path_is_absolute))
        }
        "spinner-tips" => Some(match value {
            Some(Value::Array(items)) => Value::Array(
                items
                    .into_iter()
                    .filter(|item| item.is_string() || item.is_object())
                    .collect(),
            ),
            _ => json!([]),
        }),
        "omit-object-prototype-keys" => value.map(|v| match v {
            Value::Object(map) => Value::Object(
                map.into_iter()
                    .filter(|(key, _)| {
                        !OBJECT_PROTOTYPE.contains(&key.as_str()) && key != "prototype"
                    })
                    .collect(),
            ),
            other => other,
        }),
        // Approved exception (DECISIONS Q32): a function the extractor could
        // not name accepts the value unchanged; the extractor exits 2 so a
        // sync ports it first. Unreachable on the pinned build.
        _ if name.starts_with("unported:") => value,
        _ => return Err(()),
    })
}

/// JS `Math.min(value, limit)` on a number.
fn cap(value: Value, limit: f64) -> Value {
    match value.as_f64() {
        Some(x) if x > limit => json!(limit as i64),
        _ => value,
    }
}

/// TS `Gm`: a container nested deeper than `limit`.
fn deeper_than(value: &Value, limit: usize) -> bool {
    fn depth(value: &Value) -> usize {
        match value {
            Value::Object(map) => 1 + map.values().map(depth).max().unwrap_or(0),
            Value::Array(items) => 1 + items.iter().map(depth).max().unwrap_or(0),
            _ => 0,
        }
    }
    depth(value) > limit
}

/// TS `bE`: a helper entry whose path, script and defaultSettings are null
/// or absent, one of them null.
fn unset_helper_entry(value: &Value) -> bool {
    let Some(map) = value.as_object() else {
        return false;
    };
    let keys = ["path", "script", "defaultSettings"];
    keys.iter().any(|k| map.get(*k) == Some(&Value::Null))
        && keys
            .iter()
            .all(|k| matches!(map.get(*k), None | Some(Value::Null)))
}

fn is_uuid(text: &str) -> bool {
    static UUID: OnceLock<regex::Regex> = OnceLock::new();
    UUID.get_or_init(|| {
        regex::Regex::new(r"(?i)^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$")
            .expect("regex")
    })
    .is_match(text)
}

/// TS `Ns`: the provider names `allowedProviders` keeps.
const PROVIDERS: [&str; 8] = [
    "anthropic",
    "customEndpoint",
    "bedrock",
    "vertex",
    "foundry",
    "anthropicAws",
    "mantle",
    "gateway",
];

const OBJECT_PROTOTYPE: [&str; 12] = [
    "constructor",
    "__defineGetter__",
    "__defineSetter__",
    "hasOwnProperty",
    "__lookupGetter__",
    "__lookupSetter__",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toString",
    "valueOf",
    "__proto__",
    "toLocaleString",
];

/// TS `Ld`: the hosts an unreadable network rule names, or `*`.
fn rule_hosts(rule: &Value) -> Value {
    static HOST: OnceLock<regex::Regex> = OnceLock::new();
    let host = HOST.get_or_init(|| {
        regex::Regex::new(
            r"^(?:[A-Za-z0-9_+]+://)?([A-Za-z0-9_.*:\[\]-]*[A-Za-z0-9_.*\]-])(?:[/?#]|$)",
        )
        .expect("regex")
    });
    let paths: Vec<Value> = match rule {
        Value::Object(map) => match map.get("domain") {
            Some(Value::Array(items)) => items.clone(),
            Some(other) => vec![other.clone()],
            None => vec![Value::Null],
        },
        Value::Array(_) => vec![Value::Null],
        other => vec![other.clone()],
    };
    let paths = if paths.is_empty() {
        vec![json!("*")]
    } else {
        paths
    };
    Value::Array(
        paths
            .iter()
            .map(|p| {
                p.as_str()
                    .and_then(|s| host.captures(s))
                    .map(|c| json!(c[1].to_string()))
                    .unwrap_or(json!("*"))
            })
            .collect(),
    )
}

/// TS `F_`: a deny entry's mask-only keys of the wrong type are dropped.
fn clean_deny_entry(value: Value) -> Value {
    let Value::Object(mut map) = value else {
        return value;
    };
    if map.get("mode") != Some(&json!("deny")) {
        return Value::Object(map);
    }
    let strings = |v: &Value| v.as_array().is_some_and(|a| a.iter().all(Value::is_string));
    if map.get("extract").is_some_and(|v| !v.is_string()) {
        map.remove("extract");
    }
    if map
        .get("onExtractNoMatch")
        .is_some_and(|v| !["warn", "deny", "error"].iter().any(|s| v == *s))
    {
        map.remove("onExtractNoMatch");
    }
    if map.get("decode").is_some_and(|v| v != "jwt") {
        map.remove("decode");
    }
    if map.get("maskClaims").is_some_and(|v| !strings(v)) {
        map.remove("maskClaims");
    }
    if map.get("maskDuplicates").is_some_and(|v| !v.is_boolean()) {
        map.remove("maskDuplicates");
    }
    if map.get("injectHosts").is_some_and(|v| !strings(v)) {
        map.remove("injectHosts");
    }
    Value::Object(map)
}

/// Node's `path.isAbsolute` on this host.
fn host_path_is_absolute(path: &str) -> bool {
    if cfg!(windows) {
        win32_is_absolute(path)
    } else {
        path.starts_with('/')
    }
}

fn win32_is_absolute(path: &str) -> bool {
    let b = path.as_bytes();
    matches!(b.first(), Some(b'/' | b'\\'))
        || (b.len() > 2
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'/' | b'\\'))
}

// ---- builtins: refinements -------------------------------------------------

fn refine(node: &Value, value: Option<&Value>) -> bool {
    let name = node["fn"].as_str().unwrap_or("");
    let text = value.and_then(Value::as_str).unwrap_or("");
    let object = plain_object(value);
    let get = |key: &str| object.and_then(|m| m.get(key));
    match name {
        "no-nul" => !text.contains('\0'),
        // A Rust string is always well-formed.
        "well-formed-utf16" => true,
        "windows-script-ascii" => arg(node, "c0") != "windows" || text.is_ascii(),
        "no-control-or-invisible-chars" => !text.chars().any(|c| {
            matches!(c as u32, 0..=0x1f | 0x7f..=0x9f | 0x2028 | 0x2029) || default_ignorable(c)
        }),
        "path-is-absolute" => {
            if arg(node, "c0") == "win32" {
                win32_is_absolute(text)
            } else {
                text.starts_with('/')
            }
        }
        "win32-executable-suffix" => {
            !(arg(node, "c0") == "win32" && arg(node, "c1")["requireWin32ExecutableSuffix"] == true)
                || ends_with_ci(text, &[".exe", ".ps1"])
        }
        "win32-ps1-no-wildcards" => {
            arg(node, "c0") != "win32"
                || !(ends_with_ci(text, &[".ps1"]) && text.contains(['[', ']', '`', '*', '?']))
        }
        "normalized-helper-path" => normalized_helper_path(text, &node["args"]),
        "policy-helper-entry-shape" => {
            let set = |k: &str| get(k).is_some();
            !(set("path") && set("script"))
                && set("script") == set("interpreter")
                && (set("path") || set("script") || set("defaultSettings"))
        }
        "policy-payload-forbidden-keys" => {
            const FORBIDDEN: [&str; 18] = [
                "policyHelper",
                "policyHelpers",
                "path",
                "script",
                "interpreter",
                "outputBehavior",
                "onFailure",
                "retries",
                "timeoutMs",
                "refreshIntervalMs",
                "defaultSettings",
                "managedSettings",
                "appendSystemPrompt",
                "macos",
                "linux",
                "windows",
                "wsl",
                "default",
            ];
            FORBIDDEN
                .iter()
                .all(|k| matches!(get(k), None | Some(Value::Null)))
        }
        "permission-rule" => permission_rule_is_valid(text, arg(node, "c0").as_str()),
        // TS `jd`: `yesCovers` needs `access` or `path` beside it.
        "yes-covers-needs-access-or-path" => {
            !super::policy::truthy(get("yesCovers"))
                || super::policy::truthy(get("access"))
                || super::policy::truthy(get("path"))
        }
        "pricing-cache-write-pair" => {
            let some = |k: &str| get(k).is_some_and(|v| !v.is_null());
            (some("cacheWrite5m") || some("cacheWrite"))
                && (some("cacheWrite1h") || some("cacheWrite"))
        }
        "mcp-server-name" => mcp_server_name(text),
        "url-length-65536" => text.encode_utf16().count() <= 65_536,
        "url-length-4096" => text.encode_utf16().count() <= 4_096,
        // Only reachable for managedMcpServers, which a user, project or
        // local file never keeps (TS `$O` drops it before this parse).
        "managed-mcp-delivery" => true,
        "mcp-entry-exactly-one" => {
            ["serverName", "serverCommand", "serverUrl"]
                .iter()
                .filter(|k| get(k).is_some())
                .count()
                == 1
        }
        "not-blank" => !js_trim(text).is_empty(),
        "trimmed" => js_trim(text) == text,
        "printable-ascii-no-space-runs" => {
            !text.chars().any(|c| !(' '..='~').contains(&c)) && !text.contains("    ")
        }
        "no-path-traversal" => !text.contains("..") && !text.contains("//"),
        "npm-package-name" => npm_package_name(text),
        "http-url" => http_url(text),
        "no-spaces" => !text.contains(' '),
        "no-control-or-bidi" => !text.chars().any(|c| {
            c.is_control()
                || matches!(c as u32, 0x200e | 0x200f | 0x202a..=0x202e | 0x2066..=0x2069)
        }),
        "marketplace-name-no-path" => {
            !text.contains('/') && !text.contains('\\') && !text.contains("..") && text != "."
        }
        "not-official-impersonation" => !impersonates_official(text),
        "not-reserved-plugin-source-name" => {
            !RESERVED_PLUGIN_SOURCES.contains(&text.to_lowercase().as_str())
        }
        "not-reserved-marketplace-name" => {
            !OFFICIAL_MARKETPLACES.contains(&text.to_lowercase().as_str())
        }
        "npm-package-reference" => {
            static SCHEME: OnceLock<regex::Regex> = OnceLock::new();
            SCHEME
                .get_or_init(|| {
                    regex::Regex::new(
                        r"(?i)^(?:file|https?|git(?:\+https?|\+ssh)?|ssh|github|gitlab|bitbucket):",
                    )
                    .expect("regex")
                })
                .is_match(text)
                || !text.contains("..")
        }
        "archive-url" => url::Url::parse(text).is_ok_and(|url| {
            url.scheme() == "https" && !blocked_host(url.host_str().unwrap_or(""))
        }),
        "remote-plugin-source" => !get("source").is_some_and(Value::is_string),
        "not-unsupported-source" => {
            get("source").is_some_and(Value::is_string)
                || get("source").and_then(|s| s.get("source")) != Some(&json!("unsupported"))
        }
        "settings-source-name-matches-key" => object.is_none_or(|map| {
            map.iter().all(|(key, entry)| {
                let source = &entry["source"];
                source["source"] != "settings" || source["name"] == key.as_str()
            })
        }),
        "trailing-wildcard-only" => !text.strip_suffix('*').unwrap_or(text).contains('*'),
        "credential-file-entry" => {
            let mask = get("mode") == Some(&json!("mask"));
            !(mask
                && get("path")
                    .and_then(Value::as_str)
                    .is_some_and(|p| p.ends_with('/')))
                && credential_mask_ok(object)
        }
        "credential-env-entry" => {
            let mask = get("mode") == Some(&json!("mask"));
            let decode = get("decode").is_some();
            credential_mask_ok(object)
                && !(mask && decode && get("extract").is_some())
                && !(mask
                    && decode
                    && ["deny", "error"]
                        .iter()
                        .any(|s| get("onExtractNoMatch") == Some(&json!(s))))
        }
        "aws-pair-distinct" => {
            let names: Vec<&Value> = ["accessKeyIdVar", "secretAccessKeyVar", "sessionTokenVar"]
                .iter()
                .filter_map(|k| get(k))
                .collect();
            names
                .iter()
                .enumerate()
                .all(|(i, n)| !names[..i].contains(n))
        }
        "aws-pairs-unique" => {
            let mut seen: Vec<&Value> = Vec::new();
            for pair in get("awsPairs")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let mut this: Vec<&Value> = Vec::new();
                for k in ["accessKeyIdVar", "secretAccessKeyVar", "sessionTokenVar"] {
                    if let Some(name) = pair.get(k) {
                        if seen.contains(&name) {
                            return false;
                        }
                        this.push(name);
                    }
                }
                seen.extend(this);
            }
            true
        }
        _ if name.starts_with("unported:") => true,
        _ => false,
    }
}

fn ends_with_ci(text: &str, suffixes: &[&str]) -> bool {
    let lower = text.to_lowercase();
    suffixes.iter().any(|s| lower.ends_with(s))
}

/// Unicode `Default_Ignorable_Code_Point` (JS `\p{DI}`).
fn default_ignorable(c: char) -> bool {
    static DI: OnceLock<regex::Regex> = OnceLock::new();
    DI.get_or_init(|| regex::Regex::new(r"\p{Default_Ignorable_Code_Point}").expect("regex"))
        .is_match(c.encode_utf8(&mut [0; 4]))
}

/// TS `U_` and `H_` on a mask entry: claims need a decode format, and an
/// `extract` pattern needs a capturing group.
fn credential_mask_ok(entry: Option<&JsonMap>) -> bool {
    let Some(entry) = entry else {
        return true;
    };
    if entry.get("mode") != Some(&json!("mask")) {
        return true;
    }
    if let Some(extract) = entry.get("extract").and_then(Value::as_str) {
        if js_capture_groups(extract).is_none_or(|groups| groups < 1) {
            return false;
        }
    }
    if let Some(claims) = entry.get("maskClaims").and_then(Value::as_array) {
        if claims.is_empty()
            || claims.iter().any(|c| c.as_str() == Some(""))
            || entry.get("decode").is_none()
        {
            return false;
        }
    }
    true
}

/// The capturing groups of `new RegExp(pattern)` (no flags), counted as TS
/// `H_` does (`new RegExp(source + "|").exec("")`), or `None` when JS
/// rejects the pattern. `regress` parses ECMAScript syntax; `annex_b_units`
/// adds the non-Unicode-mode rules it skips. `parity/regexp_fuzz.mjs` is the
/// oracle (`js_capture_groups_matches_node`).
pub(super) fn js_capture_groups(pattern: &str) -> Option<usize> {
    let mut units = annex_b_units(pattern)?;
    let flags = regress::Flags::default();
    regress::Regex::from_unicode(units.iter().copied(), flags).ok()?;
    units.push(u32::from('|'));
    let either = regress::Regex::from_unicode(units.into_iter(), flags).ok()?;
    either.find("").map(|m| m.captures.len())
}

/// `pattern` as the characters a flagless `new RegExp` parses, or `None`
/// when a rule `regress` does not apply rejects it. Without `u` or `v` each
/// UTF-16 code unit is one character (ES2025 §22.2.3.1 RegExpInitialize).
fn annex_b_units(pattern: &str) -> Option<Vec<u32>> {
    fn push(units: &mut Vec<u32>, c: char) {
        units.extend(c.encode_utf16(&mut [0; 2]).iter().map(|&u| u32::from(u)));
    }
    let chars: Vec<char> = pattern.chars().collect();
    let mut units = Vec::with_capacity(chars.len());
    let (mut class, mut name) = (false, false);
    let mut i = 0;
    while let Some(&c) = chars.get(i) {
        i += 1;
        let next = chars.get(i).copied();
        if name {
            // §22.2.1 RegExpIdentifierName: `\u{…}` and a surrogate pair are one character in either mode.
            name = c != '>';
            units.push(u32::from(c));
        } else if c == '\\' && next == Some('u') && chars.get(i + 1) == Some(&'{') {
            // §22.2.1 RegExpUnicodeEscapeSequence: `u{…}` is [+UnicodeMode]; here `\u` is IdentityEscape `u` (B.1.2).
            units.push(u32::from('u'));
            i += 1;
        } else if let Some(unit) = (c == '\\' && next == Some('u'))
            .then(|| surrogate_escape(&chars[i + 1..]))
            .flatten()
        {
            // §22.2.1 RegExpUnicodeEscapeSequence: `\uLead\uTrail` is one character only in [+UnicodeMode].
            units.push(unit);
            i += 5;
        } else if let (false, '\\', Some(e @ ('b' | 'B'))) = (class, c, next) {
            // B.1.2 Term[~UnicodeMode]: only a QuantifiableAssertion (`(?=`, `(?!`) takes a Quantifier.
            if quantifier_at(&chars[i + 1..]) {
                return None;
            }
            units.extend([u32::from(c), u32::from(e)]);
            i += 1;
        } else if let Some(e) = next.filter(|_| c == '\\') {
            push(&mut units, c);
            push(&mut units, e);
            i += 1;
            name = !class && e == 'k' && chars.get(i) == Some(&'<');
        } else {
            push(&mut units, c);
            match c {
                '[' => class = true,
                ']' => class = false,
                '(' if !class => {
                    let rest = &chars[i..];
                    name = rest.starts_with(&['?', '<']) && !matches!(rest.get(2), Some('=' | '!'));
                }
                _ => {}
            }
        }
    }
    Some(units)
}

/// The code unit of a `\u` escape's Hex4Digits when it is a surrogate.
fn surrogate_escape(hex: &[char]) -> Option<u32> {
    let hex = hex.get(..4)?;
    if !hex.iter().all(char::is_ascii_hexdigit) {
        return None;
    }
    let unit = u32::from_str_radix(&hex.iter().collect::<String>(), 16).ok()?;
    (0xD800..=0xDFFF).contains(&unit).then_some(unit)
}

/// Whether `rest` starts with a Quantifier (§22.2.1 QuantifierPrefix).
fn quantifier_at(rest: &[char]) -> bool {
    match rest.first() {
        Some('*' | '+' | '?') => true,
        Some('{') => {
            let body: String = rest[1..]
                .iter()
                .take_while(|c| c.is_ascii_digit() || **c == ',')
                .collect();
            body.starts_with(|c: char| c.is_ascii_digit())
                && body.matches(',').count() <= 1
                && rest.get(1 + body.len()) == Some(&'}')
        }
        _ => false,
    }
}

/// TS `Za`: a managed MCP server name.
fn mcp_server_name(name: &str) -> bool {
    let ok = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    // TS `Z_`: names of Object.prototype that do not survive the mcp__ form.
    let prototype = OBJECT_PROTOTYPE.contains(&name) && name.starts_with("__") && name.len() > 2;
    ok && !prototype && name != "constructor" && name != "prototype"
}

fn npm_package_name(name: &str) -> bool {
    static SCOPED: OnceLock<regex::Regex> = OnceLock::new();
    static PLAIN: OnceLock<regex::Regex> = OnceLock::new();
    let scoped = SCOPED.get_or_init(|| {
        regex::Regex::new(r"^@[a-z0-9][a-z0-9._-]*/[a-z0-9][a-z0-9._-]*$").expect("regex")
    });
    let plain = PLAIN.get_or_init(|| regex::Regex::new(r"^[a-z0-9][a-z0-9._-]*$").expect("regex"));
    !name.contains("..") && !name.contains("//") && (scoped.is_match(name) || plain.is_match(name))
}

/// TS `Rm`.
fn http_url(text: &str) -> bool {
    static FORM: OnceLock<regex::Regex> = OnceLock::new();
    FORM.get_or_init(|| regex::Regex::new(r"(?i)^https?://[^/\\]").expect("regex"))
        .is_match(text)
        && url::Url::parse(text).is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
}

/// TS `ka`: the official marketplace names.
const OFFICIAL_MARKETPLACES: [&str; 19] = [
    "claude-code-marketplace",
    "claude-code-plugins",
    "claude-plugins-official",
    "anthropic-marketplace",
    "anthropic-plugins",
    "agent-skills",
    "anthropic-agent-skills",
    "life-sciences",
    "knowledge-work-plugins",
    "claude-for-legal",
    "claude-for-financial-services",
    "financial-services-plugins",
    "first-party-plugins",
    "claude-tag-plugins",
    "claude-community",
    "claude-plugins-community",
    "healthcare",
    "anthropic-plugin-directory",
    "claude-plugin-directory",
];
/// TS `wm`: plugin sources no marketplace may be named after.
const RESERVED_PLUGIN_SOURCES: [&str; 5] = [
    "inline",
    "builtin",
    "skills-dir",
    "synced",
    "claude-plugin-test",
];

/// TS `Nm`: a name that reads like an official marketplace.
fn impersonates_official(name: &str) -> bool {
    static OFFICIAL: OnceLock<regex::Regex> = OnceLock::new();
    let official = OFFICIAL.get_or_init(|| {
        regex::Regex::new(
            r"(?i)(?:official[^a-z0-9]*(anthropic|claude)|(?:anthropic|claude)[^a-z0-9]*official|^(?:anthropic|claude)[^a-z0-9]*(marketplace|plugins|official))",
        )
        .expect("regex")
    });
    if OFFICIAL_MARKETPLACES.contains(&name.to_lowercase().as_str()) {
        return false;
    }
    name.chars().any(|c| !(' '..='~').contains(&c)) || official.is_match(name)
}

/// TS `ym`: a loopback, link-local or cloud-metadata host.
fn blocked_host(hostname: &str) -> bool {
    let mut host = hostname.to_lowercase();
    host = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_string();
    if host.ends_with('.') {
        host.pop();
    }
    if host.is_empty() || host == "localhost" || host.ends_with(".localhost") {
        return true;
    }
    const NAMES: [&str; 12] = [
        "metadata.google.internal",
        "metadata.goog",
        "metadata",
        "instance-data",
        "instance-data.ec2.internal",
        "ip6-localhost",
        "ip6-loopback",
        "localhost.localdomain",
        "localhost4",
        "localhost4.localdomain4",
        "localhost6",
        "localhost6.localdomain6",
    ];
    if NAMES.contains(&host.as_str())
        || (host.starts_with("instance-data.") && host.ends_with(".compute.internal"))
    {
        return true;
    }
    let special_v4 = |o: [u8; 4]| {
        o[0] == 127
            || (o[0] == 169 && o[1] == 254)
            || o[0] == 0
            || [[100, 100, 100, 200], [168, 63, 129, 16], [192, 0, 0, 192]].contains(&o)
    };
    if let Ok(v4) = host.parse::<std::net::Ipv4Addr>() {
        return special_v4(v4.octets());
    }
    let Ok(v6) = host.parse::<std::net::Ipv6Addr>() else {
        return false;
    };
    let b = v6.octets();
    let nat64 = b[0] == 0 && b[1] == 100 && b[2] == 255 && b[3] == 155;
    if (nat64 && b[4] == 0 && b[5] == 1)
        || b.iter().all(|x| *x == 0)
        || v6 == std::net::Ipv6Addr::LOCALHOST
    {
        return true;
    }
    const METADATA_V6: [&str; 5] = [
        "fd00:ec2::254",
        "fd00:ec2::23",
        "fd20:ce::254",
        "fd00:c1::a9fe:a9fe",
        "fd00:a9fe:a9fe::1",
    ];
    if METADATA_V6
        .iter()
        .any(|m| m.parse::<std::net::Ipv6Addr>().ok() == Some(v6))
        || (b[0] == 254 && (128..=191).contains(&b[1]))
    {
        return true;
    }
    // TS `fT`: IPv4 addresses embedded in the IPv6 one.
    let mut embedded: Vec<[u8; 4]> = Vec::new();
    if b[0] == 32 && b[1] == 2 {
        embedded.push([b[2], b[3], b[4], b[5]]);
    }
    let zero10 = b[..10].iter().all(|x| *x == 0);
    let mapped = zero10 && b[10] == 255 && b[11] == 255;
    let compatible = zero10 && b[10] == 0 && b[11] == 0;
    let nat = nat64 && b[4..12].iter().all(|x| *x == 0);
    let isatap = (b[8] == 0 || b[8] == 2) && b[9] == 0 && b[10] == 94 && b[11] == 254;
    if mapped || compatible || nat || isatap {
        embedded.push([b[12], b[13], b[14], b[15]]);
    }
    embedded.into_iter().any(special_v4)
}

/// TS `aI`: a policy helper path in normal form. Node's `normalize` check
/// there never decides alone: every input it changes fails a later check.
fn normalized_helper_path(path: &str, args: &Value) -> bool {
    let opts = &args["c1"];
    let flag = |k: &str| opts[k] == true;
    if args["c0"] == "win32" {
        let w = path.replace('/', "\\");
        if w.starts_with("\\\\?\\") || w.starts_with("\\\\.\\") {
            return false;
        }
        let bytes = w.as_bytes();
        let unc = bytes.len() > 2 && bytes[0] == b'\\' && bytes[1] == b'\\' && bytes[2] != b'\\';
        if flag("rejectUnc") && unc {
            return false;
        }
        let drive_abs = bytes.len() > 2
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'\\';
        let rooted = bytes.first() == Some(&b'\\')
            || (bytes.len() > 1 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':');
        if flag("rejectDriveRelative") && !drive_abs && !unc && rooted {
            return false;
        }
        let parts: Vec<&str> = w.split('\\').collect();
        if parts.iter().any(|p| *p == "." || *p == "..") {
            return false;
        }
        let drive =
            |p: &str| p.len() == 2 && p.as_bytes()[0].is_ascii_alphabetic() && p.ends_with(':');
        if parts.iter().enumerate().any(|(i, p)| {
            p.ends_with('.') || p.ends_with(' ') || (p.contains(':') && !(i == 0 && drive(p)))
        }) {
            return false;
        }
        let rest = w.strip_prefix("\\\\").unwrap_or(&w);
        if rest.contains("\\\\") {
            return false;
        }
        let root_only = w == "\\" || (w.len() == 3 && drive_abs);
        return !w.ends_with('\\') || root_only;
    }
    if flag("rejectNetworkRoot") && network_root(path) {
        return false;
    }
    if flag("rejectMagicLinkRoot") {
        static MAGIC: OnceLock<regex::Regex> = OnceLock::new();
        if MAGIC
            .get_or_init(|| {
                regex::Regex::new(r"(?i)^/(proc|dev/(fd|stdin|stdout|stderr))(/|$)").expect("regex")
            })
            .is_match(path)
        {
            return false;
        }
    }
    if path.split('/').any(|p| p == "." || p == "..") || path.contains("//") {
        return false;
    }
    !path.ends_with('/') || path == "/"
}

/// TS `sI`: under an automount root (`/net/<host>`, `/Network/Servers`) or
/// a macOS `/.vol`-style root.
fn network_root(path: &str) -> bool {
    if !path.starts_with('/') {
        return false;
    }
    let fold = |s: &str| {
        s.chars()
            .filter(|c| !matches!(*c as u32, 0x200c..=0x200f | 0x202a..=0x202e | 0x206a..=0x206f | 0xfeff))
            .collect::<String>()
            .to_uppercase()
            .to_lowercase()
    };
    let mut parts: Vec<&str> = Vec::new();
    let mut folded: Vec<String> = Vec::new();
    let mut magic = false;
    for part in path.split('/') {
        match part {
            "" | "." => continue,
            ".." => {
                parts.pop();
                folded.pop();
                continue;
            }
            _ => {}
        }
        parts.push(part);
        folded.push(if parts.len() <= 2 {
            fold(part)
        } else {
            part.to_string()
        });
        if (folded.len() == 2 && folded[0] == "net")
            || (folded.len() == 3 && folded[0] == "network" && folded[1] == "servers")
        {
            return true;
        }
        let lower = part.to_lowercase();
        if parts.len() == 1 && [".vol", ".file", ".nofollow", ".resolve"].contains(&lower.as_str())
        {
            magic = true;
        }
    }
    let lower = path.to_lowercase();
    let mentions_magic = [".vol", ".file", ".nofollow", ".resolve"].iter().any(|m| {
        let needle = format!("/{m}");
        lower.match_indices(&needle).any(|(i, _)| {
            let after = &lower[i + needle.len()..];
            after.is_empty() || after.starts_with('/')
        })
    });
    let servers = lower.starts_with("/network/servers")
        && matches!(lower.as_bytes().get(16), None | Some(b'/'));
    servers || (mentions_magic && magic)
}

// ---- permission rules (TS `$c`) --------------------------------------------

/// TS `ii`: a rule's `Tool(content)` shape.
enum RuleShape {
    Bare,
    Malformed,
    Call { tool: String, raw: String },
}

fn rule_shape(rule: &[char]) -> RuleShape {
    if !rule.contains(&'(') && !rule.contains(&')') {
        return RuleShape::Bare;
    }
    let escaped = |i: usize| rule[..i].iter().rev().take_while(|c| **c == '\\').count() % 2 == 1;
    let open = (0..rule.len()).find(|&i| rule[i] == '(' && !escaped(i));
    let close = (0..rule.len())
        .rev()
        .find(|&i| rule[i] == ')' && !escaped(i));
    match (open, close) {
        (None, None) => RuleShape::Bare,
        (Some(open), Some(close)) if close > open && close == rule.len() - 1 => {
            let tool: String = rule[..open].iter().collect();
            if tool.contains(['(', ')']) {
                return RuleShape::Malformed;
            }
            RuleShape::Call {
                tool,
                raw: rule[open + 1..close].iter().collect(),
            }
        }
        _ => RuleShape::Malformed,
    }
}

/// TS `si`: a tool's current name.
fn canonical_tool(name: &str) -> String {
    match name {
        "Task" => "Agent",
        "KillShell" | "KillBash" => "TaskStop",
        "ListPeers" => "ListAgents",
        "Brief" => "SendUserMessage",
        "ListMcpResources" => "ListMcpResourcesTool",
        "ReadMcpResource" => "ReadMcpResourceTool",
        "ReadMcpResourceDir" => "ReadMcpResourceDirTool",
        "ProposeGoal" => "SetGoal",
        other => other,
    }
    .to_string()
}

/// TS `Ni`: `mcp__server[__tool]`.
fn mcp_name(name: &str) -> Option<(String, Option<String>)> {
    let rest = name.strip_prefix("mcp__")?;
    match rest.find("__") {
        None => (!rest.is_empty()).then(|| (rest.to_string(), None)),
        Some(0) => None,
        Some(i) => Some((rest[..i].to_string(), Some(rest[i + 2..].to_string()))),
    }
}

fn permission_rule_is_valid(rule: &str, list: Option<&str>) -> bool {
    if js_trim(rule).is_empty() {
        return false;
    }
    let chars: Vec<char> = rule.chars().collect();
    let shape = rule_shape(&chars);
    let raw = match &shape {
        RuleShape::Malformed => return false,
        RuleShape::Call { tool, raw } if raw.is_empty() => {
            let _ = tool;
            return false;
        }
        RuleShape::Call { raw, .. } => Some(raw.clone()),
        RuleShape::Bare => None,
    };
    // TS `ga`.
    let (tool, content) = match &shape {
        RuleShape::Call { tool, raw } if !tool.is_empty() => {
            if raw == "*" {
                (canonical_tool(tool), None)
            } else {
                let unescaped = raw
                    .replace("\\(", "(")
                    .replace("\\)", ")")
                    .replace("\\\\", "\\");
                (canonical_tool(tool), Some(unescaped))
            }
        }
        _ => (canonical_tool(rule), None),
    };
    let wildcard_allow = |name: &str| {
        name.contains('*') && mcp_name(name).is_none_or(|(server, _)| server.contains('*'))
    };
    if let Some((_, mcp_tool)) = mcp_name(&tool) {
        let param = list != Some("allow")
            && mcp_tool.as_deref().is_some_and(|t| !t.is_empty())
            && !tool.contains('*')
            && mcp_param_content(content.as_deref().unwrap_or(""));
        if raw.is_some() && !param {
            return false;
        }
        if list == Some("allow") && wildcard_allow(&tool) {
            return false;
        }
        if !param {
            return true;
        }
    }
    if tool.is_empty() {
        return false;
    }
    if list == Some("allow") && wildcard_allow(&tool) {
        return false;
    }
    let first = tool
        .chars()
        .next()
        .map(|c| c.to_string())
        .unwrap_or_default();
    if !tool.contains('_') && first != first.to_uppercase() {
        return false;
    }
    if let Some(raw) = &raw {
        // TS `jP`: an escaped parenthesis beside unbalanced ones.
        let raw_chars: Vec<char> = raw.chars().collect();
        let escaped = |i: usize| {
            raw_chars[..i]
                .iter()
                .rev()
                .take_while(|c| **c == '\\')
                .count()
                % 2
                == 1
        };
        let count = |p: char| {
            (0..raw_chars.len())
                .filter(|&i| raw_chars[i] == p && !escaped(i))
                .count()
        };
        let escaped_paren = (0..raw_chars.len()).any(|i| {
            raw_chars[i] == '\\'
                && matches!(raw_chars.get(i + 1), Some('(' | ')'))
                && (i == 0 || raw_chars[i - 1] != '\\')
        });
        if escaped_paren && count('(') != count(')') {
            return false;
        }
    }
    if let Some(content) = &content {
        match tool.as_str() {
            "WebSearch" if content.contains(['*', '?']) => return false,
            "WebFetch"
                if content.contains("://")
                    || content.starts_with("http")
                    || !content.starts_with("domain:") =>
            {
                return false
            }
            "Bash" if content == ":*" => return false,
            "Bash" => return true,
            "Read" | "Write" | "Edit" | "Glob" | "NotebookRead" | "NotebookEdit" | "Cd"
                if content.contains(":*") =>
            {
                return false
            }
            _ => {}
        }
    }
    true
}

/// TS `WP`: `param:value` content of an MCP deny or ask rule.
fn mcp_param_content(content: &str) -> bool {
    let rest = content.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    let lower = rest.to_lowercase();
    let drive =
        lower.len() >= 3 && lower.as_bytes()[0].is_ascii_lowercase() && &lower[1..3] == ":\\";
    if lower.starts_with("http://") || lower.starts_with("https://") || drive {
        return false;
    }
    let word = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-'))
        .unwrap_or(rest.len());
    if word == 0 {
        return false;
    }
    let after = rest[word..].trim_start();
    let Some(after) = after.strip_prefix(':') else {
        return false;
    };
    after
        .trim_start()
        .chars()
        .next()
        .is_some_and(|c| !c.is_whitespace())
}

// ---- sandbox rules (TS `ka`) -----------------------------------------------

/// TS `ka`: rewrite `sandbox.network.deny` domains and the
/// `sandbox.filesystem` `allow` / `deny` rules to the keys the engine reads.
pub(super) fn normalize_sandbox(doc: &mut JsonMap) {
    normalize_sandbox_on(doc, cfg!(target_os = "macos"));
}

/// [`normalize_sandbox`] for macOS or another platform. Outside macOS the
/// network rules count only as the domains a whole-site deny names.
fn normalize_sandbox_on(doc: &mut JsonMap, macos: bool) {
    let Some(Value::Object(sandbox)) = doc.get("sandbox") else {
        return;
    };
    const RULES: [&str; 3] = ["allow", "ask", "deny"];
    let network = match sandbox.get("network") {
        Some(Value::Object(network))
            if !macos && RULES.iter().any(|key| network.contains_key(*key)) =>
        {
            network
        }
        _ => {
            let normalized = normalize_rules(sandbox);
            doc.insert("sandbox".into(), Value::Object(normalized));
            return;
        }
    };
    let denied: Vec<Value> = match network.get("deny") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items.clone(),
        Some(other) => vec![other.clone()],
    }
    .iter()
    .flat_map(whole_site_hosts)
    .flat_map(|host| deny_patterns(&host))
    .map(Value::String)
    .collect();
    let mut rewritten: JsonMap = network
        .iter()
        .filter(|(key, _)| !RULES.contains(&key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    if !denied.is_empty() {
        rewritten.insert("deny".into(), Value::Array(denied));
    }
    let mut sandbox = sandbox.clone();
    sandbox.insert("network".into(), Value::Object(rewritten));
    let mut normalized = normalize_rules(&sandbox);
    if let Some(Value::Object(network)) = normalized.get_mut("network") {
        network.shift_remove("deny");
    }
    doc.insert("sandbox".into(), Value::Object(normalized));
}

/// TS `Md` (0.3.358 `Kd`): [`ask_rules`] first, then [`split_rules`].
fn normalize_rules(sandbox: &JsonMap) -> JsonMap {
    let sandbox = &ask_rules(sandbox);
    let mut out = split_rules(sandbox);
    if let Some(Value::Object(files)) = out.get_mut("filesystem") {
        let deny = sandbox
            .get("filesystem")
            .and_then(|f| f.get("deny"))
            .cloned();
        let only_deny: JsonMap = deny
            .map(|deny| [("deny".to_string(), deny)].into_iter().collect())
            .unwrap_or_default();
        let read = split_rules(
            &[("filesystem".to_string(), Value::Object(only_deny))]
                .into_iter()
                .collect(),
        )
        .get("filesystem")
        .and_then(|f| f.get("denyRead"))
        .cloned();
        files.shift_remove("allow");
        if let Some(read) = read {
            let mut entries = match read {
                Value::Array(items) => items,
                other => vec![other],
            };
            match files.get("deny") {
                Some(Value::Array(rest)) => entries.extend(rest.iter().cloned()),
                Some(Value::Null) | None => {}
                Some(other) => entries.push(other.clone()),
            }
            files.insert("deny".into(), Value::Array(entries));
        }
    }
    if let Some(Value::Object(network)) = out.get_mut("network") {
        if !network.get("allow").is_some_and(Value::is_array) {
            network.shift_remove("allow");
        }
    }
    out
}

/// TS 0.3.358 `ka`: a valid `filesystem.ask` entry, a path or `{path,
/// access?: "write", reason?, yesLasts?: "session"}` with no other key.
fn valid_ask_entry(entry: &Value) -> bool {
    match entry {
        Value::String(_) => true,
        Value::Object(map) => {
            map.keys()
                .all(|k| matches!(k.as_str(), "path" | "access" | "reason" | "yesLasts"))
                && map.get("path").and_then(string_list).is_some()
                && map.get("access").is_none_or(|a| a == "write")
                && map.get("reason").is_none_or(Value::is_string)
                && map.get("yesLasts").is_none_or(|y| y == "session")
        }
        _ => false,
    }
}

/// TS `Vd`: the strings of `[value].flat(Infinity)`.
fn deep_strings(value: Option<&Value>, out: &mut Vec<Value>) {
    match value {
        Some(Value::Array(items)) => items.iter().for_each(|v| deep_strings(Some(v), out)),
        Some(v @ Value::String(_)) => out.push(v.clone()),
        _ => {}
    }
}

/// TS 0.3.358 `Zf`: the paths an unreadable `filesystem.ask` entry still
/// names (strings, and object keys holding `/` or `~`).
fn unreadable_ask_paths(entry: &Value, out: &mut Vec<Value>) {
    match entry {
        Value::Object(map) => {
            for (key, value) in map
                .iter()
                .filter(|(k, _)| !matches!(k.as_str(), "access" | "reason" | "yesLasts"))
            {
                if key.contains(['/', '~']) {
                    out.push(Value::String(key.clone()));
                }
                unreadable_ask_paths(value, out);
            }
        }
        Value::Array(items) => items.iter().for_each(|v| unreadable_ask_paths(v, out)),
        other => deep_strings(Some(other), out),
    }
}

/// TS 0.3.358 `PC`: `filesystem.ask` rules. Every path they name is also
/// denied (a prompt opens it); one an unreadable entry names stays closed
/// with no prompt, and an unreadable entry that names no path drops the
/// file's `allow`, `allowRead` and `allowWrite`. `ask` keeps the readable
/// entries, one per path, whose path is not otherwise denied.
fn ask_rules(sandbox: &JsonMap) -> JsonMap {
    let Some(Value::Object(files)) = sandbox.get("filesystem") else {
        return sandbox.clone();
    };
    let Some(ask) = files.get("ask") else {
        return sandbox.clone();
    };
    let entries = match ask {
        Value::Array(items) => items.clone(),
        other => vec![other.clone()],
    };
    let (valid, invalid): (Vec<&Value>, Vec<&Value>) =
        entries.iter().partition(|e| valid_ask_entry(e));
    let mut closed = Vec::new();
    let mut names_no_path = false;
    for entry in &invalid {
        let before = closed.len();
        unreadable_ask_paths(entry, &mut closed);
        names_no_path |= closed.len() == before;
    }
    let only_files: JsonMap = [("filesystem".to_string(), Value::Object(files.clone()))]
        .into_iter()
        .collect();
    let split = split_rules(&only_files);
    let split_files = split.get("filesystem");
    let mut denied = closed.clone();
    deep_strings(split_files.and_then(|f| f.get("denyRead")), &mut denied);
    deep_strings(split_files.and_then(|f| f.get("denyWrite")), &mut denied);
    // TS `Yd`: one entry per path.
    let per_path: Vec<JsonMap> = valid
        .iter()
        .flat_map(|entry| match entry {
            Value::Object(map) => {
                let paths = match &map["path"] {
                    Value::Array(items) => items.clone(),
                    one => vec![one.clone()],
                };
                paths
                    .into_iter()
                    .map(|path| {
                        // zod rebuilds the object in schema key order.
                        let mut one = JsonMap::new();
                        one.insert("path".into(), path);
                        for key in ["access", "reason", "yesLasts"] {
                            if let Some(value) = map.get(key) {
                                one.insert(key.into(), value.clone());
                            }
                        }
                        one
                    })
                    .collect::<Vec<_>>()
            }
            path => vec![[("path".to_string(), (*path).clone())]
                .into_iter()
                .collect()],
        })
        .collect();
    let mut out = files.clone();
    if names_no_path {
        for key in ["allow", "allowRead", "allowWrite"] {
            out.shift_remove(key);
        }
    }
    let kept: Vec<Value> = per_path
        .iter()
        .filter(|e| !denied.contains(&e["path"]))
        .cloned()
        .map(Value::Object)
        .collect();
    out.insert("ask".into(), Value::Array(kept));
    let mut deny = match files.get("deny") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items.clone(),
        Some(other) => vec![other.clone()],
    };
    deny.extend(closed);
    deny.extend(per_path.iter().map(|e| match e.get("access") {
        Some(access) if super::policy::truthy(Some(access)) => {
            json!({"path": e["path"], "access": access})
        }
        _ => e["path"].clone(),
    }));
    out.insert("deny".into(), Value::Array(deny));
    let mut sandbox = sandbox.clone();
    sandbox.insert("filesystem".into(), Value::Object(out));
    sandbox
}

/// TS `Ca`: whole-domain network denies move to `deniedDomains`; plain
/// filesystem rules move to `allowWrite`, `denyRead` and `denyWrite`.
fn split_rules(sandbox: &JsonMap) -> JsonMap {
    let mut out = sandbox.clone();
    if let Some(Value::Object(network)) = out.get_mut("network") {
        if let Some(Value::Array(deny)) = network.get("deny").cloned() {
            let domains: Vec<Value> = deny
                .iter()
                .filter_map(denied_domains)
                .flatten()
                .map(Value::String)
                .collect();
            if !domains.is_empty() || deny.is_empty() {
                add_unique(network, "deniedDomains", domains);
                let rest = deny
                    .into_iter()
                    .filter(|rule| denied_domains(rule).is_none());
                set_or_remove(network, "deny", rest.collect());
            }
        }
    }
    if let Some(Value::Object(files)) = out.get_mut("filesystem") {
        if let Some(Value::Array(allow)) = files.get("allow").cloned() {
            let mut kept = Vec::new();
            for rule in allow {
                match path_rule(&rule) {
                    Some(rule) if rule.plain && rule.access.is_none() => {
                        add_unique(files, "allowWrite", rule.paths);
                    }
                    _ => kept.push(rule),
                }
            }
            set_or_remove(files, "allow", kept);
        }
        if let Some(Value::Array(deny)) = files.get("deny").cloned() {
            let mut kept = Vec::new();
            for rule in deny {
                let Some(parsed) = path_rule(&rule) else {
                    kept.push(rule);
                    continue;
                };
                if !parsed.plain || parsed.access != Some(&json!("write")) {
                    add_unique(files, "denyRead", parsed.paths.clone());
                }
                add_unique(files, "denyWrite", parsed.paths);
            }
            set_or_remove(files, "deny", kept);
        }
    }
    out
}

/// TS `Ra`: append `items` to the list at `key` (a lone value counts as a
/// one-item list) without repeating a scalar.
fn add_unique(map: &mut JsonMap, key: &str, items: Vec<Value>) {
    let mut list = match map.get(key) {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(old)) => old.clone(),
        Some(other) => vec![other.clone()],
    };
    for item in items {
        list.push(item);
    }
    // JS `new Set`: scalars by value (`SameValueZero`), objects by identity,
    // so two objects never merge.
    let mut out: Vec<Value> = Vec::new();
    for item in list {
        let seen = out.iter().any(|v| match (v, &item) {
            (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
            (Value::Object(_) | Value::Array(_), _) => false,
            (a, b) => a == b,
        });
        if !seen {
            out.push(item);
        }
    }
    map.insert(key.into(), Value::Array(out));
}

/// TS `Id`.
fn set_or_remove(map: &mut JsonMap, key: &str, items: Vec<Value>) {
    if items.is_empty() {
        map.shift_remove(key);
    } else {
        map.insert(key.into(), Value::Array(items));
    }
}

/// TS `Of`'s reading of a filesystem rule.
struct PathRule<'a> {
    paths: Vec<Value>,
    access: Option<&'a Value>,
    /// No key besides `path` and `access`.
    plain: bool,
}

/// TS `Of`: a path or `{path, access}`, its paths all strings.
fn path_rule(rule: &Value) -> Option<PathRule<'_>> {
    let (path, access, plain) = match rule {
        Value::Object(map) => (
            map.get("path"),
            map.get("access"),
            map.keys().all(|key| key == "path" || key == "access"),
        ),
        other => (Some(other), None, true),
    };
    Some(PathRule {
        paths: string_list(path?)?,
        access,
        plain,
    })
}

/// TS `Rf`: a string or a non-empty list of strings.
fn string_list(value: &Value) -> Option<Vec<Value>> {
    let items = match value {
        Value::Array(items) => items.clone(),
        other => vec![other.clone()],
    };
    (!items.is_empty() && items.iter().all(Value::is_string)).then_some(items)
}

/// TS `yf`: the domains a deny names, when it names whole domains only.
fn denied_domains(rule: &Value) -> Option<Vec<String>> {
    static DOMAIN: OnceLock<regex::Regex> = OnceLock::new();
    let domain = DOMAIN.get_or_init(|| {
        regex::Regex::new(r"^(?:\*|(?:\*[.:])?[A-Za-z0-9_.:\[\]-]*[A-Za-z0-9_.\]-])$")
            .expect("regex")
    });
    let names = match rule {
        Value::String(name) => vec![Value::String(name.clone())],
        Value::Object(map) if map.len() == 1 && map.contains_key("domain") => {
            string_list(&map["domain"])?
        }
        _ => return None,
    };
    names
        .iter()
        .map(|name| {
            name.as_str()
                .filter(|n| domain.is_match(n))
                .map(str::to_string)
        })
        .collect()
}

/// TS `Hd`: the hosts a network deny holds whole: a rule on the whole site,
/// or every host an unreadable rule names.
fn whole_site_hosts(rule: &Value) -> Vec<String> {
    let node = &find(
        &find(field("sandbox"), "object")["shape"]["network"],
        "object",
    )["shape"]["deny"];
    let node = &find(node, "array")["items"]["out"];
    let rule = if parse(node, Some(rule.clone())).is_ok() {
        rule.clone()
    } else {
        json!({"domain": rule_hosts(rule)})
    };
    let Value::Object(map) = rule else {
        return vec![js_string(&rule)];
    };
    let whole = match map.get("path") {
        None => true,
        Some(Value::Array(paths)) => paths.iter().any(|p| p == "/" || p == "/**"),
        Some(path) => path == "/" || path == "/**",
    };
    let unless_empty = map
        .get("unless")
        .is_none_or(|u| u.as_array().is_some_and(Vec::is_empty));
    if map.contains_key("access") || map.contains_key("when") || !unless_empty || !whole {
        return Vec::new();
    }
    match map.get("domain") {
        Some(Value::Array(hosts)) => hosts.iter().map(js_string).collect(),
        Some(host) => vec![js_string(host)],
        None => vec!["undefined".into()],
    }
}

/// TS `Ud` (0.3.358 `Jd`): the patterns that deny `host` outside macOS,
/// where a `*` counts only at the start of a name.
fn deny_patterns(host: &str) -> Vec<String> {
    // `/(?<=^[^:]*|\]):\*$/`: an any-port suffix, but not after another colon.
    let host = match host.strip_suffix(":*") {
        Some(name) if !name.contains(':') || name.ends_with(']') => name,
        _ => host,
    };
    let host = host.trim_end_matches(['.', ':']);
    if denies_everything(host) {
        return vec!["*".into()];
    }
    let host = match host.rfind('*') {
        Some(star) => {
            let rest = &host[star + 1..];
            let end = rest.find(['.', ':']).unwrap_or(rest.len());
            format!("*{}", &rest[end..])
        }
        None => host.to_string(),
    };
    let host = if host.is_empty() {
        "*".to_string()
    } else {
        host
    };
    match host.trim_start_matches('.') {
        rest if rest.len() < host.len() && !rest.is_empty() => {
            vec![rest.to_string(), format!("*.{rest}")]
        }
        _ => vec![host],
    }
}

/// TS 0.3.358 `Jd`'s `/\*[^.]*:(?!\d+$)|:.*\*|\*[.\d]*\d(?::\d+)?$/`: a
/// star the sandbox cannot place within one name, so it denies every host.
fn denies_everything(host: &str) -> bool {
    static REST: OnceLock<regex::Regex> = OnceLock::new();
    let rest =
        REST.get_or_init(|| regex::Regex::new(r":.*\*|\*[.\d]*\d(?::\d+)?$").expect("regex"));
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    // `\*[^.]*:(?!\d+$)`, by hand: the `regex` crate has no lookahead.
    let star_then_colon = host.match_indices('*').any(|(star, _)| {
        let name = &host[star + 1..];
        let name = &name[..name.find('.').unwrap_or(name.len())];
        name.match_indices(':')
            .any(|(colon, _)| !digits(&host[star + 1 + colon + 1..]))
    });
    star_then_colon || rest.is_match(host)
}

// ---- sanitizers (TS `Ws`) --------------------------------------------------

/// Run the sanitizers in TS order; `false` when one reports a fatal error.
/// `policy` is TS's `{policySource, skipMcpServerEntryFilter}` for a
/// managed document: no list rewrites, unknown enum values read as their
/// restrictive value, MCP entries left to the policy-tolerant schema.
pub(super) fn sanitize(doc: &mut JsonMap, policy: bool) -> bool {
    // TS `hf`: an alias is renamed unless its canonical key is set.
    for (alias, canonical) in [
        ("additionalMarketplaces", "extraKnownMarketplaces"),
        ("allowedMarketplaces", "strictKnownMarketplaces"),
    ] {
        let Some(value) = doc.remove(alias) else {
            continue;
        };
        if !value.is_null() && !doc.get(canonical).is_some_and(|v| !v.is_null()) {
            doc.insert(canonical.into(), value);
        }
    }
    // TS `UN` and `FN` only warn.
    normalize_sandbox(doc);
    // TS `mN`: a restrictive key set to null is left out.
    if doc.values().any(Value::is_null) {
        for key in &schema().null_dropped {
            if doc.get(key) == Some(&Value::Null) {
                doc.remove(key);
            }
        }
    }
    // TS `zN`, `BN`.
    for key in ["enabledMcpjsonServers", "disabledMcpjsonServers"]
        .into_iter()
        .filter(|_| !policy)
    {
        if let Some(Value::String(name)) = doc.get(key) {
            if !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                let list = json!([name]);
                doc.insert(key.into(), list);
            }
        }
    }
    match doc.get("disableDeepLinkRegistration").filter(|_| !policy) {
        Some(Value::Bool(true)) => {
            doc.insert("disableDeepLinkRegistration".into(), json!("disable"));
        }
        Some(Value::Bool(false)) => {
            doc.remove("disableDeepLinkRegistration");
        }
        _ => {}
    }
    sanitize_permissions(doc, policy);
    // TS `pN`: a managed document ignores the fatal report; what the walk
    // kept goes to the policy-tolerant schema, which drops `hooks` if it
    // fails there (`lu`).
    let fatal = !sanitize_hooks(doc);
    if !policy && (fatal || misplaced_hooks(doc)) {
        return false;
    }
    sanitize_marketplaces(doc);
    sanitize_model_picker(doc);
    sanitize_model_pricing(doc);
    // TS `PN`, `UN`, `xN`: an unknown enum value is dropped.
    let allowed = |key: &str, node: &Value| enum_values(node).iter().any(|v| v == key);
    if doc.get("crossSessionInbound").is_some_and(|v| {
        !v.as_str()
            .is_some_and(|s| allowed(s, field("crossSessionInbound")))
    }) {
        if policy {
            doc.insert("crossSessionInbound".into(), json!("refuse"));
        } else {
            doc.remove("crossSessionInbound");
        }
    }
    if let Some(remote) = doc.get_mut("remoteControl") {
        match remote {
            Value::Object(map) => {
                let profile = &find(field("remoteControl"), "object")["shape"]["shareHostProfile"];
                let unknown = map.keys().any(|key| key != "shareHostProfile");
                let invalid = map
                    .get("shareHostProfile")
                    .is_some_and(|v| !v.as_str().is_some_and(|s| allowed(s, profile)));
                if policy && (unknown || invalid) {
                    map.insert("shareHostProfile".into(), json!("off"));
                } else if invalid {
                    map.remove("shareHostProfile");
                }
            }
            _ if policy => *remote = json!({"shareHostProfile": "off"}),
            _ => {
                doc.remove("remoteControl");
            }
        }
    }
    if !policy
        && doc.get("teammateMode").is_some_and(|v| {
            !v.as_str()
                .is_some_and(|s| allowed(s, field("teammateMode")))
        })
    {
        doc.remove("teammateMode");
    }
    // TS `mN`: invalid MCP server allow/deny entries are dropped.
    for key in ["allowedMcpServers", "deniedMcpServers"]
        .into_iter()
        .filter(|_| !policy)
    {
        match doc.get_mut(key) {
            Some(Value::Array(items)) => {
                let entry = &find(field(key), "array")["items"];
                items.retain(|item| parse(entry, Some(item.clone())).is_ok());
            }
            Some(_) => {
                doc.remove(key);
            }
            None => {}
        }
    }
    true
}

/// TS `lN`: non-string and invalid permission rules are dropped. In a
/// managed document a deny or ask list with no valid rule stays whole, for
/// the schema to refuse.
fn sanitize_permissions(doc: &mut JsonMap, policy: bool) {
    let Some(Value::Object(permissions)) = doc.get_mut("permissions") else {
        return;
    };
    for list in ["allow", "deny", "ask"] {
        if let Some(Value::Array(rules)) = permissions.get_mut(list) {
            let kept: Vec<Value> = rules
                .iter()
                .filter(|rule| {
                    rule.as_str()
                        .is_some_and(|rule| permission_rule_is_valid(rule, Some(list)))
                })
                .cloned()
                .collect();
            if !(policy && list != "allow" && !rules.is_empty() && kept.is_empty()) {
                *rules = kept;
            }
        }
    }
}

/// TS `AN`: invalid `extraKnownMarketplaces` entries are dropped, except
/// those of a source kind this release does not know.
fn sanitize_marketplaces(doc: &mut JsonMap) {
    const KNOWN: [&str; 10] = [
        "url",
        "github",
        "git",
        "npm",
        "file",
        "directory",
        "skills-dir",
        "hostPattern",
        "pathPattern",
        "settings",
    ];
    const PLUGIN_SOURCES: [&str; 7] = [
        "npm",
        "url",
        "github",
        "git-subdir",
        "archive",
        "command",
        "unsupported",
    ];
    let key = "extraKnownMarketplaces";
    let Some(value) = doc.get_mut(key) else {
        return;
    };
    let Value::Object(entries) = value else {
        doc.remove(key);
        return;
    };
    let schema = &find(field(key), "record")["value"];
    entries.retain(|name, entry| {
        let source_kind = entry["source"]["source"].as_str();
        let unknown_plugin_source = entry["source"]["plugins"]
            .as_array()
            .is_some_and(|plugins| {
                plugins.iter().any(|p| {
                    p["source"]["source"]
                        .as_str()
                        .is_some_and(|s| !PLUGIN_SOURCES.contains(&s))
                })
            });
        match parse(schema, Some(entry.clone())) {
            Err(()) => source_kind.is_some_and(|s| !KNOWN.contains(&s)) || unknown_plugin_source,
            Ok(parsed) => {
                let parsed = parsed.unwrap_or(Value::Null);
                parsed["source"]["source"] != "settings"
                    || parsed["source"]["name"] == name.as_str()
            }
        }
    });
}

/// TS `CN`: `modelPicker` keeps its valid rows.
fn sanitize_model_picker(doc: &mut JsonMap) {
    let key = "modelPicker";
    let Some(value) = doc.get_mut(key) else {
        return;
    };
    let Some(picker) = value
        .as_object_mut()
        .filter(|p| p.get("options").is_some_and(Value::is_array))
    else {
        doc.remove(key);
        return;
    };
    if picker
        .get("replaceBuiltInOptions")
        .is_some_and(|v| !v.is_boolean())
    {
        picker.remove("replaceBuiltInOptions");
    }
    let row = &find(&find(field(key), "object")["shape"]["options"], "array")["items"];
    if let Some(Value::Array(options)) = picker.get_mut("options") {
        options.retain(|option| parse(row, Some(option.clone())).is_ok());
    }
}

/// TS `bN`: `modelPricing` keeps its valid multiplier and rows.
fn sanitize_model_pricing(doc: &mut JsonMap) {
    let key = "modelPricing";
    let Some(value) = doc.get_mut(key) else {
        return;
    };
    let Value::Object(pricing) = value else {
        doc.remove(key);
        return;
    };
    let shape = &find(field(key), "object")["shape"];
    if let Some(multiplier) = pricing.get("multiplier") {
        if parse(&shape["multiplier"], Some(multiplier.clone())).is_err() {
            pricing.remove("multiplier");
        }
    }
    match pricing.get_mut("overrides") {
        Some(Value::Object(rows)) => {
            let row = &find(&shape["overrides"], "record")["value"];
            rows.retain(|model, rate| {
                model != "constructor"
                    && model != "__proto__"
                    && parse(row, Some(rate.clone())).is_ok()
            });
        }
        Some(_) => {
            pricing.remove("overrides");
        }
        None => {}
    }
}

// ---- hooks (TS `pN` / `fN`) ------------------------------------------------

fn is_hook_event(key: &str) -> bool {
    schema().hook_events.iter().any(|e| e == key)
}

/// TS `qm`: an object naming a guard event with hooks.
fn names_guard_hooks(value: &Value) -> bool {
    value.as_object().is_some_and(|map| {
        map.iter().any(|(key, v)| {
            GUARD_EVENTS.contains(&key.as_str())
                && !v.is_null()
                && !v.as_array().is_some_and(Vec::is_empty)
        })
    })
}

/// TS `Ma`: something shaped like a hook matcher.
fn looks_like_matcher(value: &Value) -> bool {
    let Some(map) = value.as_object() else {
        return false;
    };
    if !map.contains_key("matcher") && map.keys().any(|k| is_hook_event(k)) {
        return false;
    }
    match map.get("hooks") {
        Some(Value::Array(hooks)) => !hooks.is_empty(),
        Some(Value::Object(hooks)) => {
            map.contains_key("matcher") || hooks.get("type").is_some_and(Value::is_string)
        }
        _ => false,
    }
}

/// TS `rs`: guard hooks within `depth` levels.
fn holds_guard_hooks(
    value: &Value,
    depth: usize,
    matchers_count: bool,
    unscanned: &[&str],
    in_hooks_list: bool,
) -> bool {
    if names_guard_hooks(value) || (matchers_count && looks_like_matcher(value)) {
        return true;
    }
    if depth == 0 {
        return false;
    }
    match value {
        Value::Array(items) => items.iter().any(|item| {
            holds_guard_hooks(item, depth - 1, matchers_count, unscanned, in_hooks_list)
        }),
        Value::Object(map) => {
            if in_hooks_list && map.get("type").is_some_and(Value::is_string) {
                return false;
            }
            map.iter().any(|(key, v)| {
                !unscanned.contains(&key.as_str())
                    && holds_guard_hooks(
                        v,
                        depth - 1,
                        matchers_count && !is_hook_event(key),
                        unscanned,
                        key == "hooks" && v.is_array(),
                    )
            })
        }
        _ => false,
    }
}

/// TS `Xm(p, Zm)`: guard hooks declared outside `hooks` (fatal).
fn misplaced_hooks(doc: &JsonMap) -> bool {
    names_guard_hooks(&Value::Object(doc.clone()))
        || doc.iter().any(|(key, v)| {
            key != "hooks"
                && !UNSCANNED.contains(&key.as_str())
                && holds_guard_hooks(v, 3, !is_hook_event(key), &UNSCANNED, false)
        })
}

/// TS `yc`.
fn matcher_or_guard(value: &Value) -> bool {
    looks_like_matcher(value)
        || value
            .as_array()
            .is_some_and(|a| a.iter().any(matcher_or_guard))
        || names_guard_hooks(value)
}

/// TS `uN`: a `null` deep in nested arrays.
fn deep_null(items: &[Value]) -> bool {
    let mut stack = vec![(items, 1usize)];
    while let Some((array, depth)) = stack.pop() {
        for item in array {
            match item {
                Value::Array(inner) => stack.push((inner, depth + 1)),
                _ if depth >= MAX_DEPTH / 2
                    && (item.is_null()
                        || item
                            .as_object()
                            .is_some_and(|m| m.values().any(Value::is_null))) =>
                {
                    return true
                }
                _ => {}
            }
        }
    }
    false
}

/// TS `fN`: drops what cannot be a hook and reports what must stop the
/// file (`false`). As TS, the walk always completes: a guard event's bad
/// matcher, and a matcher holding guard hooks, stay for the schema.
fn sanitize_hooks(doc: &mut JsonMap) -> bool {
    let Some(hooks) = doc.get_mut("hooks") else {
        return true;
    };
    let Value::Object(events) = hooks else {
        let keep = hooks.as_array().is_some_and(|items| {
            items.iter().any(Value::is_object) || matcher_or_guard(hooks) || deep_null(items)
        });
        // Kept, the schema then refuses the file.
        if !keep {
            doc.remove("hooks");
        }
        return true;
    };
    if looks_like_matcher(&Value::Object(events.clone())) {
        return true;
    }
    let mut changed = false;
    let keys: Vec<String> = events.keys().cloned().collect();
    for key in keys {
        let value = &events[&key];
        let keep = if !is_hook_event(&key) {
            holds_guard_hooks(value, 3, !value.is_array(), &[], false)
        } else if !value.is_array() {
            (GUARD_EVENTS.contains(&key.as_str()) && !value.is_null())
                || holds_guard_hooks(value, 3, false, &[], false)
        } else {
            true
        };
        if !keep {
            events.remove(&key);
            changed = true;
        }
    }
    let matcher = &find(&find(field("hooks"), "record")["value"], "array")["items"];
    let entry = &find(&matcher["shape"]["hooks"], "array")["items"];
    let types: Vec<Value> = entry["options"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|option| option["shape"]["type"]["values"][0].clone())
        .collect();
    let mut fatal = false;
    for (event, matchers) in events.iter_mut() {
        let Value::Array(matchers) = matchers else {
            continue;
        };
        let guard = GUARD_EVENTS.contains(&event.as_str());
        let mut index = matchers.len();
        while index > 0 {
            index -= 1;
            let item = &matchers[index];
            if holds_guard_hooks(item, 3, false, &[], false) {
                // TS `Qm`: unloadable either way, and kept.
                fatal = true;
                continue;
            }
            let hooks_ok = item.get("hooks").is_some_and(Value::is_array);
            if !item.is_object() || !hooks_ok {
                if guard {
                    fatal = true;
                    continue;
                }
                matchers.remove(index);
                changed = true;
                continue;
            }
            let mut bad_entries = false;
            if let Some(Value::Array(list)) = matchers[index].get_mut("hooks") {
                let mut i = list.len();
                while i > 0 {
                    i -= 1;
                    let ok = list[i]
                        .as_object()
                        .is_some_and(|e| e.get("type").is_some_and(|t| types.contains(t)))
                        && parse(entry, Some(list[i].clone())).is_ok();
                    if !ok {
                        bad_entries = true;
                        if !guard {
                            list.remove(i);
                            changed = true;
                        }
                    }
                }
            }
            let mut probe = matchers[index].clone();
            if guard {
                probe["hooks"] = json!([]);
            }
            if parse(matcher, Some(probe)).is_err() {
                if !guard {
                    matchers.remove(index);
                }
                fatal |= guard;
                changed |= !guard;
                continue;
            }
            fatal |= guard && bad_entries;
        }
    }
    if changed && events.is_empty() {
        doc.remove("hooks");
    }
    !fatal
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_doc(value: Value) -> Option<Value> {
        parse_settings_document(value.as_object().unwrap().clone()).map(Value::Object)
    }

    #[test]
    fn a_type_error_outside_a_catch_stops_the_file() {
        assert_eq!(parse_doc(json!({"model": 5})), None);
        assert_eq!(parse_doc(json!({"permissions": {"allow": "Bash"}})), None);
        assert_eq!(
            parse_doc(json!({"model": "opus", "cleanupPeriodDays": 0})),
            None
        );
    }

    #[test]
    fn a_catch_field_that_fails_is_dropped_or_substituted() {
        assert_eq!(
            parse_doc(json!({"effortLevel": "huge", "model": "m"})),
            Some(json!({"model": "m"}))
        );
        assert_eq!(
            parse_doc(json!({"desktopMcpServersListScope": 5})),
            Some(json!({"desktopMcpServersListScope": "all"}))
        );
    }

    #[test]
    fn transforms_and_preprocessors_apply() {
        assert_eq!(
            parse_doc(json!({"attribution": true})),
            Some(json!({"attribution": {}}))
        );
        assert_eq!(
            parse_doc(json!({"permissions": {"defaultMode": "manual"}})),
            Some(json!({"permissions": {"defaultMode": "default"}}))
        );
        assert_eq!(
            parse_doc(json!({"env": {"N": 1, "B": true}})),
            Some(json!({"env": {"N": "1", "B": "true"}}))
        );
    }

    // Outside macOS `normalize_sandbox` drops network `ask` rules, so only
    // macOS shows how a rule parsed.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_network_ask_rule_with_yes_covers_needs_a_path_or_access() {
        let doc = |rule: Value| json!({"sandbox": {"network": {"ask": [rule]}}});
        let with_path = doc(json!({"domain": "a.com", "path": "/b/*", "yesCovers": "/b/*"}));
        assert_eq!(parse_doc(with_path.clone()), Some(with_path));
        // Without one, the rule fails and its catch holds the whole site.
        assert_eq!(
            parse_doc(doc(json!({"domain": "a.com", "yesCovers": "/b/*"}))),
            Some(doc(json!({
                "domain": ["a.com"],
                "reason": "A network rule in settings can't be read, so it holds the whole site",
                "yesLasts": "request"
            })))
        );
    }

    #[test]
    fn unknown_keys_pass_at_the_top_and_strip_where_zod_strips() {
        assert_eq!(
            parse_doc(json!({"notASetting": [1], "worktree": {"baseRef": "head", "x": 1}})),
            Some(json!({"worktree": {"baseRef": "head"}, "notASetting": [1]}))
        );
        // `permissions` passes unknown keys through.
        assert_eq!(
            parse_doc(json!({"permissions": {"later": true}})),
            Some(json!({"permissions": {"later": true}}))
        );
    }

    #[test]
    fn values_nested_too_deep_are_cut() {
        let mut deep = json!("leaf");
        for _ in 0..70 {
            deep = json!({"k": deep});
        }
        let parsed = parse_doc(json!({"notASetting": deep.clone(), "model": "m"})).unwrap();
        let mut value = &parsed["notASetting"];
        let mut depth = 0;
        while let Some(inner) = value.get("k") {
            value = inner;
            depth += 1;
        }
        assert_eq!((depth, value), (63, &Value::Null));
        // Cut in nested-array hooks, the file stops.
        let mut nested = json!([]);
        for _ in 0..70 {
            nested = json!([nested]);
        }
        assert_eq!(parse_doc(json!({"hooks": nested})), None);
    }

    #[test]
    fn sanitizers_drop_invalid_entries_before_the_schema() {
        assert_eq!(
            parse_doc(json!({
                "permissions": {"allow": ["Bash(ls *)", "", 3, "bash", "Edit()", "mcp__s__*"],
                                "deny": ["WebFetch(https://x)", "Read(*.env)"]},
                "allowedMarketplaces": [],
                "allowManagedHooksOnly": null,
                "disableDeepLinkRegistration": true,
                "teammateMode": "nope",
                "allowedMcpServers": [{"serverName": "ok"}, {"serverName": "a", "serverUrl": "b"}]
            })),
            Some(json!({
                "permissions": {"allow": ["Bash(ls *)", "mcp__s__*"], "deny": ["Read(*.env)"]},
                "allowedMcpServers": [{"serverName": "ok"}],
                "strictKnownMarketplaces": [],
                "disableDeepLinkRegistration": "disable"
            }))
        );
    }

    #[test]
    fn hook_sanitizing_drops_bad_entries_but_stops_on_guard_hooks() {
        let ok = json!({"type": "command", "command": "true"});
        assert_eq!(
            parse_doc(json!({"hooks": {
                "Stop": [{"hooks": [ok.clone(), {"type": "nope"}]}, 7],
                "NotAnEvent": []
            }})),
            Some(json!({"hooks": {"Stop": [{"hooks": [ok.clone()]}]}}))
        );
        assert_eq!(
            parse_doc(json!({"hooks": {"PreToolUse": [{"hooks": [ok, {"type": "nope"}]}]}})),
            None
        );
        assert_eq!(
            parse_doc(json!({"other": {"PreToolUse": [{"hooks": []}], "x": 1}})),
            None
        );
        // A managed document (TS `_k`): `fN`'s fatal report is ignored, a
        // matcher holding guard hooks stays (`Qm`), other events are still
        // cleaned, and the schema (`lu`) strips the matcher's extra key.
        let ok = json!({"type": "command", "command": "true"});
        let nested = json!([{"hooks": [ok.clone()]}]);
        let managed = |hooks: Value| {
            let doc = json!({"hooks": hooks}).as_object().unwrap().clone();
            super::super::managed::parse_managed_document(doc, "f").settings
        };
        assert_eq!(
            managed(json!({
                "PostToolUse": [{"matcher": "Bash", "hooks": [ok.clone()], "PreToolUse": nested}],
                "PreToolUse": [{"hooks": [ok.clone()], "PermissionRequest": nested}],
                "Stop": [{"hooks": [ok.clone(), {"type": "nope"}]}]
            }))["hooks"],
            json!({
                "PostToolUse": [{"matcher": "Bash", "hooks": [ok.clone()]}],
                "PreToolUse": [{"hooks": [ok.clone()]}],
                "Stop": [{"hooks": [ok.clone()]}]
            })
        );
        // A guard event's bad entry stays and fails the schema: no hooks.
        assert!(
            !managed(json!({"PreToolUse": [{"hooks": [ok, {"type": "nope"}]}]}))
                .contains_key("hooks")
        );
    }

    #[test]
    fn schema_regexes_and_urls_follow_js() {
        assert!(parse_doc(json!({"quietHours": {"start": "22:00"}})).is_some());
        assert!(parse_doc(json!({"quietHours": {"start": "24:00"}})).is_none());
        // Outside macOS `normalize_sandbox` drops network `allow` rules, so
        // only macOS shows how a rule parsed.
        if cfg!(target_os = "macos") {
            let rule = |rule: Value| json!({"sandbox": {"network": {"allow": [rule]}}});
            let fallback = |host: &str| rule(json!({"domain": [host], "when": "false"}));
            let ok = json!({"domain": "example.com", "path": "/x"});
            assert_eq!(parse_doc(rule(ok.clone())), Some(rule(ok)));
            // A string rule names a domain only; one that is not reads as a rule
            // that never applies to its host (TS `Ld`).
            assert_eq!(
                parse_doc(rule(json!("*.example.com"))),
                Some(rule(json!("*.example.com")))
            );
            assert_eq!(
                parse_doc(rule(json!("example.com/x"))),
                Some(fallback("example.com"))
            );
            assert_eq!(
                parse_doc(rule(json!("https://example.com/x"))),
                Some(fallback("example.com"))
            );
            assert_eq!(parse_doc(rule(json!("exa mple.com"))), Some(fallback("*")));
        }
        let hook =
            |url: &str| json!({"hooks": {"Stop": [{"hooks": [{"type": "http", "url": url}]}]}});
        assert_eq!(
            parse_doc(hook(" https://h.example/x ")),
            Some(hook("https://h.example/x"))
        );
        // TS `Qm`: the bad entry goes, its matcher stays.
        assert_eq!(
            parse_doc(hook("not a url")),
            Some(json!({"hooks": {"Stop": [{"hooks": []}]}}))
        );
    }

    #[test]
    fn sandbox_rules_normalize_to_the_keys_the_engine_reads() {
        // Expected values from TS 0.3.353 `ka` with "macos" and "linux".
        let doc = json!({"sandbox": {
            "network": {
                "deny": ["a.com", {"domain": "b.com", "path": "/x"}, "*.c.com", {"domain": "d*.e.com"}],
                "allow": ["x.com"],
                "deniedDomains": ["z.com"],
            },
            "filesystem": {
                "allow": ["/a", {"path": "/b", "access": "read"}],
                "deny": ["/r", {"path": "/w", "access": "write"}, {"path": "/v", "when": "x"}],
            },
        }});
        let files = json!({
            "allowWrite": ["/a"],
            "denyRead": ["/r", "/v"],
            "denyWrite": ["/r", "/w", "/v"],
            "deny": ["/r", "/v"],
        });
        let normalized = |macos| {
            let mut doc = doc.as_object().cloned().unwrap();
            normalize_sandbox_on(&mut doc, macos);
            Value::Object(doc)
        };
        assert_eq!(
            normalized(true),
            json!({"sandbox": {
                "network": {
                    "deny": [{"domain": "b.com", "path": "/x"}, {"domain": "d*.e.com"}],
                    "allow": ["x.com"],
                    "deniedDomains": ["z.com", "a.com", "*.c.com"],
                },
                "filesystem": files,
            }})
        );
        // Elsewhere only whole-site denies hold, as domain patterns.
        assert_eq!(
            normalized(false),
            json!({"sandbox": {
                "network": {"deniedDomains": ["z.com", "a.com", "*.c.com", "*.e.com"]},
                "filesystem": files,
            }})
        );
    }

    #[test]
    fn deny_patterns_match_ts() {
        // Expected values from TS 0.3.358 `Jd`.
        for (host, want) in [
            ("a.com:*", vec!["a.com"]),
            ("a:b:*", vec!["*"]),
            ("[::1]:*", vec!["[::1]"]),
            ("d*.e.com", vec!["*.e.com"]),
            ("*:8080", vec!["*:8080"]),
            ("*:x", vec!["*"]),
            ("*a:b.c", vec!["*"]),
            ("a:*.com", vec!["*"]),
            ("*.1.2:80", vec!["*"]),
            ("x*.com:443", vec!["*.com:443"]),
            ("..a.com.", vec!["a.com", "*.a.com"]),
            (":*", vec!["*"]),
        ] {
            assert_eq!(deny_patterns(host), want, "{host}");
        }
    }

    #[test]
    fn sandbox_ask_paths_are_denied_until_a_prompt_opens_them() {
        let normalized = |files: Value| {
            let mut doc = json!({"sandbox": {"filesystem": files}})
                .as_object()
                .cloned()
                .unwrap();
            normalize_sandbox_on(&mut doc, true);
            doc["sandbox"]["filesystem"].clone()
        };
        // Expected values traced by hand through TS 0.3.358 `PC`, `hi` and `Kd`.
        assert_eq!(
            normalized(json!({
                "allowRead": ["/home"],
                "deny": ["/r"],
                "ask": ["/a", {"yesLasts": "session", "path": ["/b", "/r"], "access": "write"}, {"/c/d": 1}],
            })),
            json!({
                "allowRead": ["/home"],
                "ask": [{"path": "/a"}, {"path": "/b", "access": "write", "yesLasts": "session"}],
                "denyRead": ["/r", "/c/d", "/a"],
                "denyWrite": ["/r", "/c/d", "/a", "/b"],
                "deny": ["/r", "/c/d", "/a"],
            })
        );
        // An unreadable entry that names no path drops every allow.
        assert_eq!(
            normalized(json!({"allow": ["/w"], "allowRead": ["/h"], "ask": {"x": 1}})),
            json!({"ask": []})
        );
    }

    #[test]
    fn credential_mask_patterns_compile_as_js() {
        let mask = |extract: &str| json!({"sandbox": {"credentials": {"files": [{"path": "/a", "mode": "mask", "extract": extract}]}}});
        // Lookaround and backreferences: valid in JS (`new RegExp`).
        for extract in [r"(?<=token=)(\S+)", r"(?<=a+)(b)", r"(?<!x)(y)", r"(\w)\1"] {
            assert_eq!(parse_doc(mask(extract)), Some(mask(extract)), "{extract}");
        }
        // No capturing group, or not a JS pattern: the file does not load.
        for extract in ["(?:x)", "["] {
            assert_eq!(parse_doc(mask(extract)), None, "{extract}");
        }
        // `new RegExp(p)` with no flags, then TS `H_`'s group count; values
        // from node v26.15.0 (`None`: SyntaxError).
        let node: &[(&str, Option<usize>)] = &[
            (r"(?=a)a", Some(0)),
            (r"(?<=a+)b", Some(0)),
            (r"(?P<name>a)", None),
            (r"(?<name>a)\k<name>", Some(1)),
            (r"\k<name>", Some(0)),
            (r"(?<n>a)\k<m>", None),
            (r"(?i)a", None),
            (r"(?i:a)", Some(0)),
            (r"\q", Some(0)),
            (r"\-", Some(0)),
            (r"\/", Some(0)),
            (r"\_", Some(0)),
            (r"a{,2}", Some(0)),
            (r"a{2", Some(0)),
            (r"a{2,1}", None),
            (r"a{1}{2}", None),
            (r"]", Some(0)),
            (r"{", Some(0)),
            (r"\c", Some(0)),
            (r"[\c]", Some(0)),
            (r"[\w-z]", Some(0)),
            (r"[a-\w]", Some(0)),
            (r"[b-a]", None),
            (r"[]", Some(0)),
            (r"[^]", Some(0)),
            (r"\p{L}", Some(0)),
            (r"\1", Some(0)),
            (r"(a)\1", Some(1)),
            (r"(a)\2", Some(1)),
            (r"\01", Some(0)),
            (r"(?<a>x)(?<a>y)", None),
            (r"(?<a>x)|(?<a>y)", Some(2)),
            (r"(?<1a>x)", None),
            (r"\ud800", Some(0)),
            (r"[😀]", Some(0)),
            ("\u{1F600}{2}", Some(0)),
            (r"\u{1F600}", Some(0)),
            (r"\x4", Some(0)),
            (r"(?=a)*", Some(0)),
            (r"(?<=a)*", None),
            (r"^*", None),
            (r"x{99999999999}", Some(0)),
            (r"^(?:(a)|b)$", Some(1)),
            // Annex B: only a lookahead takes a quantifier.
            (r"\b+", None),
            (r"\B{2}", None),
            (r"\b{", Some(0)),
            (r"\b{,2}", Some(0)),
            (r"[\b]+", Some(0)),
            (r"\\b+", Some(0)),
            // Without `u`: UTF-16 code units, no `\u{…}`, no `\uLead\uTrail` pair.
            ("[\u{1F600}-\u{1F601}]", None),
            (r"[\u{1F600}-\u{1F601}]", None),
            (r"[\ud83d\ude00-\ud83d\ude01]", None),
            (r"\u{2}{3}", None),
            (r"[\u{40}-\u{41}]", None),
            (r"[\k<😀-😁>]", None),
            // A group name takes a surrogate pair or `\u{…}` as one character.
            (r"(?<𝒜>x)", Some(1)),
            (r"(?<\u{1d49c}>x)", Some(1)),
            (r"\k<𝒜>(?<𝒜>a)", Some(1)),
        ];
        for &(pattern, groups) in node {
            assert_eq!(js_capture_groups(pattern), groups, "{pattern}");
        }
    }

    #[test]
    #[ignore = "runs node"]
    fn js_capture_groups_matches_node() {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            % 1_000_000;
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/parity/regexp_fuzz.mjs");
        let out = std::process::Command::new("node")
            .args([script, "5000", &seed.to_string()])
            .output()
            .expect("node");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let rows: Vec<(String, Option<usize>)> = serde_json::from_slice(&out.stdout).unwrap();
        let mismatches: Vec<_> = rows
            .iter()
            .filter(|(pattern, groups)| js_capture_groups(pattern) != *groups)
            .collect();
        assert!(mismatches.is_empty(), "seed {seed}: {mismatches:?}");
    }

    #[test]
    fn every_builtin_the_schema_names_is_known() {
        fn walk(node: &Value, names: &mut HashSet<String>) {
            match node {
                Value::Object(map) => {
                    if let Some(Value::String(name)) = map.get("fn") {
                        names.insert(name.clone());
                    }
                    map.values().for_each(|v| walk(v, names));
                }
                Value::Array(items) => items.iter().for_each(|v| walk(v, names)),
                _ => {}
            }
        }
        let mut names = HashSet::new();
        walk(&schema().doc, &mut names);
        let declared: HashSet<String> = serde_json::from_str::<JsonMap>(include_str!(
            "../../parity/settings_schema_functions.json"
        ))
        .unwrap()
        .values()
        .filter_map(|v| v.as_str().map(String::from))
        .collect();
        let unknown: Vec<&String> = names.iter().filter(|n| !declared.contains(*n)).collect();
        assert!(unknown.is_empty(), "unported functions: {unknown:?}");
        // Each name has a match arm in transform() or refine().
        let source = include_str!("schema.rs");
        for name in &declared {
            assert!(
                source.contains(&format!("\"{name}\" =>")),
                "no builtin for {name}"
            );
        }
        // Every regex in the schema compiles as Rust.
        fn regexes(node: &Value) {
            match node {
                Value::Object(map) => {
                    for check in map
                        .get("checks")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        if check[0] == "regex" {
                            js_regex(
                                check[1]["source"].as_str().unwrap(),
                                check[1]["flags"].as_str().unwrap(),
                            );
                        }
                    }
                    map.values().for_each(regexes);
                }
                Value::Array(items) => items.iter().for_each(regexes),
                _ => {}
            }
        }
        regexes(&schema().doc);
    }
}
