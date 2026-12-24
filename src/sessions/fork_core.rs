//! TS 0.3.352 `forkSession`'s fork builder, shared by the local and
//! store-backed `fork_session`: the session load (TS `nYe` / `rYe` through
//! `wY`, with the data-flow ledger of TS `nD`, `dY`, `TY` and `hY`) and the
//! fork itself (TS `DY`, with `aYe`, `lYe` and `uYe` for `upToMessageId`).

use crate::error::{ClaudeSDKError, Result};
use crate::sessions::chain::{self, queued_field, truthy, Entry};
use crate::sessions::js::{self, is_plain_object, prop, strict_eq, Key};
use crate::sessions::js_date::js_date_parse;
use crate::sessions::lite;
use crate::sessions::prompt::{first_prompt_in_entries, js_trim, PromptMode};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

/// Result of a fork operation (shared by the local and store paths).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct ForkSessionResult {
    /// UUID of the new forked session.
    pub session_id: String,
}

/// JS `new Date().toISOString()`: UTC, milliseconds.
pub(crate) fn iso_now() -> String {
    chrono::Utc::now()
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}

fn new_uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn obj(value: Value) -> Entry {
    match value {
        Value::Object(map) => map,
        _ => Entry::new(),
    }
}

fn s<'a>(row: &'a Entry, key: &str) -> Option<&'a str> {
    row.get(key).and_then(Value::as_str)
}

fn is(row: &Entry, key: &str, value: &str) -> bool {
    s(row, key) == Some(value)
}

fn uuid(row: &Entry) -> &str {
    s(row, "uuid").unwrap_or_default()
}

/// A JSON number equal to `n` (`===`).
fn is_number(value: Option<&Value>, n: f64) -> bool {
    value.and_then(Value::as_f64) == Some(n)
}

/// TS `He`: `[...new Set(items)]`.
fn dedup(items: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    items
        .into_iter()
        .filter(|item| seen.insert(item.clone()))
        .collect()
}

/// TS `Xn`: a string of 1 to 256 UTF-16 units without control characters.
fn is_name(value: Option<&Value>) -> bool {
    value.and_then(Value::as_str).is_some_and(|text| {
        let units = text.encode_utf16().count();
        units > 0 && units <= 256 && !text.chars().any(|c| c < ' ' || c == '\x7f')
    })
}

fn is_ascii_match(text: &str, pattern: &str) -> bool {
    regex::Regex::new(pattern).is_ok_and(|re| re.is_match(text))
}

// ---------------------------------------------------------------------------
// The data-flow ledger (TS `nD`, `dY`, `np`, `TY`, `hY`)
// ---------------------------------------------------------------------------

/// TS `qU`, `ku`, `Ah`: why a data-flow ledger is incomplete.
const NOT_TRACKED: i64 = 11;
const LOST: i64 = 12;
const UNCOVERED: i64 = 13;

/// One session's ledger: `{records, incomplete?}`.
#[derive(Debug, Clone, Default)]
struct Flow {
    records: Vec<Entry>,
    incomplete: Option<Vec<i64>>,
}

/// TS `ls`: adds each code not yet listed.
fn mark(flow: &mut Flow, codes: &[i64]) {
    for &code in codes {
        let list = flow.incomplete.get_or_insert_with(Vec::new);
        if !list.contains(&code) {
            list.push(code);
        }
    }
}

/// TS `ZU`: the integer codes 1 to 255 (anything else is 1), at least one.
fn codes(value: Option<&Value>) -> Vec<i64> {
    let items = match value {
        Some(Value::Array(items)) => items.as_slice(),
        _ => &[],
    };
    let mut out: Vec<i64> = Vec::new();
    for item in items {
        let code = item
            .as_f64()
            .filter(|n| n.fract() == 0.0 && (1.0..=255.0).contains(n))
            .map_or(1, |n| n as i64);
        if !out.contains(&code) {
            out.push(code);
        }
    }
    if out.is_empty() {
        vec![1]
    } else {
        out
    }
}

/// TS `tD`.
fn is_full(e: &Entry) -> bool {
    e.get("snapshot") == Some(&Value::Bool(true)) || is_plain_object(e.get("delta"))
}

/// TS `cY`.
fn is_response_id(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_str)
        .is_some_and(|id| is_ascii_match(id, r"^msg_(?:staging_|local_)?[A-Za-z0-9]{1,64}$"))
}

/// TS `uY`: a lowercase UUID that is not all zeros.
fn is_lower_uuid(value: Option<&Value>) -> bool {
    value.and_then(Value::as_str).is_some_and(|id| {
        is_ascii_match(id, r"^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$")
            && id.bytes().any(|b| matches!(b, b'1'..=b'9' | b'a'..=b'f'))
    })
}

/// TS `Xv`: a plugin id.
fn is_plugin_id(value: Option<&Value>) -> bool {
    value.and_then(Value::as_str).is_some_and(|id| {
        ["third_party", "local", "unknown"].contains(&id)
            || is_ascii_match(id, r"^[A-Za-z0-9_.-]{1,128}@[A-Za-z0-9_.-]{1,64}$")
    })
}

/// TS `M2e`: a 22-character base58 number.
fn base58(text: &str) -> Option<u128> {
    const ALPHABET: &str = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
    if text.encode_utf16().count() != 22 {
        return None;
    }
    text.chars().try_fold(0u128, |n, c| {
        let digit = ALPHABET.find(c)? as u128;
        n.checked_mul(58)?.checked_add(digit)
    })
}

/// TS `lY` (with `aY`): a connector id ending in `_01<base58>` as a UUID.
fn connector_id(id: &str) -> String {
    let uuid = id.rfind('_').and_then(|at| {
        let n = id[at + 1..].strip_prefix("01")?;
        // Past 128 bits the hex has 33 digits, which TS rejects.
        let hex = format!("{:032x}", base58(n)?);
        Some(format!(
            "{}-{}-{}-{}-{}",
            &hex[..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..]
        ))
    });
    uuid.unwrap_or_else(|| id.to_string())
}

/// TS `gE`: a known server.
fn known_server(e: &Value) -> Option<Entry> {
    let e = e.as_object()?;
    let (id, directory, transport, hash) = (
        e.get("id"),
        e.get("directory_id"),
        e.get("transport"),
        e.get("plugin_id_hash"),
    );
    match e.get("type").and_then(Value::as_str) {
        Some("anthropic") => is_name(id).then(|| obj(json!({"type": "anthropic", "id": id}))),
        Some("claude_ai_connector") => {
            (is_name(id) && (directory == Some(&Value::Null) || is_name(directory))).then(|| {
                let mut out = obj(json!({"type": "claude_ai_connector"}));
                out.insert(
                    "id".into(),
                    connector_id(id.and_then(Value::as_str).unwrap_or_default()).into(),
                );
                if let Some(directory) = directory {
                    out.insert("directory_id".into(), directory.clone());
                }
                out
            })
        }
        Some("client_configured") => (transport
            .and_then(Value::as_str)
            .is_some_and(|t| ["stdio", "http", "in_process"].contains(&t))
            && (hash.is_none() || is_name(hash)))
        .then(|| {
            let mut out = obj(json!({"type": "client_configured", "transport": transport}));
            if let Some(hash) = hash {
                out.insert("plugin_id_hash".into(), hash.clone());
            }
            out
        }),
        _ => None,
    }
}

/// TS `B2e`.
fn server(e: &Value) -> Entry {
    let t = known_server(e).unwrap_or_else(|| obj(json!({"type": "unknown"})));
    let Some(raw) = e
        .as_object()
        .filter(|_| is(&t, "type", "client_configured"))
    else {
        return t;
    };
    let mut n = t;
    if is_lower_uuid(raw.get("directory_id")) {
        n.insert("directory_id".into(), raw["directory_id"].clone());
    }
    if is_plugin_id(raw.get("plugin_id")) {
        n.insert("plugin_id".into(), raw["plugin_id"].clone());
        return n;
    }
    if n.get("plugin_id_hash").is_none() && raw.get("plugin_id").is_none() {
        return n;
    }
    n.insert("plugin_id".into(), "unknown".into());
    n
}

/// TS `Mae`: one web-access step.
fn is_web_step(step: &Value) -> bool {
    let Some(items) = step.as_array() else {
        return false;
    };
    let n = |i: usize| items.get(i).and_then(Value::as_f64);
    let one_of = |v: Option<f64>, list: &[f64]| v.is_some_and(|v| list.contains(&v));
    match items.len() {
        1 => one_of(n(0), &[0.0, 1.0, 2.0, 3.0, 4.0]),
        3 => one_of(n(0), &[0.0, 1.0]) && n(1) == Some(0.0) && one_of(n(2), &[1.0, 2.0]),
        _ => false,
    }
}

/// TS `dY`: a data-flow record checked and rebuilt, or `None`.
fn record(e: &Value) -> Option<Entry> {
    let e = e.as_object()?;
    if let Some(id) = e.get("response_id") {
        if !is_response_id(Some(id)) {
            return None;
        }
        let listed: Vec<Value> = match e.get("listed") {
            Some(Value::Array(items)) => items
                .iter()
                .filter(|v| is_response_id(Some(v)))
                .cloned()
                .collect(),
            _ => Vec::new(),
        };
        let mut out = obj(json!({"response_id": id, "listed": listed}));
        if is_name(e.get("mark_sent_by")) {
            out.insert("mark_sent_by".into(), e["mark_sent_by"].clone());
        }
        return Some(out);
    }
    let mut n = Entry::new();
    if let Some(name @ Value::String(_)) = e.get("tool_name") {
        n.insert("tool_name".into(), name.clone());
    }
    for key in ["tool_use_id", "event_id"] {
        if is_name(e.get(key)) {
            n.insert(key.into(), e[key].clone());
        }
    }
    if !n.contains_key("tool_use_id") && !n.contains_key("event_id") {
        return None;
    }
    if n.contains_key("tool_use_id") && !n.contains_key("tool_name") {
        n.insert("tool_name".into(), "".into());
    }
    if let Some(index) = e.get("inner_call_index") {
        let ok = index.as_f64().is_some_and(|i| {
            // Safe integer, 0 to 2^31 - 1.
            i.fract() == 0.0 && (0.0..2_147_483_648.0).contains(&i)
        });
        if !ok {
            return None;
        }
        n.insert("inner_call_index".into(), index.clone());
    }
    for key in ["no_message", "implicit", "carried", "no_edge", "no_content"] {
        if e.get(key) == Some(&Value::Bool(true)) {
            n.insert(key.into(), true.into());
        }
    }
    if let Some(raw) = e.get("server") {
        n.insert("server".into(), Value::Object(server(raw)));
    }
    if is_name(e.get("mcp_tool_name")) {
        n.insert("mcp_tool_name".into(), e["mcp_tool_name"].clone());
    }
    if let Some(Value::Array(steps)) = e.get("web") {
        if !steps.is_empty() && steps.len() <= 8 && steps.iter().all(is_web_step) {
            n.insert("web".into(), e["web"].clone());
        }
    }
    if let Some(plugin) = e.get("plugin_id") {
        let plugin = if is_plugin_id(Some(plugin)) {
            plugin.clone()
        } else {
            "unknown".into()
        };
        n.insert("plugin_id".into(), plugin);
    }
    if let Some(source) = e.get("source") {
        let source = source.as_object()?;
        let id = source.get("id");
        if !is_name(source.get("type")) || !(is_name(id) || id == Some(&Value::Null)) {
            return None;
        }
        n.insert(
            "source".into(),
            json!({"type": source["type"], "id": id.cloned()}),
        );
    }
    if prop(n.get("source"), "type") == Some(&Value::from("claude_code_session")) {
        if let Some(file @ Value::String(f)) = e.get("file") {
            if f == "transcript" || f == "other" {
                n.insert("file".into(), file.clone());
            }
        }
    }
    if let Some(touched) = e.get("touched") {
        n.insert("touched".into(), Value::Object(touched_record(touched)?));
    }
    Some(n)
}

/// TS `dY`'s `touched` check.
fn touched_record(s: &Value) -> Option<Entry> {
    let s = s.as_object()?;
    let pick = |key: &str, list: &[&'static str]| {
        s.get(key)
            .and_then(Value::as_str)
            .and_then(|v| list.iter().copied().find(|&l| l == v))
    };
    let kind = pick("kind", &["artifact", "memory", "session"])?;
    let action = pick("action", &["read", "write", "copy"])?;
    let (id, to) = (s.get("id"), s.get("to"));
    let (version, previous, created, resource) = (
        s.get("version"),
        s.get("previous_version"),
        s.get("created"),
        s.get("resource_kind"),
    );
    let id_null = id == Some(&Value::Null);
    let memory_write = kind == "memory" && action == "write" && !id_null;
    let memver = |v: Option<&Value>| {
        v.and_then(Value::as_str)
            .is_some_and(|v| is_ascii_match(v, r"^memver_[A-Za-z0-9_-]{1,120}$"))
    };
    let resource_kind = |v: Option<&Value>| {
        v.and_then(Value::as_str).is_some_and(|v| {
            [
                "memory_preferences",
                "memory_profile",
                "memory_index",
                "memory",
            ]
            .contains(&v)
        })
    };
    let ok = (is_name(id) || id_null)
        && (to.is_none() || is_name(to))
        && (version.is_none()
            || (kind == "memory" && action != "copy" && !id_null && memver(version)))
        && (previous.is_none() || (memory_write && memver(previous)))
        && (created.is_none() || (memory_write && created == Some(&Value::Bool(true))))
        && !(previous.is_some() && created.is_some())
        && !((previous.is_some() || created.is_some())
            && (version.is_none() || strict_eq(previous, version)))
        && (resource.is_none() || (kind == "memory" && !id_null && resource_kind(resource)));
    if !ok {
        return None;
    }
    let mut out = obj(json!({"kind": kind, "id": id, "action": action}));
    if let Some(to) = to {
        out.insert("to".into(), to.clone());
    }
    for (key, value) in [("version", version), ("previous_version", previous)] {
        if let Some(v @ Value::String(_)) = value {
            out.insert(key.into(), v.clone());
        }
    }
    if created == Some(&Value::Bool(true)) {
        out.insert("created".into(), true.into());
    }
    if resource_kind(resource) {
        out.insert(
            "resource_kind".into(),
            resource.cloned().unwrap_or_default(),
        );
    }
    Some(out)
}

/// TS `np`: the key a tool-call or event record is merged by.
fn record_key(e: &Entry) -> Option<String> {
    let text = |v: Option<&Value>| match v {
        None | Some(Value::Null) => String::new(),
        Some(v) => js::to_string(Some(v)),
    };
    let head = if let Some(call) = e.get("tool_use_id") {
        match e.get("inner_call_index") {
            None => format!("call\n{}\n", text(Some(call))),
            index => format!(
                "call\n{}\n{}\n{}",
                text(Some(call)),
                text(index),
                text(e.get("tool_name"))
            ),
        }
    } else {
        format!(
            "event\n{}\n{}\n{}",
            text(Some(e.get("event_id")?)),
            text(e.get("tool_name")),
            text(e.get("inner_call_index"))
        )
    };
    let (source, touched) = (e.get("source"), e.get("touched"));
    let mut parts = vec![
        head,
        text(prop(source, "type")),
        text(prop(source, "id")),
        text(prop(touched, "kind")),
        text(prop(touched, "id")),
        text(prop(touched, "action")),
        text(prop(touched, "to")),
    ];
    if let Some(version) = prop(touched, "version") {
        parts.push(text(Some(version)));
    }
    if let Some(previous) = prop(touched, "previous_version") {
        parts.push(format!("previous {}", text(Some(previous))));
    }
    if prop(touched, "created") == Some(&Value::Bool(true)) {
        parts.push("created".into());
    }
    if let Some(kind) = prop(touched, "resource_kind") {
        parts.push(text(Some(kind)));
    }
    Some(parts.join("\n"))
}

/// TS `fY`: record key -> index of its last record.
fn key_index(records: &[Entry]) -> HashMap<String, usize> {
    let mut out = HashMap::new();
    for (i, r) in records.iter().enumerate() {
        if let Some(key) = record_key(r) {
            out.insert(key, i);
        }
    }
    out
}

/// TS `o0`: `next` replaces `prev`.
fn replaces(next: &Entry, prev: &Entry) -> bool {
    const REFUSED: &str = "refused.call";
    !is(next, "tool_name", REFUSED)
        && (is(prev, "tool_name", REFUSED)
            || (prev.get("carried") == Some(&Value::Bool(true))
                && next.get("carried") != Some(&Value::Bool(true))))
}

/// An insertion-ordered JS `Map` with string keys.
#[derive(Debug, Clone, Default)]
struct OrderedMap<V>(Vec<(String, V)>);

impl<V> OrderedMap<V> {
    fn set(&mut self, key: String, value: V) {
        match self.0.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = value,
            None => self.0.push((key, value)),
        }
    }

    fn delete(&mut self, key: &str) {
        self.0.retain(|(k, _)| k != key);
    }

    fn values(self) -> impl Iterator<Item = V> {
        self.0.into_iter().map(|(_, v)| v)
    }
}

/// TS `nD`: folds a `data-flow-records` or `data-flow-incomplete` entry
/// into `flows[at]`. With `others` (TS passes the live `Map#values()`
/// iterator, which the first loop over it uses up), records another
/// response lists are dropped from every ledger.
fn ingest(flows: &mut [Flow], at: usize, e: &Entry, others: bool) {
    match s(e, "type") {
        Some("data-flow-incomplete") => return mark(&mut flows[at], &codes(e.get("codes"))),
        Some("data-flow-records") => {}
        _ => return,
    }
    if !is_number(e.get("v"), 1.0) {
        return mark(&mut flows[at], &[LOST]);
    }
    let Some(Value::Array(raw)) = e.get("records") else {
        return mark(&mut flows[at], &[LOST]);
    };
    let r: Vec<Entry> = raw.iter().filter_map(record).collect();
    if r.len() < raw.len() {
        mark(&mut flows[at], &[LOST]);
    }
    let cut = flows[at]
        .records
        .iter()
        .rposition(|u| u.get("response_id").is_none())
        .map_or(0, |i| i + 1);
    let removed = flows[at].records.split_off(cut);
    let mut responses: OrderedMap<Entry> = OrderedMap::default();
    if !is_full(e) {
        for u in removed {
            let id = s(&u, "response_id").unwrap_or_default().to_string();
            responses.set(id, u);
        }
    }
    let mut calls = Vec::new();
    let mut listed: HashSet<String> = HashSet::new();
    for mut u in r {
        let Some(id) = s(&u, "response_id").map(String::from) else {
            calls.push(u);
            continue;
        };
        if let Some(Value::Array(items)) = u.shift_remove("listed") {
            for f in items.iter().filter_map(Value::as_str) {
                responses.delete(f);
                listed.insert(f.to_string());
            }
        }
        responses.set(id, u);
    }
    let mut used_up = false;
    if !listed.is_empty() && others {
        used_up = true;
        let listed_id = |r: &Entry| s(r, "response_id").is_some_and(|id| listed.contains(id));
        for flow in flows.iter_mut() {
            let last = flow
                .records
                .iter()
                .rev()
                .find(|r| r.get("response_id").is_none() || listed_id(r));
            if last.is_some_and(|r| r.get("response_id").is_some()) {
                flow.records.retain(|r| !listed_id(r));
            }
        }
    }
    if e.get("snapshot") == Some(&Value::Bool(true)) {
        let mut seen = HashSet::new();
        let mut records: Vec<Entry> = calls
            .into_iter()
            .filter(|u| record_key(u).is_none_or(|key| seen.insert(key)))
            .collect();
        records.extend(responses.values());
        flows[at].records = records;
        return;
    }
    if calls.is_empty() && e.get("delta").is_none() {
        flows[at].records.extend(responses.values());
        return;
    }
    let mut index = key_index(&flows[at].records);
    for u in calls {
        let key = record_key(&u);
        let Some(p) = key.as_ref().and_then(|k| index.get(k)).copied() else {
            flows[at].records.push(u);
            if let Some(key) = key {
                index.insert(key, flows[at].records.len() - 1);
            }
            continue;
        };
        let f = &flows[at].records[p];
        if replaces(&u, f) {
            flows[at].records[p] = u;
            continue;
        }
        let no_message = u.get("no_message") == Some(&Value::Bool(true));
        if (no_message && f.get("no_message") != Some(&Value::Bool(true))) || u.get("web").is_some()
        {
            let mut merged = f.clone();
            if no_message {
                merged.insert("no_message".into(), true.into());
            }
            if let Some(web) = u.get("web") {
                merged.insert("web".into(), web.clone());
            }
            flows[at].records[p] = merged;
        }
    }
    flows[at].records.extend(responses.values());
    if let Some(Value::Object(delta)) = e.get("delta") {
        let all = others && !used_up && flows.len() > 1;
        let keys: HashSet<String> = if all {
            flows
                .iter()
                .flat_map(|g| key_index(&g.records).into_keys())
                .collect()
        } else {
            index.into_keys().collect()
        };
        let after = delta.get("after").and_then(record).unwrap_or_default();
        let total = delta
            .get("total")
            .and_then(|t| t.is_number().then(|| t.as_f64()).flatten());
        let covered = total.is_some_and(|total| keys.len() as f64 >= total)
            && keys.contains(&record_key(&after).unwrap_or_default());
        if !covered {
            mark(&mut flows[at], &[UNCOVERED]);
        }
    }
}

// ---------------------------------------------------------------------------
// The session load (TS `nYe`, `rYe`, `wY`)
// ---------------------------------------------------------------------------

/// What TS `nYe` / `rYe` read from a transcript for a fork.
#[derive(Debug, Default)]
pub(crate) struct ForkSource {
    transcript: Vec<Entry>,
    replacements: Vec<Value>,
    relocated_cwd: Option<String>,
    history_suppressed: bool,
    ended_sessions: Option<HashSet<Key>>,
    chat_marked: Option<Entry>,
    atis_latch: Option<String>,
    held_to_connectors: bool,
    tools_used: Option<Vec<String>>,
    tools_stated: Option<Vec<String>>,
    flows: Vec<Flow>,
    flow_ids: Vec<String>,
    uncovered: HashSet<String>,
    data_flow: Option<Flow>,
    derived_from: Option<Vec<Entry>>,
    hybrid_organizations: Option<Vec<String>>,
    request_routes: Option<OrderedMap<Entry>>,
    owner: Option<Entry>,
    /// The session's own `memory-mode` rows (0.3.358).
    memory_modes: Vec<Entry>,
}

/// TS `n0` and `t0`: the derived-from source types and ways.
const DERIVED_TYPES: [&str; 2] = ["claude_code_session", "unknown"];
const DERIVED_VIAS: [&str; 12] = [
    "clear",
    "fork",
    "branch",
    "background",
    "cloud",
    "teleport",
    "teammate",
    "launch",
    "subprocess",
    "resume",
    "import",
    "compact",
];

/// TS `G2e`.
fn derived_session(e: &Value) -> Option<Entry> {
    let e = e.as_object()?;
    let ty = s(e, "type").filter(|t| DERIVED_TYPES.contains(t))?;
    let via = s(e, "via").filter(|v| DERIVED_VIAS.contains(v))?;
    let id = if ty == "unknown" {
        (e.get("id") == Some(&Value::Null)).then_some(Value::Null)?
    } else {
        is_name(e.get("id")).then(|| e["id"].clone())?
    };
    let mut out = obj(json!({"type": ty, "id": id, "via": via}));
    if is_name(e.get("started")) {
        out.insert("started".into(), e["started"].clone());
    }
    Some(out)
}

/// TS `ug`: the first of each `type`, `id`, `via`, `started`.
fn dedup_sessions(items: Vec<Entry>) -> Vec<Entry> {
    let text = |v: Option<&Value>| match v {
        None | Some(Value::Null) => String::new(),
        v => js::to_string(v),
    };
    let mut seen = HashSet::new();
    items
        .into_iter()
        .filter(|e| {
            seen.insert(format!(
                "{}\n{}\n{}\n{}",
                js::to_string(e.get("type")),
                text(e.get("id")),
                js::to_string(e.get("via")),
                text(e.get("started"))
            ))
        })
        .collect()
}

/// TS `eD`.
fn fork_source_session(id: &str) -> Entry {
    obj(json!({"type": "claude_code_session", "id": id, "via": "fork"}))
}

/// TS `CY`: who a session was marked for, or that it is mixed.
fn chat_mark(prev: Option<Entry>, e: &Entry) -> Entry {
    let (began, account, organization, mixed) = (
        e.get("began"),
        e.get("account"),
        e.get("organization"),
        e.get("isMixed"),
    );
    if began.is_none() && account.is_none() && organization.is_none() && mixed.is_none() {
        return prev.unwrap_or_default();
    }
    let is_mixed = || obj(json!({"isMixed": true}));
    let (Some(began), Some(Value::String(_)), Some(Value::String(_))) =
        (began.and_then(Value::as_str), account, organization)
    else {
        return is_mixed();
    };
    let time = js_date_parse(began);
    if truthy(prev.as_ref().and_then(|p| p.get("isMixed")))
        || mixed.is_some()
        || !is_ascii_match(
            began,
            r"^[0-9]{4}-[0-9][0-9]-[0-9][0-9]T[0-9:.]+(Z|[+-][0-9][0-9]:[0-9][0-9])$",
        )
        || time.is_none()
    {
        return is_mixed();
    }
    let Some(mut prev) = prev.filter(|p| p.get("began").is_some()) else {
        return obj(json!({"began": began, "account": account, "organization": organization}));
    };
    if !strict_eq(prev.get("account"), account)
        || !strict_eq(prev.get("organization"), organization)
    {
        return is_mixed();
    }
    let earlier = s(&prev, "began").unwrap_or_default().to_string();
    let diff = js_date_parse(&earlier).zip(time).map(|(a, b)| a - b);
    if diff.is_some_and(|d| d > 0) || (diff == Some(0) && js::utf16_cmp(began, &earlier).is_lt()) {
        prev.insert("began".into(), began.into());
    }
    prev
}

/// TS `SY`: a session owner record.
fn owner(e: &Entry) -> Option<Entry> {
    let account = s(e, "accountUuid").filter(|a| !a.is_empty())?;
    let restricted = match e.get("restricted") {
        Some(Value::Array(items)) => items.contains(&Value::from("ldr")),
        _ => false,
    };
    let mut out = obj(json!({"accountUuid": account}));
    if let Some(org @ Value::String(_)) = e.get("organizationUuid") {
        out.insert("organizationUuid".into(), org.clone());
    }
    if restricted {
        out.insert("restricted".into(), json!(["ldr"]));
    }
    if let Some(via @ ("login" | "console")) = s(e, "via") {
        out.insert("via".into(), via.into());
    }
    if let Some(workspace) = s(e, "workspaceId").filter(|w| w.starts_with("wrkspc_")) {
        out.insert("workspaceId".into(), workspace.into());
    }
    if let Some(profile) = s(e, "profileAccountUuid").filter(|p| !p.is_empty()) {
        out.insert("profileAccountUuid".into(), profile.into());
    }
    Some(out)
}

/// TS `yY`: an API request route with unknown parts as `other`.
fn request_route(e: &Entry) -> Option<Entry> {
    let (provider, credential) = (s(e, "provider")?, s(e, "credential")?);
    if provider == "unrecorded" && credential == "unrecorded" {
        return Some(unrecorded_route());
    }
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
    const CREDENTIALS: [&str; 6] = ["login", "key", "token", "cloud", "gateway", "none"];
    let provider = if PROVIDERS.contains(&provider) {
        provider
    } else {
        "other"
    };
    let credential = if CREDENTIALS.contains(&credential) {
        credential
    } else {
        "other"
    };
    Some(obj(json!({"provider": provider, "credential": credential})))
}

/// TS `pg`.
fn unrecorded_route() -> Entry {
    obj(json!({"provider": "unrecorded", "credential": "unrecorded"}))
}

/// TS `ig.read`'s answer for a reader of the row's own session: whether
/// the row is a session mark the reader keeps.
pub(crate) fn is_session_mark(e: &Entry) -> bool {
    const TRANSCRIPT_TYPES: [&str; 5] = ["user", "assistant", "attachment", "system", "progress"];
    let ty = s(e, "type").unwrap_or_default();
    if TRANSCRIPT_TYPES.contains(&ty) && e.get("uuid").is_some_and(Value::is_string) {
        return false;
    }
    match ty {
        "history-suppression"
        | "hybrid-organization"
        | "curious-sprout"
        | "api-request-route"
        | "ended-by-model"
        | "data-flow-records"
        | "data-flow-incomplete" => true,
        "session-owner" => owner(e).is_some_and(|o| o.contains_key("restricted")),
        "isolation-latch" => truthy(e.get("side")) && !is(e, "side", "web"),
        // The rest are kept only for the reader's own session.
        _ if !e.get("sessionId").is_some_and(Value::is_string) => false,
        "content-replacement" => e.get("replacements").is_some_and(Value::is_array),
        "atis-latch" => s(e, "atis").is_some_and(|a| a.bytes().all(|b| (0x21..=0x7e).contains(&b))),
        "tools-used" => e.get("tools").is_some_and(Value::is_array),
        "memory-mode" | "derived-from" => true,
        "relocated" => s(e, "relocatedCwd").is_some_and(|c| !c.is_empty()),
        _ => false,
    }
}

impl ForkSource {
    /// TS `nYe`: a JSONL buffer read line by line (lossy UTF-8).
    pub(crate) fn from_bytes(buf: &[u8], session_id: &str) -> Self {
        const SNAPSHOT: &[u8] = b"{\"type\":\"file-history-snapshot\"";
        let mut source = Self::default();
        for line in chain::lines(buf) {
            // TS `eY`: a snapshot line with no other `"type"` and no `\u00`.
            if line.starts_with(SNAPSHOT)
                && !contains(&line[SNAPSHOT.len()..], b"\"type\"")
                && !contains(line, b"\\u00")
            {
                continue;
            }
            let text = String::from_utf8_lossy(line);
            if let Some(Value::Object(e)) = js::json_parse(strip_owner_bom(&text)) {
                source.read(&e, session_id);
            }
        }
        source.finish(session_id)
    }

    /// TS `rYe`: entries a `SessionStore` loaded.
    pub(crate) fn from_entries(entries: &[Entry], session_id: &str) -> Self {
        let mut source = Self::default();
        for e in entries {
            source.read(e, session_id);
        }
        source.finish(session_id)
    }

    /// TS `rD`: the ledger of `id`, added when missing.
    fn flow(&mut self, id: &str) -> usize {
        match self.flow_ids.iter().position(|f| f == id) {
            Some(at) => at,
            None => {
                self.flow_ids.push(id.to_string());
                self.flows.push(Flow::default());
                self.flows.len() - 1
            }
        }
    }

    /// TS `wY`.
    fn read(&mut self, e: &Entry, session_id: &str) {
        const TRANSCRIPT_TYPES: [&str; 5] =
            ["user", "assistant", "attachment", "system", "progress"];
        let ty = s(e, "type").unwrap_or_default();
        let own = is(e, "sessionId", session_id);
        if TRANSCRIPT_TYPES.contains(&ty) && e.get("uuid").is_some_and(Value::is_string) {
            self.transcript.push(e.clone());
            if ty == "system"
                && is(e, "subtype", "compact_boundary")
                && e.get("isSidechain") != Some(&Value::Bool(true))
            {
                if let Some(id) = s(e, "sessionId") {
                    self.uncovered.insert(id.to_string());
                }
            }
            if e.get("dataFlowOn") != Some(&Value::Bool(true)) && !truthy(e.get("isSidechain")) {
                for flow in &mut self.flows {
                    mark(flow, &[NOT_TRACKED]);
                }
            }
            return;
        }
        match ty {
            "history-suppression" => self.history_suppressed = true,
            "curious-sprout" => self.chat_marked = Some(chat_mark(self.chat_marked.take(), e)),
            "ended-by-model" => {
                if let Some(key) = Key::of(e.get("sessionId")) {
                    self.ended_sessions
                        .get_or_insert_with(HashSet::new)
                        .insert(key);
                }
            }
            "atis-latch" if own => {
                if let Some(atis) =
                    s(e, "atis").filter(|a| a.bytes().all(|b| (0x21..=0x7e).contains(&b)))
                {
                    self.atis_latch = Some(atis.to_string());
                }
            }
            "isolation-latch" if truthy(e.get("side")) && !is(e, "side", "web") => {
                self.held_to_connectors = true;
            }
            "tools-used" if own && e.get("tools").is_some_and(Value::is_array) => {
                let strings = |v: Option<&Value>| -> Vec<String> {
                    v.and_then(Value::as_array)
                        .map(|items| {
                            items
                                .iter()
                                .filter_map(Value::as_str)
                                .map(String::from)
                                .collect()
                        })
                        .unwrap_or_default()
                };
                let tools = strings(e.get("tools"))
                    .into_iter()
                    .filter(|t| !t.is_empty());
                let used = tools.chain(self.tools_used.take().unwrap_or_default());
                self.tools_used = Some(dedup(used));
                if e.get("stated").is_some_and(Value::is_array) {
                    let stated = self.tools_stated.take().unwrap_or_default();
                    self.tools_stated =
                        Some(dedup(stated.into_iter().chain(strings(e.get("stated")))));
                }
            }
            "data-flow-records" | "data-flow-incomplete"
                if e.get("sessionId").is_some_and(Value::is_string)
                    && e.get("agentId").is_none() =>
            {
                let id = s(e, "sessionId").unwrap_or_default().to_string();
                let at = self.flow(&id);
                ingest(&mut self.flows, at, e, true);
                if ty == "data-flow-records" && is_full(e) {
                    self.uncovered.remove(&id);
                }
            }
            "derived-from" if own => {
                let (sessions, lost) = match e.get("sessions") {
                    Some(Value::Array(items)) if is_number(e.get("v"), 1.0) => {
                        let all: Vec<Option<Entry>> = items.iter().map(derived_session).collect();
                        let lost = all.iter().any(Option::is_none);
                        (dedup_sessions(all.into_iter().flatten().collect()), lost)
                    }
                    _ => (Vec::new(), true),
                };
                self.derived_from = Some(if lost {
                    let mut all = self.derived_from.take().unwrap_or_default();
                    all.extend(sessions);
                    dedup_sessions(all)
                } else {
                    sessions
                });
                if lost {
                    let at = self.flow(session_id);
                    mark(&mut self.flows[at], &[LOST]);
                }
            }
            "hybrid-organization" => {
                // TS `EY(undefined, id)` with `Is`.
                let org = s(e, "organizationUuid").filter(|id| {
                    is_ascii_match(
                        id,
                        r"(?i)^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$",
                    )
                });
                if let Some(org) = org {
                    let mut all = self.hybrid_organizations.take().unwrap_or_default();
                    all.push(org.to_lowercase());
                    self.hybrid_organizations = Some(dedup(all));
                }
            }
            "api-request-route" => {
                if let Some(route) = request_route(e) {
                    let key = format!(
                        "{}:{}",
                        s(&route, "provider").unwrap_or_default(),
                        s(&route, "credential").unwrap_or_default()
                    );
                    self.request_routes
                        .get_or_insert_with(OrderedMap::default)
                        .set(key, route);
                }
            }
            "session-owner" => {
                if let Some(found) = owner(e).filter(|o| o.contains_key("restricted")) {
                    self.owner.get_or_insert(found);
                }
            }
            "content-replacement" if own => {
                if let Some(Value::Array(items)) = e.get("replacements") {
                    self.replacements
                        .extend(items.iter().filter(|v| v.is_object()).cloned());
                }
            }
            "relocated" if own => {
                if let Some(cwd) = s(e, "relocatedCwd").filter(|c| !c.is_empty()) {
                    self.relocated_cwd = Some(cwd.to_string());
                }
            }
            "memory-mode" if own => self.memory_modes.push(e.clone()),
            _ => {}
        }
    }

    /// TS `TY` (with `hY`): the session's own ledger, merged over every
    /// session's, when it has one.
    fn finish(mut self, session_id: &str) -> Self {
        if self.flow_ids.iter().any(|id| id == session_id) {
            let mut merged = vec![Flow::default()];
            let records: Vec<Value> = self
                .flows
                .iter()
                .flat_map(|f| f.records.iter().cloned().map(Value::Object))
                .collect();
            let all = obj(json!({"type": "data-flow-records", "v": 1, "records": records}));
            ingest(&mut merged, 0, &all, false);
            let mut flow = merged.remove(0);
            let codes: Vec<i64> = self
                .flows
                .iter()
                .flat_map(|f| f.incomplete.clone().unwrap_or_default())
                .collect();
            mark(&mut flow, &codes);
            if self.flow_ids.iter().any(|id| self.uncovered.contains(id)) {
                mark(&mut flow, &[UNCOVERED]);
            }
            self.data_flow = Some(flow);
        }
        self
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// TS `_Y`: a session-owner line naming `restricted` loses its BOM.
fn strip_owner_bom(text: &str) -> &str {
    if text.contains("\"restricted\"") && is_ascii_match(text, OWNER_TYPE) {
        text.strip_prefix('\u{feff}').unwrap_or(text)
    } else {
        text
    }
}

/// TS `V2e`, with JS `\s`.
const OWNER_TYPE: &str = "\"type\"[\t\n\u{b}\u{c}\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]*:[\t\n\u{b}\u{c}\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]*\"session-owner\"";

// ---------------------------------------------------------------------------
// The fork (TS `DY`)
// ---------------------------------------------------------------------------

/// A transcript row of the fork. TS gives every row a `parentUuid` key
/// (`{...h, parentUuid}`), which can hold `undefined`: `undefined_parent`
/// keeps that key's place (a `null` here) while reads see no parent.
#[derive(Debug, Clone)]
struct Row {
    e: Entry,
    undefined_parent: bool,
}

impl Row {
    fn parent(&self) -> Option<&Value> {
        if self.undefined_parent {
            None
        } else {
            self.e.get("parentUuid")
        }
    }

    fn uuid(&self) -> &str {
        uuid(&self.e)
    }

    /// The row as TS code sees it (no `parentUuid` when undefined).
    fn seen(&self) -> Entry {
        let mut e = self.e.clone();
        if self.undefined_parent {
            e.shift_remove("parentUuid");
        }
        e
    }

    fn with_parent(&self, parent: Value) -> Row {
        let mut e = self.e.clone();
        e.insert("parentUuid".into(), parent);
        Row {
            e,
            undefined_parent: false,
        }
    }
}

/// TS `vY` (0.3.358 `U4`, spread before `sessionId`): `isSidechain: false`
/// and these `undefined` keys.
const NOT_INHERITED: [&str; 3] = ["sessionKind", "entrypointInherited", "nestedSession"];

/// TS 0.3.358 `nP`: `U4` and these `undefined` keys, spread after
/// `forkedFrom`.
const NOT_INHERITED_AFTER: [&str; 9] = [
    "teamName",
    "agentName",
    "slug",
    "sourceToolAssistantUUID",
    "summarizedTurnPromptUuids",
    "droppedPromptUuids",
    "sentAsUuid",
    "turnAttributionKey",
    "askedToGoOn",
];

/// `{...row, ...keys}` for `isSidechain: false` and `undefined` keys.
fn not_inherited(mut e: Entry, keys: &[&str]) -> Entry {
    e.insert("isSidechain".into(), false.into());
    for key in keys {
        e.shift_remove(*key);
    }
    e
}

/// TS 0.3.358 `jG`: a voice-call row's `origin` references, or the
/// `spokenOnCall.lineUuids`, renamed.
fn renamed_voice_call(row: &Entry, ids: &HashMap<String, String>) -> Option<(&'static str, Value)> {
    let rename = |v: &str| ids.get(v).map_or(v, String::as_str).to_string();
    let origin = row.get("origin").and_then(Value::as_object);
    if let Some(origin) = origin.filter(|o| is(o, "kind", "voice-call")) {
        let mut out = origin.clone();
        for key in ["requestUuid", "inReplyToUuid"] {
            if let Some(id) = s(origin, key) {
                out.insert(key.into(), rename(id).into());
            }
        }
        return Some(("origin", Value::Object(out)));
    }
    let spoken = row.get("spokenOnCall").and_then(Value::as_object);
    let lines: Vec<Value> = spoken
        .and_then(|o| o.get("lineUuids"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(|id| rename(id).into())
        .collect();
    if lines.is_empty() {
        return None;
    }
    let mut out = spoken.cloned().unwrap_or_default();
    out.insert("lineUuids".into(), Value::Array(lines));
    Some(("spokenOnCall", Value::Object(out)))
}

/// TS 0.3.358 `jJe`: the slash command a message text holds as tags
/// (`<command-name>`, `<command-args>`, ...), or `None`.
fn slash_command(text: &str) -> Option<(String, String)> {
    const TAGS: [&str; 5] = [
        "command-message",
        "command-name",
        "command-args",
        "skill-format",
        "command-contents",
    ];
    const ARGS_OPEN: &str = "<command-args>";
    const ARGS_CLOSE: &str = "</command-args>";
    let skip_space = |at: usize| {
        at + text[at..]
            .find(|c: char| !crate::sessions::prompt::is_js_space(c))
            .unwrap_or(text.len() - at)
    };
    let mut tags: Vec<(&str, &str)> = Vec::new();
    let mut at = skip_space(0);
    while at < text.len() {
        let rest = &text[at..];
        // `<command-args>([\s\S]*)</command-args>\s*$`, sticky.
        let args = rest.strip_prefix(ARGS_OPEN).and_then(|body| {
            let close = body.rfind(ARGS_CLOSE)?;
            let after = &body[close + ARGS_CLOSE.len()..];
            after
                .chars()
                .all(crate::sessions::prompt::is_js_space)
                .then(|| &body[..close])
        });
        let (name, content, next) = if let Some(content) = args {
            ("command-args", content, text.len())
        } else {
            // `<([a-z-]+)>([\s\S]*?)<\/\1>`, sticky.
            let name_len = rest
                .strip_prefix('<')?
                .find(|c: char| !(c.is_ascii_lowercase() || c == '-'))?;
            let name = &rest[1..1 + name_len];
            let body = rest[1 + name_len..].strip_prefix('>')?;
            if name.is_empty() {
                return None;
            }
            let close = format!("</{name}>");
            let end = body.find(&close)?;
            let consumed = rest.len() - body.len() + end + close.len();
            (name, &body[..end], at + consumed)
        };
        if !TAGS.contains(&name) || tags.iter().any(|(n, _)| *n == name) {
            return None;
        }
        tags.push((name, content));
        at = skip_space(next);
    }
    let get = |name: &str| tags.iter().find(|(n, _)| *n == name).map(|(_, v)| *v);
    let name = js_trim(get("command-name")?);
    if name.is_empty() || get("skill-format").unwrap_or("true") != "true" {
        return None;
    }
    Some((
        name.to_string(),
        js_trim(get("command-args").unwrap_or("")).to_string(),
    ))
}

/// TS 0.3.358 `tP`: the last slash command in a row's message (or the row
/// itself when it has no `message`) text.
fn row_command(row: Option<&Row>) -> Option<(String, String)> {
    let e = &row?.e;
    let holder = match e.get("message") {
        None | Some(Value::Null) => Some(e),
        Some(Value::Object(message)) => Some(message),
        Some(_) => None,
    };
    let texts: Vec<&str> = match holder.and_then(|h| h.get("content")) {
        Some(Value::String(text)) => vec![text.as_str()],
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter(|b| prop(Some(b), "type") == Some(&Value::from("text")))
            .filter_map(|b| prop(Some(b), "text").and_then(Value::as_str))
            .collect(),
        _ => Vec::new(),
    };
    texts.into_iter().rev().find_map(slash_command)
}

/// TS 0.3.358 `M4`: when the fork ends at `/compact`'s output, the skills,
/// command permissions and goal that the compaction restored right after it.
fn restored_by_compact(mut rows: Vec<Row>, all: &[Row], cut: usize) -> Vec<Row> {
    let at = |i: usize| all.get(i);
    if cut == 0 || row_command(at(cut - 1)).is_none_or(|(name, _)| name != "/compact") {
        return rows;
    }
    let attachment_type = |row: Option<&Row>| {
        prop(row.and_then(|r| r.e.get("attachment")), "type")
            .and_then(Value::as_str)
            .map(String::from)
    };
    let mut r = cut + 1;
    while let Some(row) = at(r) {
        let kept = is(&row.e, "type", "attachment")
            || prop(row.e.get("pluginRow"), "name") == Some(&Value::from("state:kept"));
        let linked = row.parent().and_then(Value::as_str) == at(r - 1).map(Row::uuid);
        if !(kept && linked) {
            break;
        }
        r += 1;
    }
    let next = row_command(at(r)).or_else(|| row_command(at(r + 1)));
    let goal = next.is_some_and(|(name, args)| name == "/goal" && !args.is_empty())
        && attachment_type(at(r - 1)).as_deref() == Some("goal_status");
    let end = if goal { r - 1 } else { r };
    for row in all.get(cut + 1..end.min(all.len())).unwrap_or_default() {
        let restored = matches!(
            attachment_type(Some(row)).as_deref(),
            Some("invoked_skills" | "command_permissions" | "goal_status")
        );
        if restored {
            let parent = rows.last().map_or(Value::Null, |p| Value::from(p.uuid()));
            rows.push(row.with_parent(parent));
        }
    }
    rows
}

fn is_compact_boundary(e: &Entry) -> bool {
    is(e, "type", "system") && is(e, "subtype", "compact_boundary")
}

/// `key in value` for a JSON object.
fn has(value: Option<&Value>, key: &str) -> bool {
    value
        .and_then(Value::as_object)
        .is_some_and(|m| m.contains_key(key))
}

/// TS `uc`: the uuid strings a compact boundary preserves.
fn preserved(e: &Entry) -> Vec<&str> {
    let meta = e.get("compactMetadata");
    let messages = prop(meta, "preservedMessages");
    let segment = prop(meta, "preservedSegment");
    let mut out: Vec<&str> = Vec::new();
    if let Some(Value::Array(uuids)) = prop(messages, "uuids") {
        out.extend(uuids.iter().filter_map(Value::as_str));
    }
    for key in ["headUuid", "tailUuid"] {
        if let Some(id) = prop(segment, key).and_then(Value::as_str) {
            out.push(id);
        }
    }
    out
}

/// TS `hE`: the boundary's `preservedMessages ?? preservedSegment`, when
/// it is an object with an `anchorUuid` key; `Some(anchor)`.
fn anchor(e: &Entry) -> Option<Option<&Value>> {
    let meta = e.get("compactMetadata");
    let preserved = match prop(meta, "preservedMessages") {
        None | Some(Value::Null) => prop(meta, "preservedSegment"),
        found => found,
    };
    has(preserved, "anchorUuid").then(|| prop(preserved, "anchorUuid"))
}

/// TS `IY`: a boundary that took no time and anchors at itself.
fn is_instant_boundary(e: &Entry) -> bool {
    is_number(prop(e.get("compactMetadata"), "durationMs"), 0.0)
        && anchor(e).is_some_and(|a| strict_eq(a, e.get("uuid")))
}

/// TS `PY`.
fn is_real_boundary(e: &Entry) -> bool {
    is_compact_boundary(e) && !is_instant_boundary(e)
}

/// TS `aYe`: the cut rows end before a trailing compact boundary, at the
/// last row it keeps.
fn trim_trailing_boundary(e: Vec<Row>) -> Vec<Row> {
    let t = e
        .iter()
        .rposition(|p| is(&p.e, "type", "user") || is(&p.e, "type", "assistant"));
    let Some(n) = e
        .iter()
        .enumerate()
        .position(|(f, p)| t.is_none_or(|t| f > t) && is_real_boundary(&p.e))
    else {
        return e;
    };
    let r = &e[n].e;
    let o = &e[..n];
    let kept: HashSet<&str> = if anchor(r).is_some_and(|a| strict_eq(a, r.get("uuid"))) {
        HashSet::new()
    } else {
        let mut set: HashSet<&str> = preserved(r).into_iter().collect();
        if let Some(logical) = s(r, "logicalParentUuid") {
            set.insert(logical);
        }
        set
    };
    let i = o.iter().rposition(|p| kept.contains(p.uuid()));
    let a = o.iter().rev().find(|p| is_compact_boundary(&p.e));
    let l = match (i, a) {
        (Some(i), Some(a))
            if !is_instant_boundary(&a.e) && preserved(&a.e).contains(&o[i].uuid()) =>
        {
            let target = anchor(&a.e).flatten();
            o.iter()
                .rposition(|p| target.is_some_and(|t| t.as_str() == Some(p.uuid())))
        }
        _ => None,
    };
    let u = i.max(l);
    let d = match u {
        None => o,
        Some(u) => &o[..=u],
    };
    if d.iter().any(|p| !is(&p.e, "type", "progress")) {
        d.to_vec()
    } else {
        e
    }
}

/// TS `lYe`: the boundary anchored at the cut row keeps no preserved
/// messages.
fn drop_preserved_at(anchor_uuid: &str, rows: Vec<Row>) -> Vec<Row> {
    rows.into_iter()
        .map(|mut p| {
            let at_cut = is_real_boundary(&p.e)
                && anchor(&p.e).flatten().and_then(Value::as_str) == Some(anchor_uuid);
            if at_cut {
                if let Some(Value::Object(meta)) = p.e.get_mut("compactMetadata") {
                    for key in ["preservedMessages", "preservedSegment", "postTokens"] {
                        meta.shift_remove(key);
                    }
                }
            }
            p
        })
        .collect()
}

/// TS `uYe`'s state (`{slice, byUuid, live, index, start, leftOut}`).
struct Cut<'a> {
    slice: &'a [Row],
    by_uuid: HashMap<&'a str, &'a Row>,
    live: HashSet<String>,
    index: HashMap<&'a str, usize>,
    start: usize,
    left_out: HashSet<String>,
}

impl Cut<'_> {
    /// TS `sD`.
    fn droppable(&self, id: &str) -> bool {
        !self.live.contains(id) && self.index.get(id).copied().unwrap_or(self.start) >= self.start
    }

    /// TS `AY`: leaves out `id` and its droppable ancestors, then every
    /// row whose parent was left out (one pass in order).
    fn leave_out(&mut self, id: &str) {
        let mut row = self.by_uuid.get(id).copied();
        while let Some(r) = row {
            if !self.droppable(r.uuid()) || self.left_out.contains(r.uuid()) {
                break;
            }
            self.left_out.insert(r.uuid().to_string());
            row = parent_in(&self.by_uuid, r);
        }
        for r in self.slice {
            if let Some(parent) = r.parent().filter(|p| truthy(Some(p))) {
                if parent.as_str().is_some_and(|p| self.left_out.contains(p)) {
                    self.left_out.insert(r.uuid().to_string());
                }
            }
        }
    }
}

/// `row.parentUuid ? byUuid.get(row.parentUuid) : undefined`.
fn parent_in<'a>(by_uuid: &HashMap<&'a str, &'a Row>, row: &Row) -> Option<&'a Row> {
    row.parent()
        .filter(|p| truthy(Some(p)))
        .and_then(Value::as_str)
        .and_then(|p| by_uuid.get(p).copied())
}

/// TS `uYe`: drops the compacted-away rows the conversation no longer
/// reaches from the cut's last row.
fn drop_unreached(e: Vec<Row>) -> std::result::Result<Vec<Row>, chain::Thrown> {
    let Some(t) = e.last() else {
        return Ok(e);
    };
    let n: Vec<Entry> = e
        .iter()
        .map(|p| {
            not_inherited(
                not_inherited(p.seen(), &NOT_INHERITED),
                &NOT_INHERITED_AFTER,
            )
        })
        .collect();
    let mut probe = obj(json!({"type": "system", "uuid": new_uuid(), "parentUuid": t.uuid()}));
    for key in ["sessionId", "timestamp"] {
        if let Some(v) = t.e.get(key) {
            probe.insert(key.into(), v.clone());
        }
    }
    let mut with_probe = n.clone();
    with_probe.push(probe);
    let (r, _) = chain::conversation(with_probe)?;
    let mut index: HashMap<&str, usize> = HashMap::new();
    for (f, p) in e.iter().enumerate() {
        index.entry(p.uuid()).or_insert(f);
    }
    let Some(start) = r.first().and_then(|r0| index.get(uuid(r0)).copied()) else {
        return Ok(e);
    };
    let chain_ids: HashSet<&str> = r.iter().map(uuid).collect();
    let by_uuid: HashMap<&str, &Row> = e.iter().map(|p| (p.uuid(), p)).collect();
    let mut live: HashSet<String> = HashSet::new();
    for p in std::iter::once(t.uuid()).chain(chain_ids.iter().copied()) {
        let mut f = by_uuid.get(p).copied();
        while let Some(row) = f {
            if !live.insert(row.uuid().to_string()) {
                break;
            }
            f = parent_in(&by_uuid, row);
        }
    }
    let mut cut = Cut {
        slice: &e,
        by_uuid,
        live,
        index,
        start,
        left_out: HashSet::new(),
    };
    for p in &e {
        if is_compact_boundary(&p.e)
            && cut.droppable(p.uuid())
            && !preserved(&p.e).iter().any(|f| cut.live.contains(*f))
        {
            cut.leave_out(p.uuid());
        }
    }
    loop {
        let rest: Vec<Entry> = n
            .iter()
            .filter(|g| !cut.left_out.contains(uuid(g)))
            .cloned()
            .collect();
        let (f, terminal) = chain::conversation(rest)?;
        if f.len() == chain_ids.len() && f.iter().all(|g| chain_ids.contains(uuid(g))) {
            break;
        }
        let Some(terminal) = terminal.filter(|t| cut.droppable(uuid(t))) else {
            break;
        };
        cut.leave_out(uuid(&terminal));
    }
    let left_out = cut.left_out;
    Ok(if left_out.is_empty() {
        e
    } else {
        e.into_iter()
            .filter(|p| !left_out.contains(p.uuid()))
            .collect()
    })
}

/// TS `iw`: the row with this uuid, else the row whose queued command came
/// from it.
fn find_message(rows: &[&Entry], id: &str) -> Option<usize> {
    rows.iter().position(|r| uuid(r) == id).or_else(|| {
        rows.iter()
            .position(|r| queued_field(r, "source_uuid") == Some(id))
    })
}

/// TS `Mze`: attachment fields that name transcript rows.
fn row_fields(kind: &str) -> &'static [&'static str] {
    match kind {
        "hook_additional_context" => &["answersRow"],
        "attachment_answer" => &["rowUuid"],
        "blocked_prompts_withdrawn" => &["prompts", "rest"],
        "deferred_tools_record" => &["nameOnlyAnnouncements"],
        "opened_file_in_ide" | "message_sent_at" | "prompt_as_file" => &["promptUuid"],
        _ => &[],
    }
}

/// TS `BK`: an attachment's row references renamed.
fn renamed_attachment(row: &Entry, ids: &HashMap<String, String>) -> Option<Value> {
    let n = row.get("attachment").and_then(Value::as_object)?;
    if !is(row, "type", "attachment") || !n.contains_key("type") {
        return None;
    }
    let kind = s(n, "type")?;
    let fields = row_fields(kind);
    if fields.is_empty() {
        return None;
    }
    let keep_unknown = kind != "deferred_tools_record";
    let rename = |v: &Value| {
        v.as_str()
            .and_then(|id| ids.get(id))
            .map_or_else(|| v.clone(), |id| Value::from(id.as_str()))
    };
    let mut out = n.clone();
    for &field in fields {
        match n.get(field) {
            Some(v @ Value::String(_)) => {
                out.insert(field.into(), rename(v));
            }
            Some(Value::Array(items)) => {
                let kept = items
                    .iter()
                    .filter(|l| keep_unknown || l.as_str().is_some_and(|l| ids.contains_key(l)))
                    .map(rename)
                    .collect();
                out.insert(field.into(), Value::Array(kept));
            }
            _ => {}
        }
    }
    Some(Value::Object(out))
}

/// TS `zK`: a compact boundary's preserved references renamed (and its
/// `runningTurnSends` dropped).
fn renamed_compact_metadata(row: &Entry, ids: &HashMap<String, String>) -> Option<Value> {
    let n = row.get("compactMetadata").and_then(Value::as_object)?;
    if !is(row, "type", "system") {
        return None;
    }
    let (messages, segment) = (n.get("preservedMessages"), n.get("preservedSegment"));
    if messages.is_none() && segment.is_none() && n.get("runningTurnSends").is_none() {
        return None;
    }
    let rename = |u: &Value| {
        u.as_str()
            .and_then(|id| ids.get(id))
            .map_or_else(|| u.clone(), |id| Value::from(id.as_str()))
    };
    let renamed = |u: &Value, fields: &[&str]| {
        let Some(p) = u.as_object() else {
            return u.clone();
        };
        let mut p = p.clone();
        for &f in fields {
            if let Some(g) = p.get_mut(f) {
                *g = match &*g {
                    Value::Array(items) => Value::Array(items.iter().map(rename).collect()),
                    other => rename(other),
                };
            }
        }
        Value::Object(p)
    };
    let mut out: Entry = n
        .iter()
        .filter(|(k, _)| {
            !["preservedMessages", "preservedSegment", "runningTurnSends"].contains(&k.as_str())
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    if let Some(m) = messages {
        out.insert(
            "preservedMessages".into(),
            renamed(m, &["anchorUuid", "uuids", "allUuids"]),
        );
    }
    if let Some(g) = segment {
        out.insert(
            "preservedSegment".into(),
            renamed(g, &["headUuid", "anchorUuid", "tailUuid"]),
        );
    }
    Some(Value::Object(out))
}

/// `Object.assign({}, value, {key: id})` for an object `value`.
fn assigned(value: Option<&Value>, key: &str, id: Value) -> Value {
    let mut out = value
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    out.insert(key.into(), id);
    Value::Object(out)
}

/// TS `OY`: the session an assistant row's request was made in (also on
/// a `session_cron_carry` attachment that carries calls).
fn request_session(row: &Entry) -> Option<Value> {
    let attachment = row.get("attachment");
    let carry = prop(attachment, "type") == Some(&Value::from("session_cron_carry"))
        && prop(attachment, "forCalls") == Some(&Value::Bool(true));
    if !is(row, "type", "assistant") && !carry {
        return None;
    }
    let forked = row
        .get("forkedFrom")
        .filter(|f| f.is_object())
        .and_then(|f| f.get("sessionId"));
    [row.get("requestSessionId"), forked, row.get("sessionId")]
        .into_iter()
        .flatten()
        .find(|v| v.is_string())
        .cloned()
}

fn no_messages(session_id: &str) -> ClaudeSDKError {
    ClaudeSDKError::Session(format!("Session {session_id} has no messages to fork"))
}

/// TS `DY`: the fork's lines and its session id.
pub(crate) fn build_fork_entries(
    source: ForkSource,
    session_id: &str,
    up_to_message_id: Option<&str>,
    title: Option<&str>,
    derive_title: impl FnOnce() -> Option<String>,
) -> Result<(String, Vec<Entry>)> {
    let o: Vec<Entry> = source
        .transcript
        .iter()
        .filter(|h| !truthy(h.get("isSidechain")))
        .cloned()
        .collect();
    let parents = chain::relinked_parents(&o);
    let mut rows: Vec<Row> = o
        .into_iter()
        .zip(parents)
        .map(|(mut e, parent)| {
            let undefined_parent = parent.is_none();
            e.insert("parentUuid".into(), parent.unwrap_or(Value::Null));
            Row {
                e,
                undefined_parent,
            }
        })
        .collect();
    if rows.is_empty() {
        return Err(no_messages(session_id));
    }

    if let Some(up_to) = up_to_message_id.filter(|id| !id.is_empty()) {
        let thrown = ClaudeSDKError::Session;
        let (chain_rows, _) =
            chain::conversation(rows.iter().map(Row::seen).collect()).map_err(thrown)?;
        let mut first: HashMap<&str, usize> = HashMap::new();
        for (k, w) in rows.iter().enumerate() {
            first.entry(w.uuid()).or_insert(k);
        }
        let last = chain_rows
            .iter()
            .filter_map(|w| first.get(uuid(w)).copied())
            .max();
        let after = last.map_or(0, |l| l + 1);
        let candidates: Vec<&Entry> = chain_rows
            .iter()
            .chain(rows[after..].iter().map(|r| &r.e))
            .collect();
        let cut = match find_message(&candidates, up_to) {
            Some(b) => first.get(uuid(candidates[b])).copied(),
            None => find_message(&rows.iter().map(|r| &r.e).collect::<Vec<_>>(), up_to),
        }
        .ok_or_else(|| {
            ClaudeSDKError::telemetry_safe(
                format!("Message {up_to} not found in session {session_id}"),
                "forkSession: upToMessageId not found in session",
            )
        })?;
        let all = rows.clone();
        let rest = rows.split_off(cut + 1);
        let anchor_uuid = rows[cut].uuid().to_string();
        rows = drop_unreached(drop_preserved_at(
            &anchor_uuid,
            trim_trailing_boundary(rows),
        ))
        .map_err(thrown)?;
        let mut reached: Vec<Option<String>> = vec![rows.last().map(|r| r.uuid().to_string())];
        for w in rest {
            if is(&w.e, "type", "user") || is(&w.e, "type", "assistant") {
                continue;
            }
            let hit = match w.parent() {
                None => reached.contains(&None),
                Some(Value::String(p)) => reached.iter().any(|r| r.as_deref() == Some(p)),
                Some(_) => false,
            };
            if !hit {
                continue;
            }
            reached.push(Some(w.uuid().to_string()));
            if is(&w.e, "type", "system")
                && is(&w.e, "content", "")
                && prop(w.e.get("pluginRow"), "name") == Some(&Value::from("state:kept"))
            {
                let k = rows.last().map_or(Value::Null, |r| Value::from(r.uuid()));
                rows.push(w.with_parent(k));
            }
        }
        rows = restored_by_compact(rows, &all, cut);
    }

    let mut ids: HashMap<String, String> = HashMap::new();
    for h in &rows {
        ids.insert(h.uuid().to_string(), new_uuid());
    }
    let written: Vec<&Row> = rows
        .iter()
        .filter(|h| !is(&h.e, "type", "progress"))
        .collect();
    let written_ids: HashMap<String, String> = written
        .iter()
        .map(|h| (h.uuid().to_string(), ids[h.uuid()].clone()))
        .collect();
    if written.is_empty() {
        return Err(no_messages(session_id));
    }
    let by_uuid: HashMap<&str, &Row> = rows.iter().map(|h| (h.uuid(), h)).collect();
    let p = new_uuid();
    let now = iso_now();
    let mut g: Vec<Entry> = Vec::new();
    // `{...head, ...extra}`.
    let spread = |mut head: Entry, extra: &Entry| {
        head.extend(extra.clone());
        head
    };
    if source.history_suppressed {
        g.push(obj(json!({"type": "history-suppression", "sessionId": p, "cause": "fork_inherit", "ts": iso_now()})));
    }
    for org in source.hybrid_organizations.iter().flatten() {
        g.push(obj(
            json!({"type": "hybrid-organization", "sessionId": p, "organizationUuid": org}),
        ));
    }
    if let Some(owner) = source
        .owner
        .as_ref()
        .filter(|o| truthy(o.get("restricted")))
    {
        g.push(spread(
            obj(json!({"type": "session-owner", "sessionId": p})),
            owner,
        ));
    }
    if let Some(marked) = &source.chat_marked {
        g.push(spread(
            obj(json!({"type": "curious-sprout", "sessionId": p})),
            marked,
        ));
    }
    if source.held_to_connectors {
        g.push(obj(
            json!({"type": "isolation-latch", "side": "connectors", "sessionId": p}),
        ));
    }
    let routes: Vec<Entry> = match source.request_routes {
        Some(routes) => routes.values().collect(),
        None => vec![unrecorded_route()],
    };
    for route in routes {
        let mut line = spread(obj(json!({"type": "api-request-route"})), &route);
        line.insert("sessionId".into(), p.clone().into());
        g.push(line);
    }
    // TS: the rows from the last root on; with no root, the last row.
    let root = written
        .iter()
        .rposition(|h| !truthy(h.parent()))
        .unwrap_or(written.len() - 1);
    if let Some(ended) = &source.ended_sessions {
        if written[root..]
            .iter()
            .any(|h| Key::of(h.e.get("sessionId")).is_some_and(|k| ended.contains(&k)))
        {
            g.push(obj(json!({"type": "ended-by-model", "sessionId": p})));
        }
    }

    let last = written.len() - 1;
    for (h, row) in written.iter().enumerate() {
        let original = &row.e;
        let mut parent = Value::Null;
        let mut b = row.parent().cloned();
        let mut seen: HashSet<String> = HashSet::new();
        while truthy(b.as_ref()) {
            let Some(target) = b
                .as_ref()
                .and_then(Value::as_str)
                .and_then(|b| by_uuid.get(b))
            else {
                break;
            };
            if !is(&target.e, "type", "progress") {
                parent = ids
                    .get(b.as_ref().and_then(Value::as_str).unwrap_or_default())
                    .map_or(Value::Null, |id| id.as_str().into());
                break;
            }
            if !seen.insert(target.uuid().to_string()) {
                parent = ids
                    .get(target.uuid())
                    .map_or(Value::Null, |id| id.as_str().into());
                break;
            }
            b = target.parent().cloned();
        }
        let timestamp = if h == last {
            Some(Value::from(now.as_str()))
        } else {
            original.get("timestamp").cloned()
        };
        let logical = match original.get("logicalParentUuid") {
            None => None,
            Some(Value::Null) => Some(Value::Null),
            Some(v) => Some(
                v.as_str()
                    .and_then(|v| ids.get(v))
                    .map_or(Value::Null, |id| id.as_str().into()),
            ),
        };
        // TS 0.3.358 `F4`: `{...qJe(row), ...nP, ...renamed refs, uuid,
        // parentUuid, logicalParentUuid, timestamp}`.
        let mut out = original.clone();
        if is(original, "type", "system") && is(original, "subtype", "model_refusal_fallback") {
            out.insert("neutralizedByFork".into(), true.into());
        }
        let mut out = not_inherited(out, &NOT_INHERITED);
        out.insert("sessionId".into(), p.clone().into());
        match request_session(original) {
            Some(v) => out.insert("requestSessionId".into(), v),
            None => out.shift_remove("requestSessionId"),
        };
        out.insert(
            "forkedFrom".into(),
            json!({"sessionId": session_id, "messageUuid": row.uuid()}),
        );
        let mut out = not_inherited(out, &NOT_INHERITED_AFTER);
        if let Some(attachment) = renamed_attachment(original, &ids) {
            out.insert("attachment".into(), attachment);
        }
        if let Some(meta) = renamed_compact_metadata(original, &written_ids) {
            out.insert("compactMetadata".into(), meta);
        }
        if let Some((key, value)) = renamed_voice_call(original, &ids) {
            out.insert(key.into(), value);
        }
        if let Some(source_id) = queued_field(original, "source_uuid").and_then(|id| ids.get(id)) {
            let source_id = Value::from(source_id.as_str());
            if is(original, "type", "attachment") {
                out.insert(
                    "attachment".into(),
                    assigned(original.get("attachment"), "source_uuid", source_id),
                );
            } else {
                // TS `$K`: `{...MK(row), source_uuid}` in a copy of `fold`.
                let command = assigned(
                    prop(original.get("fold"), "command"),
                    "source_uuid",
                    source_id,
                );
                out.insert(
                    "fold".into(),
                    assigned(original.get("fold"), "command", command),
                );
            }
        }
        out.insert("uuid".into(), ids[row.uuid()].clone().into());
        out.insert("parentUuid".into(), parent);
        match logical {
            Some(v) => out.insert("logicalParentUuid".into(), v),
            None => out.shift_remove("logicalParentUuid"),
        };
        match timestamp {
            Some(v) => out.insert("timestamp".into(), v),
            None => out.shift_remove("timestamp"),
        };
        g.push(out);
    }

    if !source.replacements.is_empty() {
        g.push(obj(json!({
            "type": "content-replacement",
            "sessionId": p,
            "replacements": source.replacements,
            "uuid": new_uuid(),
            "timestamp": now,
        })));
    }
    if let Some(atis) = &source.atis_latch {
        g.push(obj(
            json!({"type": "atis-latch", "sessionId": p, "atis": atis}),
        ));
    }
    if let Some(tools) = &source.tools_used {
        let mut line = obj(json!({"type": "tools-used", "sessionId": p, "tools": tools}));
        if let Some(stated) = &source.tools_stated {
            line.insert("stated".into(), json!(stated));
        }
        g.push(line);
    }
    if let Some(flow) = &source.data_flow {
        if let Some(codes) = &flow.incomplete {
            g.push(obj(
                json!({"type": "data-flow-incomplete", "v": 1, "sessionId": p, "codes": codes}),
            ));
        }
        g.push(obj(json!({"type": "data-flow-records", "v": 1, "sessionId": p, "records": flow.records, "snapshot": true})));
    }
    if source.data_flow.is_some() || source.derived_from.is_some() {
        let mut h = dedup_sessions(source.derived_from.clone().unwrap_or_default());
        let mut known: HashSet<Option<Key>> = h.iter().map(|e| Key::of(e.get("id"))).collect();
        for row in &source.transcript {
            let from = row
                .get("forkedFrom")
                .filter(|f| f.is_object())
                .and_then(|f| f.get("sessionId"));
            if is_name(from) && known.insert(Key::of(from)) {
                h.push(fork_source_session(
                    from.and_then(Value::as_str).unwrap_or_default(),
                ));
            }
        }
        h.push(fork_source_session(session_id));
        g.push(obj(
            json!({"type": "derived-from", "v": 1, "sessionId": p, "sessions": dedup_sessions(h)}),
        ));
    }
    if let Some(cwd) = &source.relocated_cwd {
        g.push(obj(
            json!({"type": "relocated", "sessionId": p, "relocatedCwd": cwd}),
        ));
    }
    // TS 0.3.358 `B4`: `{...row, sessionId, afterUuid}` with the new id.
    for mode in &source.memory_modes {
        let mut line = mode.clone();
        line.insert("sessionId".into(), p.clone().into());
        let after = mode.get("afterUuid");
        match after.and_then(Value::as_str).and_then(|id| ids.get(id)) {
            Some(id) => line.insert("afterUuid".into(), id.as_str().into()),
            None => match after {
                Some(v) => line.insert("afterUuid".into(), v.clone()),
                None => line.shift_remove("afterUuid"),
            },
        };
        g.push(line);
    }
    let fork_title = match title.map(js_trim).filter(|t| !t.is_empty()) {
        Some(title) => title.to_string(),
        None => format!(
            "{} (fork)",
            derive_title()
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| "Forked session".to_string())
        ),
    };
    g.push(obj(json!({
        "type": "custom-title",
        "sessionId": p,
        "customTitle": fork_title,
        "uuid": new_uuid(),
        "timestamp": now,
    })));
    Ok((p, g))
}

/// TS `sYe`'s title for a fork of a transcript file: the last custom title
/// of its last 64 KiB, else the `custom-title.json` title (`sidecar`) or
/// the head's, else an AI title, else the first prompt as shown.
pub(crate) fn derive_title_from_bytes(content: &[u8], sidecar: Option<String>) -> Option<String> {
    let len = content.len();
    let head = String::from_utf8_lossy(&content[..len.min(lite::LITE_READ_BUF_SIZE)]);
    let tail = String::from_utf8_lossy(&content[len.saturating_sub(lite::LITE_READ_BUF_SIZE)..]);
    let non_empty = |value: Option<String>| value.filter(|value| !value.is_empty());
    let custom = lite::last_entry_value(&tail, "custom-title")
        .or_else(|| sidecar.or_else(|| lite::last_entry_value(&head, "custom-title")));
    non_empty(custom)
        .or_else(|| non_empty(lite::last_entry_value(&tail, "ai-title")))
        .or_else(|| non_empty(lite::last_entry_value(&head, "ai-title")))
        .or_else(|| non_empty(Some(lite::first_prompt_from_head(&head, PromptMode::Shown))))
}

/// TS `iYe`: the last non-empty `customTitle`, else the last `aiTitle`,
/// else the first prompt as shown (TS `yK`).
pub(crate) fn derive_title_from_entries(raw: &[Entry]) -> Option<String> {
    let last = |key: &str| {
        raw.iter()
            .rev()
            .filter_map(|entry| entry.get(key).and_then(Value::as_str))
            .find(|value| !value.is_empty())
            .map(String::from)
    };
    last("customTitle")
        .or_else(|| last("aiTitle"))
        .or_else(|| Some(first_prompt_in_entries(raw, PromptMode::Shown)))
        .filter(|title| !title.is_empty())
}
