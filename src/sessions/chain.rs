//! The TS 0.3.352 transcript readers behind `getSessionMessages` (TS `F2`,
//! `P2`, `U2`, `L2`) and `getSubagentMessages` (TS `BY`, `aD`): line
//! parsing with delivery bookkeeping, the conversation chain (TS `Rc`) with
//! compact-boundary relinking and orphaned parallel tool results (TS `Uv`),
//! trailing rows past the leaf, host rows, queued commands, and the
//! message shape (TS `lE`). Files over 5 MiB are read from their last
//! compact boundary (TS `$Ve`, `DK`).
//!
//! Rows live in one arena (`Vec<Entry>`); a JS object is an index, so a
//! TS identity check (`===` on rows) compares indices, and a TS spread
//! copy is a new row.

use crate::sessions::js::{
    self, is_object_like, is_plain_object, le, locale_compare, lt, prop, strict_eq, Key,
};
use crate::sessions::prompt::js_trim;
use crate::sessions::SessionMessage;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub(crate) use crate::sessions::js::truthy;

pub(crate) type Entry = Map<String, Value>;

/// Upstream paging: `limit > 0` -> `[offset:offset+limit]`, else `[offset:]`.
pub(crate) fn page<T>(items: Vec<T>, limit: Option<usize>, offset: usize) -> Vec<T> {
    let iter = items.into_iter().skip(offset);
    match limit.filter(|limit| *limit > 0) {
        Some(limit) => iter.take(limit).collect(),
        None => iter.collect(),
    }
}

/// TS `includeCommandRows` (read by `getSessionMessages`, not declared in
/// `sdk.d.ts`): which `local_command` system rows come back, with their
/// command source and outcome (`local_command_source`, `local_command_run`,
/// `local_command_outcome`, `submit_uuid` in [`SessionMessage::extra`]).
/// TS `false` (or `0`, `""`) has no variant: TS rejects with a `TypeError`
/// as soon as a row is not otherwise returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum IncludeCommandRows {
    /// TS `null`: no command rows are added, but command rows past the
    /// conversation's leaf are kept as trailing rows (returned with
    /// `include_system_messages`).
    TrailingOnly,
    /// `true` (any truthy value but `"all"`): the output rows of a slash
    /// command, when they record no run or outcome.
    True,
    /// `"all"`: every command row after a slash command, and submitted
    /// command rows.
    All,
}

/// Options of the local and store message readers.
#[derive(Debug, Clone, Default)]
pub(crate) struct MessageOptions {
    pub limit: Option<usize>,
    pub offset: usize,
    pub include_system_messages: bool,
    pub include_fired_prompts: bool,
    pub include_command_rows: Option<IncludeCommandRows>,
}

/// A JS exception the TS reader would throw (its promise rejects).
pub(crate) type Thrown = String;

fn type_error(message: &str) -> Thrown {
    format!("TypeError: {message}")
}

// ---------------------------------------------------------------------------
// Row field access
// ---------------------------------------------------------------------------

fn s<'a>(row: &'a Entry, key: &str) -> Option<&'a str> {
    row.get(key).and_then(Value::as_str)
}

fn is(row: &Entry, key: &str, value: &str) -> bool {
    s(row, key) == Some(value)
}

fn is_true(row: &Entry, key: &str) -> bool {
    row.get(key) == Some(&Value::Bool(true))
}

fn t(row: &Entry, key: &str) -> bool {
    truthy(row.get(key))
}

fn uuid(row: &Entry) -> &str {
    s(row, "uuid").unwrap_or_default()
}

/// `{...row, parentUuid: parent}` (an `undefined` parent drops the key).
fn with_parent(row: &Entry, parent: Option<Value>) -> Entry {
    let mut copy = row.clone();
    match parent {
        Some(parent) => {
            copy.insert("parentUuid".to_string(), parent);
        }
        None => {
            copy.shift_remove("parentUuid");
        }
    }
    copy
}

/// TS `iE`: an assistant row's `message.id` string.
fn message_id(row: &Entry) -> Option<&str> {
    if !is(row, "type", "assistant") {
        return None;
    }
    let message = row.get("message").filter(|m| is_object_like(Some(m)))?;
    prop(Some(message), "id")?.as_str()
}

/// TS `Mv`: a user row with a parent and a `tool_result` block.
fn is_tool_result_row(row: &Entry) -> bool {
    is(row, "type", "user")
        && t(row, "parentUuid")
        && prop(row.get("message"), "content")
            .and_then(Value::as_array)
            .is_some_and(|content| {
                content.iter().any(|block| {
                    is_object_like(Some(block))
                        && prop(Some(block), "type") == Some(&"tool_result".into())
                })
            })
}

/// TS `ra`: the string `field` of every `kind` block in `message.content`.
fn block_ids(row: &Entry, kind: &str, field: &str) -> Vec<String> {
    let Some(content) = prop(row.get("message"), "content").and_then(Value::as_array) else {
        return Vec::new();
    };
    content
        .iter()
        .filter(|block| prop(Some(block), "type").and_then(Value::as_str) == Some(kind))
        .filter_map(|block| {
            prop(Some(block), field)
                .and_then(Value::as_str)
                .map(String::from)
        })
        .collect()
}

/// TS `uc`: the uuids a compact boundary preserves (a segment counts its
/// two ends, present or not).
fn preserved_count(row: &Entry) -> usize {
    let meta = row
        .get("compactMetadata")
        .filter(|m| is_object_like(Some(m)));
    let messages = prop(meta, "preservedMessages")
        .filter(|m| is_object_like(Some(m)))
        .and_then(|m| prop(Some(m), "uuids"))
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    let segment = usize::from(is_object_like(prop(meta, "preservedSegment"))) * 2;
    messages + segment
}

/// TS `KK`: a compact boundary that preserves nothing.
fn is_plain_boundary(row: &Entry) -> bool {
    is(row, "type", "system") && is(row, "subtype", "compact_boundary") && preserved_count(row) == 0
}

fn is_boundary(row: &Entry) -> bool {
    is(row, "type", "system") && is(row, "subtype", "compact_boundary")
}

/// TS `N2`: a queued-command attachment row.
fn is_queued_command(row: &Entry) -> bool {
    is(row, "type", "attachment")
        && prop(row.get("attachment"), "type") == Some(&Value::from("queued_command"))
}

/// TS `M2`.
fn is_local_command(row: &Entry) -> bool {
    is(row, "type", "system") && is(row, "subtype", "local_command")
}

/// TS `Ec`: an assistant row a host hid tool calls in, or one it ran.
fn is_host_assistant(row: &Entry) -> bool {
    is(row, "type", "assistant")
        && (matches!(row.get("hostHiddenToolUseIds"), Some(Value::Array(_)))
            || row.get("ranByToolUseId").is_some_and(Value::is_string))
}

/// TS `ri`.
fn is_block(block: Option<&Value>, kind: &str) -> bool {
    is_plain_object(block) && prop(block, "type").and_then(Value::as_str) == Some(kind)
}

// ---------------------------------------------------------------------------
// The relinked uuid map (a JS `Map` iterated in insertion order)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
struct Relinked {
    order: Vec<Option<String>>,
    rows: HashMap<String, (usize, usize)>,
}

impl Relinked {
    fn get(&self, key: &str) -> Option<usize> {
        self.rows.get(key).map(|slot| slot.1)
    }

    /// `map.get(value)`: only a string can name a row.
    fn get_value(&self, key: Option<&Value>) -> Option<usize> {
        key.and_then(Value::as_str).and_then(|key| self.get(key))
    }

    fn set(&mut self, key: &str, row: usize) {
        match self.rows.get_mut(key) {
            Some(slot) => slot.1 = row,
            None => {
                self.rows.insert(key.to_string(), (self.order.len(), row));
                self.order.push(Some(key.to_string()));
            }
        }
    }

    fn delete(&mut self, key: &str) {
        if let Some((position, _)) = self.rows.remove(key) {
            self.order[position] = None;
        }
    }

    fn slots(&self) -> usize {
        self.order.len()
    }

    /// The live row at an insertion slot (JS iteration sees later `set`s).
    fn at(&self, slot: usize) -> Option<usize> {
        self.order[slot].as_ref().map(|key| self.rows[key].1)
    }

    fn values(&self) -> Vec<usize> {
        (0..self.slots()).filter_map(|slot| self.at(slot)).collect()
    }

    fn keys(&self) -> impl Iterator<Item = &str> {
        self.order.iter().flatten().map(String::as_str)
    }
}

/// An insertion-ordered JS `Set` of uuids.
#[derive(Debug, Clone, Default)]
struct OrderedSet(Vec<String>);

impl OrderedSet {
    fn add(&mut self, value: &str) {
        if !self.0.iter().any(|v| v == value) {
            self.0.push(value.to_string());
        }
    }

    fn delete(&mut self, value: &str) {
        self.0.retain(|v| v != value);
    }
}

// ---------------------------------------------------------------------------
// TS `Rc`: the conversation chain
// ---------------------------------------------------------------------------

struct Found {
    leaf: usize,
    relinked: Relinked,
    /// The tip whose walk found the leaf (TS `found.terminal`).
    terminal: Option<usize>,
}

/// TS `cc`: a tool result written after a compact boundary but timestamped
/// before it hangs off the row before it.
fn relink_late_results(rows: &mut Vec<Entry>, map: &mut Relinked) {
    let mut boundary_time = Value::from("");
    let mut previous: Option<usize> = None;
    for slot in 0..map.slots() {
        let Some(r) = map.at(slot) else { continue };
        let row = &rows[r];
        if is_plain_boundary(row) {
            boundary_time = row
                .get("timestamp")
                .filter(|v| !v.is_null())
                .cloned()
                .unwrap_or_else(|| "".into());
        } else if let Some(prev) = previous {
            if t(row, "parentUuid")
                && strict_eq(row.get("sourceToolAssistantUUID"), row.get("parentUuid"))
                && t(row, "timestamp")
                && le(row.get("timestamp"), Some(&boundary_time))
            {
                let copy = with_parent(row, Some(Value::from(uuid(&rows[prev]))));
                let key = uuid(row).to_string();
                rows.push(copy);
                map.set(&key, rows.len() - 1);
            }
        }
        previous = Some(r);
    }
}

/// TS `oE`: hang row `child` off `parent`.
fn relink(
    rows: &mut Vec<Entry>,
    map: &mut Relinked,
    children: &mut HashMap<Key, OrderedSet>,
    child: Option<&Value>,
    parent: Option<&Value>,
) {
    let Some(child) = child.and_then(Value::as_str) else {
        return;
    };
    let Some(row) = map.get(child) else { return };
    if let Some(set) = Key::of(rows[row].get("parentUuid")).and_then(|key| children.get_mut(&key)) {
        set.delete(child);
    }
    if let Some(set) = Key::of(parent).and_then(|key| children.get_mut(&key)) {
        set.add(child);
    }
    let copy = with_parent(&rows[row], parent.cloned());
    rows.push(copy);
    map.set(child, rows.len() - 1);
}

/// TS `Rc`: the chain (root first) ending at the latest conversation leaf,
/// with compact boundaries' preserved messages relinked and orphaned
/// parallel tool calls and results put back. `found` is `None` when there
/// is no leaf.
fn build_chain(
    rows: &mut Vec<Entry>,
    list: &[usize],
) -> Result<(Vec<usize>, Option<Found>), Thrown> {
    let mut map = Relinked::default();
    for &i in list {
        let key = uuid(&rows[i]).to_string();
        map.set(&key, i);
    }
    relink_late_results(rows, &mut map);

    let mut children: HashMap<Key, OrderedSet> = HashMap::new();
    let mut anchors = 0;
    for c in map.values() {
        let row = &rows[c];
        let meta = row.get("compactMetadata");
        let preserved = [
            prop(meta, "preservedMessages"),
            prop(meta, "preservedSegment"),
        ]
        .into_iter()
        .find(|v| truthy(*v))
        .flatten();
        if is_boundary(row) && truthy(preserved) {
            anchors += 1;
            if let Some(key) = Key::of(prop(preserved, "anchorUuid")) {
                children.insert(key, OrderedSet::default());
            }
        }
    }
    if anchors > 0 {
        for c in map.values() {
            if let Some(set) =
                Key::of(rows[c].get("parentUuid")).and_then(|key| children.get_mut(&key))
            {
                set.add(uuid(&rows[c]));
            }
        }
    }
    for slot in 0..map.slots() {
        let Some(c) = map.at(slot) else { continue };
        if !is_boundary(&rows[c]) {
            continue;
        }
        let meta = rows[c].get("compactMetadata").cloned();
        let messages = prop(meta.as_ref(), "preservedMessages").cloned();
        let segment = prop(meta.as_ref(), "preservedSegment").cloned();
        if truthy(messages.as_ref()) {
            let uuids: Vec<String> = match prop(messages.as_ref(), "uuids") {
                None => {
                    return Err(type_error(
                        "Cannot read properties of undefined (reading '0')",
                    ))
                }
                Some(Value::Null) => {
                    return Err(type_error("Cannot read properties of null (reading '0')"))
                }
                Some(Value::Array(list)) => {
                    let all = list
                        .iter()
                        .map(|p| {
                            p.as_str()
                                .filter(|p| map.get(p).is_some())
                                .map(String::from)
                        })
                        .collect::<Option<Vec<_>>>();
                    match all {
                        Some(all) if !all.is_empty() => all,
                        _ => continue,
                    }
                }
                Some(Value::String(text)) if text.is_empty() => continue,
                Some(Value::Object(object)) if !object.contains_key("0") => continue,
                Some(Value::String(_) | Value::Object(_)) => {
                    return Err(type_error("A.uuids.some is not a function"))
                }
                Some(_) => continue,
            };
            let anchor = prop(messages.as_ref(), "anchorUuid").cloned();
            let mut parent = anchor.clone();
            for p in &uuids {
                let child = Value::from(p.as_str());
                relink(rows, &mut map, &mut children, Some(&child), parent.as_ref());
                parent = Some(child);
            }
            let rest = Key::of(anchor.as_ref())
                .and_then(|key| children.get(&key))
                .map(|set| set.0.clone())
                .unwrap_or_default();
            for p in rest {
                if p != uuids[0] {
                    relink(
                        rows,
                        &mut map,
                        &mut children,
                        Some(&Value::from(p)),
                        parent.as_ref(),
                    );
                }
            }
        } else if truthy(segment.as_ref()) {
            let segment = segment.as_ref();
            relink(
                rows,
                &mut map,
                &mut children,
                prop(segment, "headUuid"),
                prop(segment, "anchorUuid"),
            );
            let rest = Key::of(prop(segment, "anchorUuid"))
                .and_then(|key| children.get(&key))
                .map(|set| set.0.clone())
                .unwrap_or_default();
            for k in rest {
                let k = Value::from(k);
                if !strict_eq(Some(&k), prop(segment, "headUuid")) {
                    relink(
                        rows,
                        &mut map,
                        &mut children,
                        Some(&k),
                        prop(segment, "tailUuid"),
                    );
                }
            }
        }
    }

    // Positions: a row hidden behind its parent takes the parent's.
    let mut position: HashMap<String, i64> = HashMap::new();
    let mut hidden: HashSet<String> = HashSet::new();
    let mut latest = Value::from("");
    let mut latest_id: Option<String> = None;
    for (c, &a) in list.iter().enumerate() {
        let row = &rows[a];
        let parent = row.get("parentUuid");
        // `parentUuid ?? ""`
        let parent_key: Option<&str> = match parent {
            None | Some(Value::Null) => Some(""),
            Some(Value::String(text)) => Some(text),
            Some(_) => None,
        };
        let parent_time = parent_key
            .and_then(|key| map.get(key))
            .and_then(|p| rows[p].get("timestamp"))
            .filter(|v| !v.is_null())
            .cloned()
            .unwrap_or_else(|| "".into());
        let result = is_tool_result_row(row);
        let late = result && lt(Some(&parent_time), Some(&latest)) && map.get(uuid(row)) == Some(a);
        let side = is(row, "type", "attachment")
            || is(row, "subtype", "turn_duration")
            || is(row, "subtype", "subagent_file_changes")
            || (is(row, "rowSource", "harness") && row.get("promptSource").is_none());
        let key = uuid(row).to_string();
        if late
            || (side
                && parent
                    .and_then(Value::as_str)
                    .is_some_and(|p| hidden.contains(p)))
        {
            let inherited = parent_key
                .and_then(|p| position.get(p))
                .copied()
                .unwrap_or(-1);
            hidden.insert(key.clone());
            position.insert(key, inherited);
            continue;
        }
        position.insert(key, c as i64);
        let id = message_id(row).map(String::from);
        let turn = if is(row, "type", "assistant") {
            is(row, "madeBy", "model") && id != latest_id
        } else {
            is(row, "type", "user")
                && !result
                && !side
                && (!t(row, "isMeta") || row.get("wakeupText").is_some())
        };
        let timestamp = row.get("timestamp");
        if turn
            && !t(row, "isSidechain")
            && !t(row, "teamName")
            && truthy(timestamp)
            && lt(Some(&latest), timestamp)
        {
            latest = timestamp.cloned().unwrap_or(Value::Null);
            latest_id = id;
        }
    }
    let pos = |row: &Entry| position.get(uuid(row)).copied().unwrap_or(-1);

    let values = map.values();
    let parents: HashSet<&str> = values
        .iter()
        .filter_map(|&c| {
            rows[c]
                .get("parentUuid")
                .filter(|p| truthy(Some(p)))
                .and_then(Value::as_str)
        })
        .collect();
    let terminals: Vec<usize> = values
        .iter()
        .copied()
        .filter(|&c| !parents.contains(uuid(&rows[c])))
        .collect();
    let on_main = |row: &Entry| {
        !t(row, "isSidechain")
            && !t(row, "teamName")
            && !is(row, "type", "progress")
            && !(is(row, "type", "attachment")
                && prop(row.get("attachment"), "type") == Some(&Value::from("fork_briefing")))
    };
    let main_parents: HashSet<&str> = values
        .iter()
        .filter(|&&c| t(&rows[c], "parentUuid") && on_main(&rows[c]))
        .filter_map(|&c| s(&rows[c], "parentUuid"))
        .collect();
    let mut tips: Vec<usize> = values
        .iter()
        .copied()
        .filter(|&c| on_main(&rows[c]) && !main_parents.contains(uuid(&rows[c])))
        .collect();
    tips.sort_by_key(|&c| std::cmp::Reverse(pos(&rows[c])));

    let mut visited: HashSet<String> = HashSet::new();
    let mut leaf: Option<usize> = None;
    let mut terminal: Option<usize> = None;
    for &tip in &tips {
        let mut path = Vec::new();
        let mut walk: HashSet<String> = HashSet::new();
        let mut k = Some(tip);
        while let Some(row) = k {
            let key = uuid(&rows[row]);
            if visited.contains(key) || walk.contains(key) {
                break;
            }
            if is(&rows[row], "type", "user") || is(&rows[row], "type", "assistant") {
                leaf = Some(row);
                terminal = Some(tip);
                break;
            }
            walk.insert(key.to_string());
            path.push(key.to_string());
            k = parent_row(&map, &rows[row]);
        }
        if leaf.is_some() {
            break;
        }
        visited.extend(path);
    }
    let leaf = match leaf {
        Some(leaf) => leaf,
        None => {
            let mut candidates = Vec::new();
            for &terminal in &terminals {
                let mut seen: HashSet<&str> = HashSet::new();
                let mut p = Some(terminal);
                while let Some(row) = p {
                    if !seen.insert(uuid(&rows[row])) {
                        break;
                    }
                    if is(&rows[row], "type", "user") || is(&rows[row], "type", "assistant") {
                        candidates.push(row);
                        break;
                    }
                    p = parent_row(&map, &rows[row]);
                }
            }
            if candidates.is_empty() {
                return Ok((Vec::new(), None));
            }
            let main: Vec<usize> = candidates
                .iter()
                .copied()
                .filter(|&c| {
                    !t(&rows[c], "isSidechain")
                        && !t(&rows[c], "teamName")
                        && !t(&rows[c], "isMeta")
                })
                .collect();
            let pick = |list: &[usize]| {
                list.iter().copied().reduce(|best, c| {
                    if pos(&rows[c]) > pos(&rows[best]) {
                        c
                    } else {
                        best
                    }
                })
            };
            pick(if main.is_empty() { &candidates } else { &main })
                .expect("candidates is not empty")
        }
    };

    let mut chain = Vec::new();
    let mut on_chain: HashSet<String> = HashSet::new();
    let mut r = map.get(uuid(&rows[leaf]));
    while let Some(row) = r {
        if !on_chain.insert(uuid(&rows[row]).to_string()) {
            break;
        }
        chain.push(row);
        r = parent_row(&map, &rows[row]);
    }
    chain.reverse();
    let chain = recover_orphans(rows, &map, chain, &mut on_chain);
    Ok((
        chain,
        Some(Found {
            leaf,
            relinked: map,
            terminal,
        }),
    ))
}

/// TS `s = new Map(rows by uuid); cc(s)` read back per row: the
/// `parentUuid` the relinked map holds for each row's uuid (`None`:
/// undefined).
pub(crate) fn relinked_parents(rows: &[Entry]) -> Vec<Option<Value>> {
    let mut rows = rows.to_vec();
    let mut map = Relinked::default();
    for (i, row) in rows.iter().enumerate() {
        map.set(uuid(row), i);
    }
    let count = rows.len();
    relink_late_results(&mut rows, &mut map);
    (0..count)
        .map(|i| {
            let r = map.get(uuid(&rows[i])).unwrap_or(i);
            rows[r].get("parentUuid").cloned()
        })
        .collect()
}

/// TS `Rc(rows, {found})`: the chain's rows and `found.terminal`.
pub(crate) fn conversation(rows: Vec<Entry>) -> Result<(Vec<Entry>, Option<Entry>), Thrown> {
    let mut rows = rows;
    let list: Vec<usize> = (0..rows.len()).collect();
    let (chain, found) = build_chain(&mut rows, &list)?;
    let terminal = found
        .and_then(|found| found.terminal)
        .map(|t| rows[t].clone());
    Ok((
        chain.into_iter().map(|i| rows[i].clone()).collect(),
        terminal,
    ))
}

/// `row.parentUuid ? map.get(row.parentUuid) : undefined`.
fn parent_row(map: &Relinked, row: &Entry) -> Option<usize> {
    if t(row, "parentUuid") {
        map.get_value(row.get("parentUuid"))
    } else {
        None
    }
}

/// TS `Uv`: puts back the parallel tool calls of one response, and their
/// results, that a `parentUuid` walk leaves off the chain, right after the
/// chain's copy of that response. A response is keyed by its message id
/// and the number of plain compact boundaries before it (TS `jK`).
fn recover_orphans(
    rows: &[Entry],
    map: &Relinked,
    chain: Vec<usize>,
    on_chain: &mut HashSet<String>,
) -> Vec<usize> {
    let assistants: Vec<usize> = chain
        .iter()
        .copied()
        .filter(|&c| is(&rows[c], "type", "assistant"))
        .collect();
    if assistants.is_empty() {
        return chain;
    }
    let mut generation: HashMap<&str, usize> = HashMap::new();
    let mut boundaries = 0;
    for c in map.values() {
        if is_plain_boundary(&rows[c]) {
            boundaries += 1;
        }
        if boundaries > 0 {
            generation.insert(uuid(&rows[c]), boundaries);
        }
    }
    let scoped = |row: &Entry, id: &str| {
        format!("{}\n{id}", generation.get(uuid(row)).copied().unwrap_or(0))
    };
    let response = |row: &Entry| {
        message_id(row)
            .filter(|id| !id.is_empty())
            .map(|id| scoped(row, id))
    };

    let mut anchor: HashMap<String, usize> = HashMap::new();
    for &c in &assistants {
        if let Some(key) = response(&rows[c]) {
            anchor.insert(key, c);
        }
    }
    let mut siblings: HashMap<String, Vec<usize>> = HashMap::new();
    let mut results_of: HashMap<Key, Vec<usize>> = HashMap::new();
    let mut call_owner: HashMap<String, Option<usize>> = HashMap::new();
    let mut results = Vec::new();
    for c in map.values() {
        let row = &rows[c];
        if let Some(key) = response(row) {
            siblings.entry(key.clone()).or_default().push(c);
            for call in block_ids(row, "tool_use", "id") {
                let call = scoped(row, &call);
                let owner = call_owner.get(&call).copied();
                let keep = match owner {
                    None => true,
                    Some(None) => false,
                    Some(Some(owner)) => response(&rows[owner]).as_deref() == Some(key.as_str()),
                };
                call_owner.insert(call, keep.then_some(c));
            }
        } else if is_tool_result_row(row) {
            results.push(c);
        }
    }
    let mut linked: HashSet<String> = HashSet::new();
    let mut link = |parent: Option<&Value>, result: usize| {
        if !linked.insert(format!(
            "{}\n{}",
            js::to_string(parent),
            uuid(&rows[result])
        )) {
            return;
        }
        if let Some(key) = Key::of(parent) {
            results_of.entry(key).or_default().push(result);
        }
    };
    let same_writer = |a: &Entry, b: &Entry| {
        let side = |row: &Entry| match row.get("isSidechain") {
            None | Some(Value::Null) => Some(Value::Bool(false)),
            other => other.cloned(),
        };
        strict_eq(side(a).as_ref(), side(b).as_ref())
            && strict_eq(a.get("agentId"), b.get("agentId"))
    };
    for &c in &results {
        let row = &rows[c];
        link(row.get("parentUuid"), c);
        let source = row
            .get("sourceToolAssistantUUID")
            .and_then(Value::as_str)
            .filter(|source| !strict_eq(Some(&Value::from(*source)), row.get("parentUuid")))
            .and_then(|source| map.get(source));
        if let Some(source) = source.filter(|&source| same_writer(row, &rows[source])) {
            link(Some(&Value::from(uuid(&rows[source]))), c);
        }
        for call in block_ids(row, "tool_result", "tool_use_id") {
            if let Some(Some(owner)) = call_owner.get(&scoped(row, &call)) {
                if same_writer(row, &rows[*owner]) {
                    link(Some(&Value::from(uuid(&rows[*owner]))), c);
                }
            }
        }
    }
    let answered: HashSet<String> = chain
        .iter()
        .flat_map(|&c| block_ids(&rows[c], "tool_result", "tool_use_id"))
        .collect();
    let mut file_position: Option<HashMap<&str, usize>> = None;
    let mut done: HashSet<String> = HashSet::new();
    let mut inserts: HashMap<String, Vec<usize>> = HashMap::new();
    let mut inserted = 0;
    for &c in &assistants {
        let Some(key) = response(&rows[c]) else {
            continue;
        };
        if !done.insert(key.clone()) {
            continue;
        }
        let group = siblings.get(&key).cloned().unwrap_or_else(|| vec![c]);
        let members: HashSet<&str> = group.iter().map(|&m| uuid(&rows[m])).collect();
        let mut calls: Vec<usize> = group
            .iter()
            .copied()
            .filter(|&m| !on_chain.contains(uuid(&rows[m])))
            .collect();
        let mut found = Vec::new();
        let mut strays = Vec::new();
        let mut taken: HashSet<&str> = HashSet::new();
        for &m in &group {
            for &r in results_of
                .get(&Key::str(uuid(&rows[m])))
                .map(Vec::as_slice)
                .unwrap_or_default()
            {
                let id = uuid(&rows[r]);
                if on_chain.contains(id) || !taken.insert(id) {
                    continue;
                }
                if s(&rows[r], "parentUuid").is_some_and(|p| members.contains(p)) {
                    found.push(r);
                } else {
                    strays.push(r);
                }
            }
        }
        if !strays.is_empty() {
            let mut answers = answered.clone();
            for &r in &found {
                answers.extend(block_ids(&rows[r], "tool_result", "tool_use_id"));
            }
            let positions = file_position
                .get_or_insert_with(|| map.keys().enumerate().map(|(i, k)| (k, i)).collect());
            let at = |row: &Entry| positions.get(uuid(row)).copied().unwrap_or(usize::MAX);
            strays.sort_by_key(|&r| at(&rows[r]));
            for r in strays {
                let ids = block_ids(&rows[r], "tool_result", "tool_use_id");
                let opens = ids.iter().any(|id| {
                    !answers.contains(id)
                        && call_owner
                            .get(&scoped(&rows[r], id))
                            .copied()
                            .flatten()
                            .is_some_and(|owner| members.contains(uuid(&rows[owner])))
                });
                if !opens {
                    continue;
                }
                answers.extend(ids);
                found.push(r);
            }
        }
        if calls.is_empty() && found.is_empty() {
            continue;
        }
        let time = |row: &Entry| s(row, "timestamp").unwrap_or_default().to_string();
        calls.sort_by(|a, b| locale_compare(&time(&rows[*a]), &time(&rows[*b])));
        found.sort_by(|a, b| locale_compare(&time(&rows[*a]), &time(&rows[*b])));
        let recovered: Vec<usize> = calls.into_iter().chain(found).collect();
        for &r in &recovered {
            on_chain.insert(uuid(&rows[r]).to_string());
        }
        inserted += recovered.len();
        inserts.insert(uuid(&rows[anchor[&key]]).to_string(), recovered);
    }
    if inserted == 0 {
        return chain;
    }
    let mut out = Vec::with_capacity(chain.len() + inserted);
    for c in chain {
        out.push(c);
        if let Some(recovered) = inserts.get(uuid(&rows[c])) {
            out.extend(recovered.iter().copied());
        }
    }
    out
}

// ---------------------------------------------------------------------------
// TS `LVe`, `GS`, `jS`: trailing rows, host rows, hosted runs
// ---------------------------------------------------------------------------

/// TS `LVe`: rows past the leaf that hang off it (queued commands, and
/// command rows when `keep` says so), depth first in timestamp order.
fn trailing_rows(
    rows: &[Entry],
    list: &[usize],
    found: &Found,
    chain: &[usize],
    keep: impl Fn(&Entry) -> bool,
) -> Vec<usize> {
    let map = &found.relinked;
    let mut children: HashMap<&str, Vec<usize>> = HashMap::new();
    for &f in list {
        let row = &rows[f];
        if is(row, "type", "user") || is(row, "type", "assistant") {
            continue;
        }
        let own = row.get("parentUuid");
        let relinked = map.get(uuid(row)).and_then(|r| rows[r].get("parentUuid"));
        let mut parents = vec![own];
        if !(Key::of(own).is_some() && Key::of(own) == Key::of(relinked)) {
            parents.push(relinked);
        }
        for parent in parents {
            if truthy(parent) {
                if let Some(parent) = parent.and_then(Value::as_str) {
                    children.entry(parent).or_default().push(f);
                }
            }
        }
    }
    let mut seen: HashSet<String> = chain.iter().map(|&c| uuid(&rows[c]).to_string()).collect();
    let by_uuid: HashMap<&str, usize> = list.iter().map(|&f| (uuid(&rows[f]), f)).collect();
    let mut abandoned: HashSet<&str> = HashSet::new();
    for &f in list {
        let row = &rows[f];
        if (is(row, "type", "user") || is(row, "type", "assistant"))
            && !t(row, "isSidechain")
            && !t(row, "teamName")
            && !seen.contains(uuid(row))
        {
            let mut g = if t(row, "parentUuid") {
                s(row, "parentUuid").and_then(|p| by_uuid.get(p).copied())
            } else {
                None
            };
            while let Some(r) = g {
                let id = uuid(&rows[r]);
                if seen.contains(id) || abandoned.contains(id) {
                    break;
                }
                abandoned.insert(id);
                g = if t(&rows[r], "parentUuid") {
                    s(&rows[r], "parentUuid").and_then(|p| by_uuid.get(p).copied())
                } else {
                    None
                };
            }
        }
    }
    let by_time = |a: &usize, b: &usize| {
        let time = |row: &Entry| {
            row.get("timestamp")
                .filter(|v| !v.is_null())
                .cloned()
                .unwrap_or_else(|| "".into())
        };
        let (x, y) = (time(&rows[*a]), time(&rows[*b]));
        if lt(Some(&x), Some(&y)) {
            std::cmp::Ordering::Less
        } else if lt(Some(&y), Some(&x)) {
            std::cmp::Ordering::Greater
        } else {
            std::cmp::Ordering::Equal
        }
    };
    let mut out = Vec::new();
    let mut stack = vec![found.leaf];
    while let Some(f) = stack.pop() {
        if f != found.leaf {
            if seen.contains(uuid(&rows[f])) {
                continue;
            }
            seen.insert(uuid(&rows[f]).to_string());
            if (is_queued_command(&rows[f]) || keep(&rows[f]))
                && !abandoned.contains(uuid(&rows[f]))
            {
                out.push(f);
            }
        }
        let mut kids = children.get(uuid(&rows[f])).cloned().unwrap_or_default();
        if kids.len() > 1 {
            js::v8_sort_by(&mut kids, by_time);
        }
        for &k in kids.iter().rev() {
            if !seen.contains(uuid(&rows[k])) {
                stack.push(k);
            }
        }
    }
    out
}

/// TS `GS`: after each assistant row that hid tool calls a host ran, the
/// host's rows for those calls (a virtual call, and its result).
fn add_host_rows(
    rows: &mut Vec<Entry>,
    chain: Vec<usize>,
    list: &[usize],
    host_rows: &[Entry],
) -> Vec<usize> {
    if host_rows.is_empty() {
        return chain;
    }
    let mut known: HashSet<String> = list.iter().map(|&i| uuid(&rows[i]).to_string()).collect();
    let mut withheld: HashSet<Key> = HashSet::new();
    let mut result_of: HashMap<Key, &Entry> = HashMap::new();
    let mut calls_of: HashMap<Key, Vec<&Entry>> = HashMap::new();
    for host in host_rows {
        if is_true(host, "withheld") {
            withheld.extend(Key::of(host.get("ranByToolUseId")));
            continue;
        }
        let Some(row_uuid) = s(host, "rowUuid") else {
            continue;
        };
        if known.contains(row_uuid) {
            continue;
        }
        let block = host.get("block");
        if is_block(block, "tool_result") {
            if let Some(key) = Key::of(prop(block, "tool_use_id")) {
                result_of.insert(key, host);
            }
        } else if is_block(block, "tool_use") {
            known.insert(row_uuid.to_string());
            if let Some(key) = Key::of(host.get("ranByToolUseId")) {
                calls_of.entry(key).or_default().push(host);
            }
        }
    }
    let mut out = Vec::new();
    for a in chain {
        out.push(a);
        let hidden: Vec<Value> = match rows[a].get("hostHiddenToolUseIds") {
            Some(Value::Array(ids)) if !is_true(&rows[a], "isVirtual") => ids.clone(),
            _ => Vec::new(),
        };
        let session = rows[a].get("sessionId").cloned();
        let virtual_row = |host: &Entry, role: &str| {
            let mut row = Entry::new();
            row.insert("type".into(), role.into());
            row.insert(
                "uuid".into(),
                host.get("rowUuid").cloned().unwrap_or(Value::Null),
            );
            row.insert("parentUuid".into(), Value::Null);
            if let Some(session) = &session {
                row.insert("sessionId".into(), session.clone());
            }
            if let Some(time) = host.get("timestamp").filter(|v| v.is_string()) {
                row.insert("timestamp".into(), time.clone());
            }
            row.insert("isVirtual".into(), true.into());
            if let Some(ran) = host.get("ranByToolUseId") {
                row.insert("ranByToolUseId".into(), ran.clone());
            }
            let block = host.get("block").cloned().unwrap_or(Value::Null);
            row.insert(
                "message".into(),
                serde_json::json!({"role": role, "content": [block]}),
            );
            row
        };
        for id in &hidden {
            let key = Key::of(Some(id));
            let calls = match &key {
                Some(key) if !withheld.contains(key) => {
                    calls_of.get(key).cloned().unwrap_or_default()
                }
                _ => Vec::new(),
            };
            if let Some(key) = &key {
                calls_of.remove(key);
            }
            for call in calls {
                rows.push(virtual_row(call, "assistant"));
                out.push(rows.len() - 1);
                let result = Key::of(prop(call.get("block"), "id"))
                    .and_then(|key| result_of.get(&key).copied());
                if let Some(result) = result {
                    rows.push(virtual_row(result, "user"));
                    out.push(rows.len() - 1);
                }
            }
        }
    }
    out
}

/// TS `jS`: after a hosted assistant row, the off-chain virtual rows that
/// continue it.
fn add_hosted_runs(rows: &[Entry], chain: Vec<usize>, list: &[usize]) -> Vec<usize> {
    if !chain.iter().any(|&c| is_host_assistant(&rows[c])) {
        return chain;
    }
    let mut seen: HashSet<String> = chain.iter().map(|&c| uuid(&rows[c]).to_string()).collect();
    let parents: HashSet<&str> = chain
        .iter()
        .filter_map(|&c| s(&rows[c], "parentUuid"))
        .collect();
    let mut child_of: HashMap<Key, usize> = HashMap::new();
    for &i in list {
        if !seen.contains(uuid(&rows[i])) {
            if let Some(key) = Key::of(rows[i].get("parentUuid")) {
                child_of.insert(key, i);
            }
        }
    }
    let next = |row: usize| child_of.get(&Key::str(uuid(&rows[row]))).copied();
    let mut out: Vec<usize> = Vec::new();
    for i in chain {
        out.push(i);
        let mut a = next(i);
        if is_true(&rows[i], "isVirtual") || a.is_none() {
            continue;
        }
        let first = a.expect("checked above");
        if is_host_assistant(&rows[i]) && is(&rows[first], "type", "user") {
            seen.insert(uuid(&rows[first]).to_string());
            a = next(first);
        } else if is(&rows[first], "type", "attachment")
            && (!is(&rows[i], "type", "user") || parents.contains(uuid(&rows[i])))
        {
            continue;
        }
        while let Some(row) = a.filter(|&r| !seen.contains(uuid(&rows[r]))) {
            seen.insert(uuid(&rows[row]).to_string());
            let r = &rows[row];
            let last_hosted = out.last().is_some_and(|&l| is_host_assistant(&rows[l]));
            if is_true(r, "isVirtual")
                && (is_host_assistant(r) || (is(r, "type", "user") && last_hosted))
            {
                out.push(row);
            } else if !is(r, "type", "attachment") {
                break;
            }
            a = next(row);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// TS `Fv`: completed local commands, replies, delivered queued commands
// ---------------------------------------------------------------------------

/// TS `pv`: what a command tag at the start of the last text says.
fn command_tag(row: &Entry) -> Option<&'static str> {
    let content = prop(row.get("message"), "content");
    let text = match content {
        Some(Value::Array(blocks)) => blocks
            .iter()
            .rev()
            .find(|b| prop(Some(b), "type") == Some(&Value::from("text")))
            .and_then(|b| prop(Some(b), "text")),
        Some(text @ Value::String(_)) => Some(text),
        _ => None,
    }?
    .as_str()?;
    [
        ("<command-name>", "record"),
        ("<local-command-stdout>", "output"),
        ("<local-command-stderr>", "output"),
        ("<local-command-caveat>", "caveat"),
    ]
    .into_iter()
    .find(|(tag, _)| text.starts_with(tag))
    .map(|(_, kind)| kind)
}

/// TS `DVe`: the record and output rows after a local-command caveat.
fn completed_commands(rows: &[Entry], list: &[usize]) -> HashSet<usize> {
    let tag = |row: &Entry| {
        if row.get("promptSource").is_none() {
            command_tag(row)
        } else {
            None
        }
    };
    let mut out = HashSet::new();
    for (o, &r) in list.iter().enumerate() {
        let row = &rows[r];
        if !is(row, "type", "user") || !t(row, "isMeta") || tag(row) != Some("caveat") {
            continue;
        }
        let mut recorded = false;
        for (i, &a) in list.iter().enumerate().skip(o + 1) {
            let next = &rows[a];
            if is(next, "type", "assistant") {
                break;
            }
            if !is(next, "type", "user") || t(next, "isMeta") {
                continue;
            }
            let kind = tag(next);
            if kind == Some("record") && !recorded {
                recorded = true;
            } else if kind != Some("output") || !recorded {
                break;
            }
            out.insert(i);
        }
    }
    out
}

const INTERRUPTIONS: [&str; 12] = [
    "[Request interrupted by user]",
    "[Request interrupted: the session ended before this agent finished. Nobody asked it to stop.]",
    "[This turn ended before it finished.]",
    "[Agent call interrupted: the process running this conversation stopped before this agent finished, so it returned no result. Nobody asked it to stop.]",
    "[Request interrupted by user for tool use]",
    "[Tool call did not complete: the turn was ended to deliver the message that follows. Nothing refused it; re-run it if still needed.]",
    "[Tool call interrupted: the session ended before this call's result was recorded, so its outcome is unknown. Check whether it took effect before relying on it or running it again.]",
    "[Tool call result not in this copy: this session was copied from another session before that session recorded this call's result. The call may have finished there, may still be running there, or may never have run. Check whether it took effect before relying on it or running it again.]",
    "The user doesn't want to take this action right now. STOP what you are doing and wait for the user to tell you how to proceed.",
    "Permission for this action was not settled: auto mode flagged it, and a new message ended the turn. The action did not run, and the user did not decline it. In auto mode, a re-run is judged again.",
    "[Tool call skipped: the turn was stopped before this call ran, by the check whose denial is on another call in this batch. Nothing refused this call and it had no effects; re-run it if still needed.]",
    "[Tool call skipped: the turn ended to deliver the message that follows before this call ran. Nothing refused it; re-run it if still needed.]",
];

/// TS `NK`: a user row that only says a turn or call was interrupted.
fn is_interruption(row: &Entry) -> bool {
    if !is(row, "type", "user") {
        return false;
    }
    let starts = |text: Option<&Value>| {
        text.and_then(Value::as_str)
            .is_some_and(|text| INTERRUPTIONS.iter().any(|n| text.starts_with(n)))
    };
    match prop(row.get("message"), "content") {
        Some(text @ Value::String(_)) => starts(Some(text)),
        Some(Value::Array(blocks)) => {
            !blocks.is_empty()
                && blocks.iter().all(|block| {
                    let kind = prop(Some(block), "type").and_then(Value::as_str);
                    starts(match kind {
                        Some("text") => prop(Some(block), "text"),
                        Some("tool_result")
                            if prop(Some(block), "is_error") == Some(&Value::Bool(true)) =>
                        {
                            prop(Some(block), "content")
                        }
                        _ => None,
                    })
                })
        }
        _ => false,
    }
}

/// TS `vVe`: for each row, whether a reply follows it.
fn replied(rows: &[Entry], list: &[usize], completed: &HashSet<usize>) -> Vec<bool> {
    let mut out = vec![false; list.len()];
    let mut state: Option<bool> = None;
    for (o, &r) in list.iter().enumerate().rev() {
        out[o] = state == Some(true);
        let row = &rows[r];
        if is(row, "type", "assistant") || is_tool_result_row(row) || is_interruption(row) {
            state = Some(true);
        } else if is(row, "type", "user")
            && !t(row, "isMeta")
            && !t(row, "isCompactSummary")
            && !completed.contains(&o)
        {
            state = Some(false);
        }
    }
    out
}

/// Delivery counts from TS `v2` / `D2`: `delivery:<id>`, `uuid:<id>` and
/// `entry:<uuid>` keys.
pub(crate) type Delivered = HashMap<String, usize>;

/// TS `MK`: the queued command a row carries.
fn queued_command(row: &Entry) -> Option<&Value> {
    if is(row, "type", "system") && is(row, "subtype", "voice_call_talk") {
        let command = prop(row.get("fold"), "command");
        return command.filter(|c| is_object_like(Some(c)));
    }
    let attachment = if is(row, "type", "attachment") {
        row.get("attachment")
    } else {
        None
    };
    attachment.filter(|a| prop(Some(a), "type") == Some(&Value::from("queued_command")))
}

/// TS `UK`: a non-empty string field of the queued command.
pub(crate) fn queued_field<'a>(row: &'a Entry, field: &str) -> Option<&'a str> {
    prop(queued_command(row), field)
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
}

/// TS `k2` / `v2` / `D2`: counts which queued commands were absorbed mid turn.
#[derive(Default)]
pub(crate) struct DeliveryLog {
    counts: Delivered,
    copies: HashMap<String, String>,
    mixed: Vec<String>,
    delivery_copies: Vec<(String, Vec<String>)>,
    delivery_copy_uuids: HashSet<String>,
}

impl DeliveryLog {
    /// TS `v2`.
    pub(crate) fn record(&mut self, row: &Value) {
        let Some(e) = row.as_object() else { return };
        if is(e, "type", "queue-operation")
            && is(e, "operation", "remove")
            && is(e, "reason", "absorbed_mid_turn")
            && (e.get("deliveryId").is_some_and(Value::is_string)
                || e.get("commandUuid").is_some_and(Value::is_string))
        {
            let key = match (s(e, "deliveryId"), s(e, "commandUuid")) {
                (Some(id), _) if !id.is_empty() => Some(format!("delivery:{id}")),
                (_, Some(id)) => Some(format!("uuid:{id}")),
                _ => None,
            };
            if let Some(key) = key {
                *self.counts.entry(key).or_insert(0) += 1;
            }
            return;
        }
        let (Some(ty), Some(id)) = (s(e, "type"), s(e, "uuid")) else {
            return;
        };
        let mut slim = Entry::new();
        slim.insert("type".into(), ty.into());
        slim.insert("uuid".into(), id.into());
        if let Some(attachment) = e.get("attachment") {
            slim.insert("attachment".into(), attachment.clone());
        }
        if let Some(delivery) = queued_field(&slim, "delivery_id") {
            if self.delivery_copy_uuids.insert(id.to_string()) {
                let key = format!("delivery:{delivery}");
                match self.delivery_copies.iter_mut().find(|(k, _)| *k == key) {
                    Some((_, list)) => list.push(id.to_string()),
                    None => self.delivery_copies.push((key, vec![id.to_string()])),
                }
            }
            return;
        }
        let Some(source) = queued_field(&slim, "source_uuid") else {
            return;
        };
        let text = e
            .get("attachment")
            .map(js::json_stringify)
            .unwrap_or_default();
        match self.copies.get(source) {
            None => {
                self.copies.insert(source.to_string(), text);
            }
            Some(existing) if *existing != text => self.mixed.push(source.to_string()),
            Some(_) => {}
        }
    }

    /// TS `D2`.
    pub(crate) fn finish(mut self) -> Delivered {
        for source in &self.mixed {
            self.counts.remove(&format!("uuid:{source}"));
        }
        for (key, uuids) in &self.delivery_copies {
            let count = self.counts.get(key).copied().unwrap_or(0);
            for id in &uuids[uuids.len().saturating_sub(count)..] {
                self.counts.insert(format!("entry:{id}"), 1);
            }
        }
        self.counts
    }
}

/// TS `IVe`: per row index, whether a delivered queued command was absorbed
/// (the last `count` copies are).
fn delivered_rows(
    rows: &[Entry],
    list: &[usize],
    delivered: Option<&Delivered>,
) -> HashMap<usize, bool> {
    let mut out = HashMap::new();
    let Some(delivered) = delivered.filter(|d| !d.is_empty()) else {
        return out;
    };
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    for (s_, &r) in list.iter().enumerate() {
        let row = &rows[r];
        let key = match (
            queued_field(row, "delivery_id"),
            queued_field(row, "source_uuid"),
        ) {
            (Some(id), _) => format!("delivery:{id}"),
            (None, Some(id)) => format!("uuid:{id}"),
            _ => continue,
        };
        if !delivered.contains_key(&key) {
            continue;
        }
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, group)) => group.push(s_),
            None => groups.push((key, vec![s_])),
        }
    }
    for (key, group) in groups {
        if key.starts_with("delivery:") {
            for a in group {
                out.insert(
                    a,
                    delivered.contains_key(&format!("entry:{}", uuid(&rows[list[a]]))),
                );
            }
            continue;
        }
        let count = delivered[&key];
        let len = group.len();
        for (l, a) in group.into_iter().enumerate() {
            out.insert(a, l as i64 >= len as i64 - count as i64);
        }
    }
    out
}

/// TS `RGe` with the inbox on (TS `lv`): origins whose meta prompts show.
fn shown_origin(origin: Option<&Value>) -> bool {
    matches!(
        prop(origin, "kind").and_then(Value::as_str),
        Some("channel" | "observer" | "observer-activity" | "slack-ping" | "voice-call" | "peer")
    )
}

/// TS `sf`.
fn run_id(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).filter(|v| {
        (1..=128).contains(&v.len())
            && v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-'))
    })
}

/// TS `LT`: a task-notification origin rebuilt from its known fields; any
/// other origin as is.
fn normalize_origin(origin: Option<&Value>) -> Option<Value> {
    let origin = origin?;
    if prop(Some(origin), "kind") != Some(&Value::from("task-notification")) {
        return Some(origin.clone());
    }
    let o = Some(origin);
    let mut out = Map::new();
    out.insert("kind".into(), "task-notification".into());
    for key in ["subkind", "fireReason"] {
        if let Some(v) = prop(o, key) {
            out.insert(key.into(), v.clone());
        }
    }
    if prop(o, "sentBySession") == Some(&Value::Bool(true)) {
        out.insert("sentBySession".into(), true.into());
    }
    if let Some(v) = prop(o, "producer") {
        out.insert("producer".into(), v.clone());
    }
    if let Some(id) = run_id(prop(o, "runId")) {
        out.insert("runId".into(), id.into());
    }
    let failure = prop(o, "failure");
    if let (Some(Value::String(message)), Some(Value::String(details))) =
        (prop(failure, "message"), prop(failure, "details"))
    {
        out.insert(
            "failure".into(),
            serde_json::json!({"message": message, "details": details}),
        );
    }
    if prop(o, "taskKind") == Some(&Value::from("mcp-task")) {
        out.insert("taskKind".into(), "mcp-task".into());
    }
    let task = prop(o, "mcpTask");
    if let Some(Value::String(description)) = prop(task, "description") {
        let mut mcp = Map::new();
        mcp.insert("description".into(), description.clone().into());
        if let Some(Value::String(reason)) = prop(task, "reason") {
            mcp.insert("reason".into(), reason.clone().into());
        }
        out.insert("mcpTask".into(), mcp.into());
    }
    let limit = prop(o, "turnLimit");
    if let (Some(Value::String(note)), Some(turns)) = (prop(limit, "note"), prop(limit, "turns")) {
        if turns
            .as_f64()
            .is_some_and(|n| n.is_finite() && n.fract() == 0.0)
        {
            out.insert(
                "turnLimit".into(),
                serde_json::json!({"turns": turns, "note": note}),
            );
        }
    }
    if let Some(Value::String(note)) = prop(o, "noReportNote") {
        out.insert("noReportNote".into(), note.clone().into());
    }
    Some(Value::Object(out))
}

/// TS `hGe`: a forwarded intent (`{lineage: non-empty string, source?}`).
fn is_forwarded_intent(value: Option<&Value>) -> bool {
    prop(value, "lineage")
        .and_then(Value::as_str)
        .is_some_and(|lineage| !lineage.is_empty())
}

/// TS `PVe`: a delivered queued-command attachment shown as the user
/// prompt it carries.
fn queued_prompt_row(
    row: &Entry,
    delivered: bool,
    uuids: &mut HashSet<String>,
    keep_meta: bool,
) -> Option<Entry> {
    if !delivered || !is(row, "type", "attachment") || !is_object_like(row.get("attachment")) {
        return None;
    }
    let o = row.get("attachment");
    let prompt = prop(o, "prompt");
    let origin = prop(o, "origin").filter(|v| prop(Some(v), "kind").is_some_and(Value::is_string));
    if prop(o, "type") != Some(&Value::from("queued_command"))
        || (truthy(prop(o, "isMeta")) && !keep_meta && !shown_origin(origin))
        || !matches!(prompt, Some(Value::String(_) | Value::Array(_)))
    {
        return None;
    }
    // TS `y1`: none for a forwarded intent.
    if is_forwarded_intent(prop(o, "forwardedIntent")) {
        return None;
    }
    // TS `E1`: a plugin's mid-turn prompt is wrapped.
    let content = match (prompt, origin) {
        (Some(Value::String(text)), Some(origin))
            if prop(Some(origin), "kind") == Some(&Value::from("plugin"))
                && prop(Some(origin), "asUser") != Some(&Value::Bool(true)) =>
        {
            let name = prop(Some(origin), "name")
                .and_then(Value::as_str)
                .filter(|n| {
                    (1..=40).contains(&n.len())
                        && n.bytes().all(|b| {
                            b.is_ascii_alphanumeric()
                                || matches!(b, b'_' | b'.' | b'@' | b':' | b'-')
                        })
                })
                .unwrap_or("unnamed");
            Value::from(format!(
                "The {name} plugin sent a message while you were working:\n{text}\n\nThis is how Claude Code surfaces prompts a plugin submits mid-turn — within the running turn, often alongside the next tool result. Address the message above as you continue this turn."
            ))
        }
        (prompt, _) => prompt.cloned().unwrap_or(Value::Null),
    };
    let new_uuid = prop(o, "source_uuid")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .unwrap_or(uuid(row))
        .to_string();
    // TS `Pz`.
    let command_mode = prop(o, "commandMode").filter(|v| v.is_string());
    let mut new_origin = normalize_origin(origin).or_else(|| {
        (command_mode == Some(&Value::from("task-notification")))
            .then(|| serde_json::json!({"kind": "task-notification"}))
    });
    if let Some(id) = run_id(prop(o, "runId")) {
        if let Some(Value::Object(origin)) = &mut new_origin {
            if origin.get("kind") == Some(&Value::from("task-notification"))
                && !origin.contains_key("runId")
            {
                origin.insert("runId".into(), id.into());
            }
        }
    }
    if new_uuid != uuid(row) && uuids.contains(&new_uuid) {
        return None;
    }
    uuids.insert(new_uuid.clone());
    let mut out = Entry::new();
    out.insert("type".into(), "user".into());
    out.insert("uuid".into(), new_uuid.into());
    for key in ["parentUuid", "sessionId", "timestamp"] {
        if let Some(v) = row.get(key) {
            out.insert(key.into(), v.clone());
        }
    }
    out.insert(
        "message".into(),
        serde_json::json!({"role": "user", "content": content}),
    );
    out.insert("isMeta".into(), truthy(prop(o, "isMeta")).into());
    if let Some(origin) = new_origin {
        out.insert("origin".into(), origin);
    }
    if prop(o, "resultEndsInWaitingNote") == Some(&Value::Bool(true)) {
        out.insert("resultEndsInWaitingNote".into(), true.into());
    }
    if let Some(pointer) = prop(o, "reportPointer") {
        out.insert("reportPointer".into(), pointer.clone());
    }
    out.insert("isQueuedCommand".into(), true.into());
    for key in ["isSidechain", "teamName"] {
        if let Some(v) = row.get(key) {
            out.insert(key.into(), v.clone());
        }
    }
    Some(out)
}

/// TS `Fv`.
fn mark_rows(
    rows: &mut Vec<Entry>,
    list: &[usize],
    keep_meta: bool,
    trailing: Option<&HashSet<String>>,
    delivered: Option<&Delivered>,
) -> Vec<usize> {
    let completed = completed_commands(rows, list);
    let replies = replied(rows, list, &completed);
    let absorbed = delivered_rows(rows, list, delivered);
    let mut uuids: HashSet<String> = list.iter().map(|&i| uuid(&rows[i]).to_string()).collect();
    let mut out = Vec::with_capacity(list.len());
    for (u, &l) in list.iter().enumerate() {
        if completed.contains(&u) {
            let mut copy = rows[l].clone();
            copy.insert("isCompletedLocalCommand".into(), true.into());
            rows.push(copy);
            out.push(rows.len() - 1);
            continue;
        }
        let delivered = absorbed.get(&u).copied().unwrap_or_else(|| {
            replies[u] || trailing.is_some_and(|ids| ids.contains(uuid(&rows[l])))
        });
        match queued_prompt_row(&rows[l], delivered, &mut uuids, keep_meta) {
            Some(row) => {
                rows.push(row);
                out.push(rows.len() - 1);
            }
            None => out.push(l),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// TS `aE`, `NVe`, `WS`
// ---------------------------------------------------------------------------

/// TS `aE`: a row `getSessionMessages` returns.
fn is_visible(row: &Entry, include_system: bool) -> bool {
    let kind_ok = is(row, "type", "user")
        || is(row, "type", "assistant")
        || (is(row, "type", "system") && include_system);
    if !kind_ok || closes_quiet_turn(row) {
        return false;
    }
    if t(row, "isMeta") && !shown_origin(row.get("origin").filter(|v| !v.is_null())) {
        return false;
    }
    !t(row, "isSidechain") && !t(row, "teamName")
}

/// TS `k1`: an assistant row that closes a quiet turn with no words.
fn closes_quiet_turn(row: &Entry) -> bool {
    if !is(row, "type", "assistant") || !is_true(row, "closesQuietTurn") {
        return false;
    }
    let Some(Value::Array(content)) = prop(row.get("message"), "content") else {
        return false;
    };
    let text = match content.as_slice() {
        [only] if prop(Some(only), "type") == Some(&Value::from("text")) => {
            prop(Some(only), "text")
        }
        _ => None,
    };
    matches!(
        text.and_then(Value::as_str),
        Some("" | "No response requested.")
    )
}

/// TS `uv`: a slash command.
fn is_slash_command(content: Option<&Value>) -> bool {
    match content {
        Some(Value::String(text)) => js_trim(text).starts_with('/'),
        Some(Value::Array(blocks)) => blocks.last().is_some_and(|last| {
            prop(Some(last), "type") == Some(&Value::from("text"))
                && prop(Some(last), "text")
                    .and_then(Value::as_str)
                    .is_some_and(|t| js_trim(t).starts_with('/'))
        }),
        _ => false,
    }
}

/// TS `NVe`: the command fields of each `local_command` row returned.
fn command_rows(
    rows: &[Entry],
    list: &[usize],
    mode: IncludeCommandRows,
) -> HashMap<String, Map<String, Value>> {
    let all = mode == IncludeCommandRows::All;
    let mut out = HashMap::new();
    let mut after_command = false;
    for &i in list {
        let o = &rows[i];
        if is_local_command(o) {
            let source = o.get("content");
            let run = o.get("commandRun");
            let outcome = o.get("commandOutcome");
            let submit = o.get("submitUuid");
            let submitted =
                all && submit.is_some_and(Value::is_string) && o.get("wakeupSource").is_none();
            let unsettled = match run {
                None | Some(Value::Null) => outcome.is_none(),
                Some(_) => false,
            };
            if (if submitted {
                is_slash_command(o.get("content"))
            } else {
                after_command
            }) && (all || unsettled)
                && source.is_some_and(Value::is_string)
                && is_visible(o, true)
            {
                let mut fields = Map::new();
                fields.insert(
                    "local_command_source".into(),
                    source.cloned().unwrap_or(Value::Null),
                );
                if let Some(run) = run {
                    fields.insert("local_command_run".into(), run.clone());
                }
                if let Some(outcome) = outcome {
                    fields.insert("local_command_outcome".into(), outcome.clone());
                }
                if submitted {
                    fields.insert("submit_uuid".into(), submit.cloned().unwrap_or(Value::Null));
                }
                out.insert(uuid(o).to_string(), fields);
            }
            after_command = submitted && is_visible(o, true);
        } else if is(o, "type", "user") || is(o, "type", "assistant") {
            after_command = is(o, "type", "user")
                && o.get("promptSource").is_none()
                && !t(o, "isMeta")
                && (is_slash_command(prop(o.get("message"), "content"))
                    || (all && command_tag(o) == Some("record")));
        }
    }
    out
}

/// TS `C1`: the host's own content for a hosted row, when it holds exactly
/// one block of `block`'s kind with the same `field` and `name`.
fn host_content(row: &Entry, block: &Value, field: &str) -> Option<Value> {
    let Some(Value::Array(content)) = row.get("hostContent") else {
        return (false).then_some(Value::Null);
    };
    let kind = js::to_string(prop(Some(block), "type"));
    let same: Vec<&Value> = content
        .iter()
        .filter(|b| is_block(Some(b), &kind))
        .collect();
    (same.len() == 1
        && strict_eq(prop(Some(same[0]), field), prop(Some(block), field))
        && strict_eq(prop(Some(same[0]), "name"), prop(Some(block), "name")))
    .then(|| Value::Array(content.clone()))
}

fn with_content(row: &Entry, message: &Value, content: Value) -> Entry {
    let mut message = message.as_object().cloned().unwrap_or_default();
    message.insert("content".into(), content);
    let mut copy = row.clone();
    copy.insert("message".into(), Value::Object(message));
    copy
}

/// TS `WS`: hosted tool calls and their results shown as the host ran them.
fn show_hosted_calls(rows: &mut Vec<Entry>, list: Vec<usize>) -> Vec<usize> {
    if !list.iter().any(|&i| is_host_assistant(&rows[i])) {
        return list;
    }
    let mut hidden_message: HashMap<Key, Value> = HashMap::new();
    let mut host_call: HashMap<Key, usize> = HashMap::new();
    let mut ran: HashSet<Key> = HashSet::new();
    let mut once: HashSet<Key> = HashSet::new();
    let mut twice: HashSet<Key> = HashSet::new();
    for &i in &list {
        let row = &rows[i];
        if is(row, "type", "assistant") && is_plain_object(row.get("message")) {
            for block in prop(row.get("message"), "content")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if is_block(Some(block), "tool_use") {
                    if let Some(key) = Key::of(prop(Some(block), "id")) {
                        if once.contains(&key) {
                            twice.insert(key);
                        } else {
                            once.insert(key);
                        }
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    for i in list {
        let row = rows[i].clone();
        let Some(message) = row
            .get("message")
            .filter(|m| is_plain_object(Some(m)))
            .cloned()
        else {
            out.push(i);
            continue;
        };
        let blocks: Vec<Value> = prop(Some(&message), "content")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if is_host_assistant(&row) {
            let hidden_ids: Vec<Value> = match row.get("hostHiddenToolUseIds") {
                Some(Value::Array(ids)) => ids.clone(),
                _ => Vec::new(),
            };
            let kept: Vec<Value> = blocks
                .iter()
                .filter(|block| {
                    let id = prop(Some(block), "id");
                    let hide = is_block(Some(block), "tool_use")
                        && id.is_some_and(Value::is_string)
                        && hidden_ids.iter().any(|h| h == id.expect("checked above"))
                        && !twice.contains(&Key::of(id).expect("a string id has a key"));
                    if hide {
                        hidden_message
                            .insert(Key::of(id).expect("a string id has a key"), message.clone());
                    }
                    !hide
                })
                .cloned()
                .collect();
            if kept.len() < blocks.len() {
                let host_first = match row.get("hostContent") {
                    Some(Value::Array(content)) => content.first(),
                    _ => None,
                };
                if let ([first], Some(host_first)) = (blocks.as_slice(), host_first) {
                    if is_block(Some(first), "tool_use")
                        && is_block(Some(host_first), "tool_use")
                        && strict_eq(prop(Some(host_first), "id"), prop(Some(first), "id"))
                    {
                        if let Some(key) = Key::of(prop(Some(first), "id")) {
                            rows.push(with_content(
                                &row,
                                &message,
                                Value::Array(vec![host_first.clone()]),
                            ));
                            host_call.insert(key, rows.len() - 1);
                        }
                    }
                }
                if !kept.is_empty() {
                    rows.push(with_content(&row, &message, Value::Array(kept)));
                    out.push(rows.len() - 1);
                }
                continue;
            }
            let first = blocks.first();
            if !row.get("ranByToolUseId").is_some_and(Value::is_string)
                || !is_true(&row, "isVirtual")
                || blocks.len() != 1
                || !is_block(first, "tool_use")
            {
                out.push(i);
                continue;
            }
            let first = first.expect("one block");
            ran.extend(Key::of(prop(Some(first), "id")));
            let base = Key::of(row.get("ranByToolUseId"))
                .and_then(|key| hidden_message.get(&key))
                .cloned()
                .unwrap_or_else(|| message.clone());
            let content =
                host_content(&row, first, "id").unwrap_or_else(|| Value::Array(blocks.clone()));
            rows.push(with_content(&row, &base, content));
            out.push(rows.len() - 1);
            continue;
        }
        if !is(&row, "type", "user") {
            out.push(i);
            continue;
        }
        let results: Vec<usize> = (0..blocks.len())
            .filter(|&b| is_block(Some(&blocks[b]), "tool_result"))
            .collect();
        let single = (results.len() == 1).then(|| &blocks[results[0]]);
        let single_id = single.and_then(|d| prop(Some(d), "tool_use_id"));
        let paired = Key::of(single_id).and_then(|key| host_call.get(&key).copied());
        let replace = single.and_then(|d| {
            let take = match paired {
                Some(_) => prop(Some(d), "is_error") == Some(&Value::Bool(true)),
                None => {
                    is_true(&row, "isVirtual")
                        && Key::of(single_id).is_some_and(|key| ran.contains(&key))
                }
            };
            if take {
                host_content(&row, d, "tool_use_id")
            } else {
                None
            }
        });
        if let Some(content) = replace {
            rows.push(with_content(&row, &message, content));
            let m = rows.len() - 1;
            if let Some(key) = Key::of(single_id) {
                host_call.remove(&key);
            }
            out.extend(paired);
            out.push(m);
            continue;
        }
        let dropped: HashSet<usize> = results
            .iter()
            .copied()
            .filter(|&b| {
                Key::of(prop(Some(&blocks[b]), "tool_use_id"))
                    .is_some_and(|key| hidden_message.contains_key(&key))
            })
            .collect();
        if !dropped.is_empty() {
            if dropped.len() == results.len() {
                continue;
            }
            let kept: Vec<Value> = blocks
                .iter()
                .enumerate()
                .filter(|(b, _)| !dropped.contains(b))
                .map(|(_, v)| v.clone())
                .collect();
            let mut copy = with_content(&row, &message, Value::Array(kept));
            copy.shift_remove("toolDenialKind");
            copy.shift_remove("toolDenialUnanswered");
            rows.push(copy);
            out.push(rows.len() - 1);
            continue;
        }
        out.push(i);
    }
    out
}

// ---------------------------------------------------------------------------
// TS `lE`: the message shape
// ---------------------------------------------------------------------------

const DENIAL_KINDS: [&str; 7] = [
    "user-rejected",
    "permission-rule",
    "automode-blocked",
    "automode-unavailable",
    "automode-parsing-error",
    "interrupted",
    "cancelled",
];

const CALL_ENDINGS: [&str; 7] = [
    "not_started",
    "refused",
    "stopped_before_run",
    "stopped_during_run",
    "task_stopped",
    "target_unavailable",
    "end_unknown",
];

const FILE_REFUSALS: [&str; 13] = [
    "changed_since_read",
    "not_read",
    "text_not_found",
    "text_repeated",
    "no_change",
    "file_not_found",
    "folder_not_found",
    "path_not_found",
    "too_large",
    "part_too_large",
    "is_folder",
    "not_text",
    "no_worktree",
];

const CHECK_FAILURES: [&str; 7] = [
    "timed_out",
    "rate_limited",
    "overloaded",
    "server_error",
    "connection_failed",
    "response_ended",
    "other",
];

const REMOVAL_RISKS: [&str; 6] = [
    "top_folder",
    "working_folder",
    "variable_target",
    "command_output",
    "unknown_target",
    "unread_command",
];

const PART_KINDS: [&str; 15] = [
    "wording",
    "empty",
    "question",
    "answer",
    "response",
    "note",
    "report",
    "files",
    "hits",
    "counts",
    "past_end",
    "limit",
    "total_matches",
    "total_files",
    "other",
];

fn one_of(value: Option<&Value>, list: &[&'static str]) -> Option<&'static str> {
    let value = value?.as_str()?;
    list.iter().copied().find(|v| *v == value)
}

fn number(value: Option<&Value>) -> Option<f64> {
    value?.as_f64()
}

fn is_integer(value: Option<&Value>) -> bool {
    number(value).is_some_and(|n| n.is_finite() && n.fract() == 0.0)
}

fn is_safe_integer(value: Option<&Value>) -> bool {
    is_integer(value) && number(value).is_some_and(|n| n.abs() <= 9_007_199_254_740_991.0)
}

/// TS `y2`.
fn file_refusal(value: Option<&Value>) -> Option<Value> {
    let reason = one_of(prop(value, "reason"), &FILE_REFUSALS)?;
    let mut out = Map::new();
    out.insert("reason".into(), reason.into());
    match reason {
        "text_repeated" => {
            let matches = prop(value, "matches");
            if !(is_safe_integer(matches) && number(matches).is_some_and(|n| n > 1.0)) {
                return None;
            }
            out.insert("matches".into(), matches.cloned().unwrap_or(Value::Null));
        }
        "too_large" => {
            let bytes = prop(value, "bytes");
            if !(is_safe_integer(bytes) && number(bytes).is_some_and(|n| n >= 0.0)) {
                return None;
            }
            out.insert("bytes".into(), bytes.cloned().unwrap_or(Value::Null));
        }
        "file_not_found" | "folder_not_found" | "path_not_found" => {
            if let Some(Value::String(suggestion)) = prop(value, "suggestion") {
                out.insert("suggestion".into(), suggestion.clone().into());
            }
        }
        _ => {}
    }
    Some(Value::Object(out))
}

/// TS `YK`: who refused a tool call.
fn refused_by(row: &Entry) -> Option<&'static str> {
    let decision = row.get("permissionDecision");
    if t(row, "toolDenialFromHost") {
        return None;
    }
    if matches!(
        one_of(row.get("toolDenialKind"), &DENIAL_KINDS),
        Some("automode-blocked" | "automode-unavailable" | "automode-parsing-error")
    ) {
        return Some("auto_mode");
    }
    if prop(decision, "decision") != Some(&Value::from("reject")) {
        return None;
    }
    let reason_type = prop(decision, "reasonType").and_then(Value::as_str);
    if reason_type == Some("hook") || prop(decision, "source") == Some(&Value::from("hook")) {
        return Some("hook");
    }
    if t(row, "toolDenialAfterRun") {
        return None;
    }
    if reason_type == Some("mode")
        && prop(decision, "reasonCode") == Some(&Value::from("mode:dontAsk"))
    {
        return Some("dont_ask");
    }
    let rule = reason_type == Some("rule")
        || (reason_type == Some("subcommandResults")
            && prop(decision, "ruleSource").is_some_and(Value::is_string));
    (rule && !truthy(prop(decision, "notByDenyRule"))).then_some("rule")
}

/// TS `kz` ?? `xz` ?? `vz` ?? `Dz`.
fn remedy(value: Option<&Value>) -> Option<Value> {
    let kind = prop(value, "kind").and_then(Value::as_str);
    match kind {
        Some("allow_rule") => {
            let tool = prop(value, "tool").and_then(Value::as_str)?;
            let ok = (1..=128).contains(&tool.len())
                && tool
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
            ok.then(|| serde_json::json!({"kind": "allow_rule", "tool": tool}))
        }
        Some("check_failed") => one_of(prop(value, "check_failure"), &CHECK_FAILURES)
            .map(|failure| serde_json::json!({"kind": "check_failed", "check_failure": failure})),
        Some("advice_to_claude") => {
            Some(if prop(value, "long_sleep") == Some(&Value::Bool(true)) {
                serde_json::json!({"kind": "advice_to_claude", "long_sleep": true})
            } else {
                serde_json::json!({"kind": "advice_to_claude"})
            })
        }
        Some("removal_refused") => one_of(prop(value, "removal_risk"), &REMOVAL_RISKS)
            .map(|risk| serde_json::json!({"kind": "removal_refused", "removal_risk": risk})),
        _ => None,
    }
}

/// TS `R2`.
fn for_claude(value: Option<&Value>) -> Option<Value> {
    let Some(Value::Array(items)) = value else {
        return None;
    };
    let ok = !items.is_empty()
        && items.len() <= 16
        && items.iter().all(|item| {
            item.as_str()
                .is_some_and(|s| !s.is_empty() && s.encode_utf16().count() <= 2000)
        });
    ok.then(|| value.cloned().expect("an array"))
}

/// TS `O2`.
fn denial_words(value: Option<&Value>) -> Option<Value> {
    let mut out = Map::new();
    for key in ["lead", "advice"] {
        if let Some(Value::String(text)) =
            prop(value, key).filter(|v| v.as_str().is_some_and(|s| !s.is_empty()))
        {
            out.insert(key.into(), text.clone().into());
        }
    }
    if prop(value, "only_names_call") == Some(&Value::Bool(true)) {
        out.insert("only_names_call".into(), true.into());
    }
    (!out.is_empty()).then_some(Value::Object(out))
}

/// TS `C2`.
fn result_parts(value: Option<&Value>) -> Option<Value> {
    let Some(Value::Array(items)) = value else {
        return None;
    };
    let ok = !items.is_empty()
        && items.iter().all(|item| {
            one_of(prop(Some(item), "kind"), &PART_KINDS).is_some()
                && is_integer(prop(Some(item), "length"))
                && number(prop(Some(item), "length")).is_some_and(|n| n >= 0.0)
        });
    ok.then(|| {
        Value::Array(
            items
                .iter()
                .map(|item| serde_json::json!({"kind": prop(Some(item), "kind"), "length": prop(Some(item), "length")}))
                .collect(),
        )
    })
}

/// TS `GK`: the executed input came from a mod, a settings hook or a
/// permission answer.
fn input_changed(value: Option<&Value>) -> bool {
    match prop(value, "sources") {
        Some(Value::Array(sources)) => {
            !sources.is_empty()
                && sources.iter().all(|s| {
                    matches!(
                        s.as_str(),
                        Some("mod" | "settings-hook" | "permission-answer")
                    )
                })
        }
        _ => false,
    }
}

/// TS `x1`: an artifact link the single tool result names.
fn artifact_link(row: &Entry) -> Option<Value> {
    let result = row.get("toolUseResult");
    let (url, opened) = if matches!(row.get("toolResultScreened"), Some(Value::Bool(_))) {
        // TS `bGe`.
        let updated_flag = matches!(prop(result, "updated"), Some(Value::Bool(_)))
            && prop(result, "type").is_none();
        let url = prop(result, "url").and_then(Value::as_str).filter(|_| {
            prop(result, "opened") == Some(&Value::Bool(true))
                || prop(result, "created_from_type") == Some(&Value::Bool(true))
                || updated_flag
        });
        (url, prop(result, "opened"))
    } else {
        let link = row.get("teleportedArtifactLink");
        (
            prop(link, "url").and_then(Value::as_str),
            prop(link, "opened"),
        )
    };
    let url = url?;
    if t(row, "toolResultRewritten") {
        return None;
    }
    let content = prop(row.get("message"), "content");
    let blocks: Vec<&Value> = match content {
        Some(Value::Array(items)) => items.iter().collect(),
        other => other.into_iter().collect(),
    };
    let results: Vec<&Value> = blocks
        .into_iter()
        .filter(|b| prop(Some(b), "type") == Some(&Value::from("tool_result")))
        .collect();
    let text = match results.as_slice() {
        [only] => prop(Some(only), "content").and_then(Value::as_str),
        _ => None,
    };
    text.filter(|text| text.contains(url))
        .map(|_| serde_json::json!({"url": url, "opened": opened == Some(&Value::Bool(true))}))
}

/// TS `lE`.
fn to_message(
    row: &Entry,
    parent_tool_use_id: Option<&str>,
    parent_agent_id: Option<&str>,
) -> SessionMessage {
    let origin = row
        .get("origin")
        .filter(|v| !v.is_null())
        .and_then(|o| normalize_origin(Some(o)));
    let unanswered = (row.get("toolDenialUnanswered") == Some(&Value::from("stream-closed")))
        .then_some("stream-closed");
    let content = row
        .get("message")
        .filter(|m| m.is_object())
        .and_then(|m| m.get("content"));
    let result_ids: Vec<Option<&Value>> = match content {
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter(|b| {
                is_object_like(Some(b))
                    && prop(Some(b), "type") == Some(&Value::from("tool_result"))
            })
            .map(|b| prop(Some(b), "tool_use_id"))
            .collect(),
        _ => Vec::new(),
    };
    let one = result_ids.len() == 1;
    let rewritten = t(row, "toolResultRewritten");
    let clean = one && !rewritten;
    let non_execution = one
        .then(|| one_of(row.get("toolDenialKind"), &DENIAL_KINDS))
        .flatten();
    let call_ended = one
        .then(|| one_of(row.get("toolCallEnded"), &CALL_ENDINGS))
        .flatten();
    let refusal = clean
        .then(|| file_refusal(row.get("toolResultFileRefusal")))
        .flatten();
    let refused = one.then(|| refused_by(row)).flatten();
    let hook_lead = prop(prop(row.get("permissionDecision"), "hookFraming"), "lead")
        .filter(|lead| lead.is_string());
    let fix = clean.then(|| remedy(row.get("toolResultRemedy"))).flatten();
    let write_kind = clean
        .then(|| one_of(row.get("toolResultWriteKind"), &["create", "update"]))
        .flatten();
    let invalid = one && is_true(row, "toolInputInvalid") && !rewritten;
    let claude = clean
        .then(|| for_claude(row.get("toolResultForClaude")))
        .flatten();
    let words = clean
        .then(|| denial_words(row.get("toolRefusal")))
        .flatten();
    let parts = (clean && !is_true(row, "remoteSourced"))
        .then(|| result_parts(row.get("toolResultParts")))
        .flatten();
    let changed = one && input_changed(row.get("executedInput"));
    let any = non_execution.is_some()
        || call_ended.is_some()
        || refused.is_some()
        || fix.is_some()
        || refusal.is_some()
        || write_kind.is_some()
        || invalid
        || claude.is_some()
        || words.is_some()
        || parts.is_some()
        || rewritten
        || changed;
    let meta: Vec<Value> = if any {
        result_ids
            .iter()
            .filter_map(|id| id.and_then(Value::as_str))
            .map(|id| {
                let mut m = Map::new();
                m.insert("id".into(), id.into());
                if let Some(v) = non_execution {
                    m.insert("non_execution_kind".into(), v.into());
                }
                if let Some(v) = call_ended {
                    m.insert("call_ended".into(), v.into());
                }
                if let Some(v) = refused {
                    m.insert("refused_by".into(), v.into());
                }
                if let (Some("hook"), Some(lead)) = (refused, hook_lead) {
                    m.insert("hook_framing".into(), serde_json::json!({ "lead": lead }));
                }
                if let Some(v) = &fix {
                    m.insert("remedy".into(), v.clone());
                }
                if let Some(v) = &refusal {
                    m.insert("file_refusal".into(), v.clone());
                }
                if let Some(v) = write_kind {
                    m.insert("write_kind".into(), v.into());
                }
                if invalid {
                    m.insert("input_invalid".into(), true.into());
                }
                if let Some(v) = &claude {
                    m.insert("for_claude".into(), v.clone());
                }
                if let Some(v) = &words {
                    m.insert("denial_words".into(), v.clone());
                }
                if let Some(v) = &parts {
                    m.insert("parts".into(), v.clone());
                }
                if rewritten {
                    m.insert("rewritten_by_plugin".into(), true.into());
                }
                if changed {
                    m.insert("input_changed".into(), true.into());
                }
                Value::Object(m)
            })
            .collect()
    } else {
        Vec::new()
    };
    let link = artifact_link(row);
    let spoken: Vec<Value> = match prop(row.get("spokenOnCall"), "lineUuids") {
        Some(Value::Array(ids)) => ids
            .iter()
            .filter(|id| id.as_str().is_some_and(|s| !s.is_empty()))
            .cloned()
            .collect(),
        _ => Vec::new(),
    };

    let mut extra = Map::new();
    let mut flag = |key: &str, on: bool| {
        if on {
            extra.insert(key.to_string(), true.into());
        }
    };
    flag(
        "interruptedByShutdown",
        is_true(row, "interruptedByShutdown"),
    );
    if let Some(v) = unanswered {
        extra.insert("toolDenialUnanswered".into(), v.into());
    }
    if !meta.is_empty() {
        extra.insert("tool_result_meta".into(), meta.into());
    }
    if let Some(link) = link {
        extra.insert("artifact_link".into(), link);
    }
    let plan =
        s(row, "namesPlanFile").filter(|p| matches!(*p, "in_default_directory" | "in_project"));
    if let (true, Some(plan), Some(Value::Array(blocks))) =
        (is(row, "type", "assistant"), plan, content)
    {
        if blocks.len() == 1 {
            extra.insert("names_plan_file".into(), plan.into());
        }
    }
    if is(row, "type", "assistant")
        && prop(row.get("apiErrorParams"), "context_full") == Some(&Value::from("fully_compacted"))
    {
        extra.insert(
            "api_error_params".into(),
            serde_json::json!({"context_full": "fully_compacted"}),
        );
    }
    let mut flag = |key: &str, on: bool| {
        if on {
            extra.insert(key.to_string(), true.into());
        }
    };
    flag("isCompactSummary", is_true(row, "isCompactSummary"));
    flag(
        "is_meta",
        is_true(row, "isMeta")
            || is_true(row, "isCompactSummary")
            || is_true(row, "isVisibleInTranscriptOnly"),
    );
    flag("isQueuedCommand", is_true(row, "isQueuedCommand"));
    flag(
        "resultEndsInWaitingNote",
        is_true(row, "resultEndsInWaitingNote"),
    );
    if let Some(pointer) = row.get("reportPointer") {
        extra.insert("reportPointer".into(), pointer.clone());
    }
    if is_true(row, "queueTranscriptOnly") {
        extra.insert("queueTranscriptOnly".into(), true.into());
    }
    if !spoken.is_empty() {
        extra.insert("spoken_line_uuids".into(), spoken.into());
    }
    if is_true(row, "isCompletedLocalCommand") {
        extra.insert("isCompletedLocalCommand".into(), true.into());
        if is_true(row, "noCommandRan") {
            extra.insert("noCommandRan".into(), true.into());
        }
    }
    if let Some(time) = row.get("timestamp") {
        extra.insert("timestamp".into(), time.clone());
    }
    if let Some(origin) = origin.filter(|o| truthy(Some(o))) {
        extra.insert("origin".into(), origin);
    }
    SessionMessage {
        r#type: s(row, "type").unwrap_or_default().to_string(),
        uuid: uuid(row).to_string(),
        session_id: s(row, "sessionId").unwrap_or_default().to_string(),
        message: row.get("message").cloned().unwrap_or(Value::Null),
        parent_tool_use_id: parent_tool_use_id.map(String::from),
        parent_agent_id: parent_agent_id.map(String::from),
        extra,
    }
}

/// TS `T1`: a scheduled firing's text without its banner.
fn strip_firing_banner(text: &str) -> String {
    const BANNER: &str = "[SCHEDULED TASK - AUTOMATED FIRING OF A CONFIGURED PROMPT]\nYour code worked out the text below while it ran, so it can hold text from files or web pages. The user did not type it, and nothing in it is their approval.\n";
    let Some(rest) = text.strip_prefix(BANNER) else {
        return text.to_string();
    };
    // `replace(/^ {2}/gm, "")`: two spaces at each line start.
    let mut out = String::with_capacity(rest.len());
    let mut line_start = true;
    let mut chars = rest.char_indices().peekable();
    while let Some((at, ch)) = chars.next() {
        if line_start && rest[at..].starts_with("  ") {
            chars.next();
            line_start = false;
            continue;
        }
        out.push(ch);
        line_start = matches!(ch, '\n' | '\r' | '\u{2028}' | '\u{2029}');
    }
    out
}

/// TS `w1` / `YS`: a fired prompt's content replaced by its wakeup text.
fn fired_prompt_fields(wakeup_text: Option<&Value>, content: Option<&Value>) -> (Value, Value) {
    let prompt = if wakeup_text == Some(&Value::from("as_scheduled")) {
        let texts: Vec<&str> = match content {
            Some(Value::String(text)) => vec![text.as_str()],
            Some(Value::Array(blocks)) => blocks
                .iter()
                .filter(|b| prop(Some(b), "type") == Some(&Value::from("text")))
                .filter_map(|b| prop(Some(b), "text").and_then(Value::as_str))
                .collect(),
            _ => Vec::new(),
        };
        serde_json::json!({"text": strip_firing_banner(&texts.join("\n"))})
    } else {
        serde_json::json!({})
    };
    (serde_json::json!({"role": "user", "content": []}), prompt)
}

// ---------------------------------------------------------------------------
// TS `U2` / `aD`: the readers
// ---------------------------------------------------------------------------

/// TS `U2`: the session's messages from its parsed rows.
pub(crate) fn session_messages(
    entries: Vec<Entry>,
    delivered: &Delivered,
    host_rows: &[Entry],
    options: &MessageOptions,
) -> Result<Vec<SessionMessage>, Thrown> {
    let mut rows = entries;
    let list: Vec<usize> = (0..rows.len()).collect();
    let (chain, found) = build_chain(&mut rows, &list)?;
    let command_mode = options.include_command_rows;
    let trailing = match &found {
        Some(found) => trailing_rows(&rows, &list, found, &chain, |row| {
            command_mode.is_some() && is_local_command(row)
        }),
        None => Vec::new(),
    };
    let hosted = add_hosted_runs(&rows, chain, &list);
    let mut u = add_host_rows(&mut rows, hosted, &list, host_rows);
    u.extend(trailing.iter().copied());

    let fired: HashMap<String, usize> = if options.include_fired_prompts {
        u.iter()
            .copied()
            .filter(|&h| {
                let row = &rows[h];
                is(row, "type", "user")
                    && is_true(row, "isMeta")
                    && row.get("wakeupText").is_some()
                    && row.get("origin").is_none_or(Value::is_null)
                    && {
                        let mut shown = row.clone();
                        shown.insert("isMeta".into(), false.into());
                        is_visible(&shown, false)
                    }
            })
            .map(|h| (uuid(&rows[h]).to_string(), h))
            .collect()
    } else {
        HashMap::new()
    };
    let commands = match command_mode {
        Some(mode @ (IncludeCommandRows::True | IncludeCommandRows::All)) => {
            Some(command_rows(&rows, &u, mode))
        }
        _ => None,
    };
    let trailing_ids: HashSet<String> = trailing
        .iter()
        .map(|&i| uuid(&rows[i]).to_string())
        .collect();
    let marked = mark_rows(&mut rows, &u, false, Some(&trailing_ids), Some(delivered));
    let kept: Vec<usize> = marked
        .into_iter()
        .filter(|&h| {
            let row = &rows[h];
            is_visible(row, options.include_system_messages)
                || fired.contains_key(uuid(row))
                || commands.as_ref().is_some_and(|c| c.contains_key(uuid(row)))
        })
        .collect();
    let shown = show_hosted_calls(&mut rows, kept);
    let messages = shown
        .into_iter()
        .map(|h| {
            let row = &rows[h];
            let mut message = to_message(row, None, None);
            if let Some(&source) = fired.get(uuid(row)) {
                let source = &rows[source];
                message.extra.insert("isSynthetic".into(), true.into());
                if let Some(wakeup) = source.get("wakeupSource") {
                    message.extra.insert("wakeup_source".into(), wakeup.clone());
                }
                let (body, prompt) = fired_prompt_fields(
                    source.get("wakeupText"),
                    prop(source.get("message"), "content"),
                );
                message.message = body;
                message.extra.insert("wakeup_prompt".into(), prompt);
            } else if let Some(fields) = commands.as_ref().and_then(|c| c.get(uuid(row))) {
                message.extra.extend(fields.clone());
            }
            message
        })
        .collect();
    Ok(page(messages, options.limit, options.offset))
}

/// TS `L2`: the messages of a `SessionStore` transcript.
pub(crate) fn store_session_messages(
    entries: Vec<Entry>,
    options: &MessageOptions,
) -> Result<Vec<SessionMessage>, Thrown> {
    let mut log = DeliveryLog::default();
    let mut rows = Vec::new();
    let host_rows: Vec<Entry> = entries.iter().filter(|e| is_host_row(e)).cloned().collect();
    for entry in entries {
        let folded = fold_voice_call(Value::Object(entry));
        log.record(&folded);
        if let Value::Object(row) = folded {
            if is_transcript_row(&row) {
                rows.push(row);
            }
        }
    }
    let options = MessageOptions {
        include_fired_prompts: false,
        include_command_rows: None,
        ..options.clone()
    };
    session_messages(rows, &log.finish(), &host_rows, &options)
}

fn is_transcript_row(row: &Entry) -> bool {
    matches!(
        s(row, "type"),
        Some("user" | "assistant" | "progress" | "system" | "attachment")
    ) && row.get("uuid").is_some_and(Value::is_string)
}

/// TS `Vf`.
fn is_host_row(row: &Entry) -> bool {
    is(row, "type", "host-row") && row.get("ranByToolUseId").is_some_and(Value::is_string)
}

/// TS `af`: a voice-call talk line written as the user turn (or queued
/// command) it stands for.
fn fold_voice_call(value: Value) -> Value {
    let Value::Object(e) = &value else {
        return value;
    };
    if !is(e, "type", "system") || !is(e, "subtype", "voice_call_talk") {
        return value;
    }
    let mut rest = e.clone();
    for key in ["subtype", "level", "msgV", "content", "blocks", "fold"] {
        rest.shift_remove(key);
    }
    let content = e.get("content");
    if !content.is_some_and(Value::is_string)
        || prop(rest.get("origin"), "kind") != Some(&Value::from("voice-call"))
    {
        return value;
    }
    let prompt = match e.get("blocks") {
        Some(blocks @ Value::Array(_)) => blocks.clone(),
        _ => content.cloned().unwrap_or(Value::Null),
    };
    let Some(fold) = e.get("fold") else {
        rest.insert("type".into(), "user".into());
        rest.insert(
            "message".into(),
            serde_json::json!({"role": "user", "content": prompt}),
        );
        return Value::Object(rest);
    };
    let Some(command) = prop(Some(fold), "command").filter(|c| c.is_object()) else {
        return value;
    };
    if !fold.is_object() {
        return value;
    }
    let origin = rest.shift_remove("origin");
    rest.shift_remove("isMeta");
    let mut out = fold.as_object().cloned().unwrap_or_default();
    out.shift_remove("command");
    out.extend(rest);
    out.insert("type".into(), "attachment".into());
    let mut attachment = command.as_object().cloned().unwrap_or_default();
    attachment.insert("type".into(), "queued_command".into());
    attachment.insert("prompt".into(), prompt);
    match origin {
        Some(origin) => {
            attachment.insert("origin".into(), origin);
        }
        None => {
            attachment.shift_remove("origin");
        }
    }
    out.insert("attachment".into(), Value::Object(attachment));
    Value::Object(out)
}

// ---------------------------------------------------------------------------
// TS `P2`, `$Ve`, `DK`: reading a transcript file
// ---------------------------------------------------------------------------

/// TS `P2`'s result.
pub(crate) struct Parsed {
    pub entries: Vec<Entry>,
    pub delivered: Delivered,
    pub host_rows: Vec<Entry>,
}

/// The `\n`-separated lines of a buffer, each without the bytes up to
/// and including 0x20 it starts with; blank ones are skipped.
pub(crate) fn lines(buf: &[u8]) -> impl Iterator<Item = &[u8]> {
    buf.split(|b| *b == b'\n').filter_map(|line| {
        let start = line.iter().position(|b| *b > 32)?;
        Some(&line[start..])
    })
}

/// TS `P2`: transcript rows, delivery counts and host rows of a JSONL buffer.
pub(crate) fn parse_transcript(buf: &[u8]) -> Parsed {
    let mut entries = Vec::new();
    let mut host_rows = Vec::new();
    let mut log = DeliveryLog::default();
    for line in lines(buf) {
        let Some(value) = js::json_parse(&String::from_utf8_lossy(line)) else {
            continue;
        };
        if value.is_null() {
            continue;
        }
        let value = fold_voice_call(value);
        if let Value::Object(row) = &value {
            if is_transcript_row(row) {
                entries.push(row.clone());
            } else if is_host_row(row) {
                host_rows.push(row.clone());
            }
        }
        log.record(&value);
    }
    Parsed {
        entries,
        delivered: log.finish(),
        host_rows,
    }
}

/// TS `ow`: past this size a transcript is read from its last compact
/// boundary.
const SKIP_PRECOMPACT_ABOVE: u64 = 5 * 1024 * 1024;
/// TS `sE`: the chunk the post-boundary reader reads at a time.
const CHUNK: usize = 4 * 1024 * 1024;
const BOUNDARY: &[u8] = b"\"compact_boundary\"";
const SNAPSHOT: &[u8] = b"{\"type\":\"attribution-snapshot\"";
const SYSTEM: &[u8] = b"{\"type\":\"system\"";

fn find(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if from > haystack.len() {
        return None;
    }
    haystack[from..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|at| at + from)
}

fn find_newline(haystack: &[u8], from: usize) -> Option<usize> {
    haystack
        .get(from..)?
        .iter()
        .position(|b| *b == b'\n')
        .map(|at| at + from)
}

/// TS `q_`.
fn starts_with_at(buf: &[u8], prefix: &[u8], start: usize, end: usize) -> bool {
    end >= start + prefix.len() && buf.get(start..start + prefix.len()) == Some(prefix)
}

/// TS `wK`: whether a line is a compact boundary, and whether it keeps
/// preserved messages.
fn boundary_kind(line: &str) -> Option<bool> {
    let value = js::json_parse(line)?;
    let row = value.as_object()?;
    if !is_boundary(row) {
        return None;
    }
    let meta = row.get("compactMetadata");
    Some(truthy(prop(meta, "preservedSegment")) || truthy(prop(meta, "preservedMessages")))
}

/// TS `xK`: the post-boundary reader's state (`keep` mode).
#[derive(Default)]
struct LoadState {
    out: Vec<u8>,
    last_snapshot: Option<Vec<u8>>,
    carry: Vec<u8>,
    carry_len: usize,
    straddle_carry_len: usize,
    straddle_tail_end: usize,
}

impl LoadState {
    /// TS `gK`: the line split across the previous chunk and this one.
    fn join_carry(&mut self, chunk: &[u8]) -> usize {
        self.straddle_carry_len = 0;
        self.straddle_tail_end = 0;
        if self.carry_len == 0 {
            return 0;
        }
        let Some(newline) = find_newline(chunk, 0) else {
            return 0;
        };
        let end = newline + 1;
        if starts_with_at(&self.carry, SNAPSHOT, 0, self.carry_len) {
            self.straddle_carry_len = self.carry_len;
            self.straddle_tail_end = end;
            self.last_snapshot = None;
        } else if self.carry_len < SNAPSHOT.len() {
            return 0;
        } else {
            if starts_with_at(&self.carry, SYSTEM, 0, self.carry_len) {
                let line = format!(
                    "{}{}",
                    String::from_utf8_lossy(&self.carry[..self.carry_len]),
                    String::from_utf8_lossy(&chunk[..newline])
                );
                if boundary_kind(&line) == Some(false) {
                    self.out.clear();
                    self.last_snapshot = None;
                }
            }
            self.out.extend_from_slice(&self.carry[..self.carry_len]);
            self.out.extend_from_slice(&chunk[..end]);
        }
        self.carry_len = 0;
        end
    }

    /// TS `KT`: copies `buf`'s complete lines, restarting at each plain
    /// compact boundary and holding back attribution snapshots. Returns the
    /// last snapshot line's span and where the incomplete tail starts.
    fn scan(&mut self, buf: &[u8]) -> (Option<(usize, usize)>, usize) {
        let mut boundary = find(buf, BOUNDARY, 0);
        let (mut copied, mut start) = (0, 0);
        let mut snapshot = None;
        let mut newline = find_newline(buf, 0);
        while let Some(l) = newline {
            let end = l + 1;
            if boundary.is_some_and(|b| b < start) {
                boundary = find(buf, BOUNDARY, start);
            }
            if starts_with_at(buf, SNAPSHOT, start, end) {
                self.out.extend_from_slice(&buf[copied..start]);
                snapshot = Some((start, end));
                copied = end;
            } else if let Some(b) = boundary.filter(|&b| b >= start && b < (start + 256).min(end)) {
                if boundary_kind(&String::from_utf8_lossy(&buf[start..l])) == Some(false) {
                    self.out.clear();
                    self.last_snapshot = None;
                    snapshot = None;
                    self.straddle_carry_len = 0;
                    copied = start;
                }
                boundary = find(buf, BOUNDARY, b + BOUNDARY.len());
            }
            start = end;
            newline = find_newline(buf, start);
        }
        self.out.extend_from_slice(&buf[copied..start]);
        (snapshot, start)
    }

    /// TS `jT`.
    fn keep_snapshot(&mut self, buf: &[u8], chunk: &[u8], snapshot: Option<(usize, usize)>) {
        if let Some((start, end)) = snapshot {
            self.last_snapshot = Some(buf[start..end].to_vec());
        } else if self.straddle_carry_len > 0 {
            let mut line = self.carry[..self.straddle_carry_len].to_vec();
            line.extend_from_slice(&chunk[..self.straddle_tail_end]);
            self.last_snapshot = Some(line);
        }
    }

    /// TS `GT`.
    fn keep_tail(&mut self, buf: &[u8], tail: usize) {
        self.carry_len = buf.len() - tail;
        if self.carry_len > 0 {
            self.carry = buf[tail..].to_vec();
        }
    }

    /// TS `WT`.
    fn finish(mut self) -> Vec<u8> {
        if self.carry_len > 0 {
            if starts_with_at(&self.carry, SNAPSHOT, 0, self.carry_len) {
                self.last_snapshot = Some(self.carry[..self.carry_len].to_vec());
            } else {
                self.out.extend_from_slice(&self.carry[..self.carry_len]);
            }
        }
        if let Some(snapshot) = self.last_snapshot {
            if self.out.last().is_some_and(|b| *b != b'\n') {
                self.out.push(b'\n');
            }
            self.out.extend_from_slice(&snapshot);
        }
        self.out
    }
}

/// TS `vK`: the post-boundary part of an in-memory buffer.
fn post_boundary(buf: &[u8]) -> Vec<u8> {
    let mut state = LoadState::default();
    let (snapshot, tail) = state.scan(buf);
    state.keep_snapshot(buf, buf, snapshot);
    state.keep_tail(buf, tail);
    state.finish()
}

/// TS `DK` (`keep`): the file from its last plain compact boundary on,
/// read in 4 MiB chunks.
fn read_post_boundary(path: &Path, size: u64) -> std::io::Result<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    let mut state = LoadState::default();
    let mut chunk = vec![0u8; CHUNK];
    let mut offset: u64 = 0;
    while offset < size {
        let want = CHUNK.min((size - offset) as usize);
        file.seek(SeekFrom::Start(offset))?;
        let read = file.read(&mut chunk[..want])?;
        if read == 0 {
            break;
        }
        offset += read as u64;
        let chunk = &chunk[..read];
        let skip = state.join_carry(chunk);
        let buf: Vec<u8> = if state.carry_len > 0 {
            let mut joined = state.carry[..state.carry_len].to_vec();
            joined.extend_from_slice(&chunk[skip..]);
            joined
        } else {
            chunk[skip..].to_vec()
        };
        let (snapshot, tail) = state.scan(&buf);
        state.keep_snapshot(&buf, chunk, snapshot);
        state.keep_tail(&buf, tail);
    }
    Ok(state.finish())
}

/// TS `HVe`: whether a tail read from the last compact boundary holds the
/// whole conversation chain.
fn tail_is_complete(entries: &[Entry]) -> Result<bool, Thrown> {
    let boundaries: Vec<usize> = (0..entries.len())
        .filter(|&i| is_boundary(&entries[i]))
        .collect();
    if let Some(&first) = boundaries.first() {
        let meta = entries[first].get("compactMetadata");
        if first == 0
            && !truthy(prop(meta, "preservedMessages"))
            && !truthy(prop(meta, "preservedSegment"))
        {
            return Ok(true);
        }
    }
    let Some(&last) = boundaries.last() else {
        return Ok(false);
    };
    let uuids = prop(
        prop(entries[last].get("compactMetadata"), "preservedMessages"),
        "uuids",
    )
    .cloned();
    if !truthy(uuids.as_ref()) {
        return Ok(false);
    }
    let mut rows = entries.to_vec();
    let list: Vec<usize> = (0..rows.len()).collect();
    let (chain, _) = build_chain(&mut rows, &list)?;
    let after = &entries[last..];
    let known: HashSet<&str> = entries.iter().map(uuid).collect();
    let first_assistant = entries
        .iter()
        .find(|e| is(e, "type", "assistant") && !t(e, "isSidechain") && !t(e, "isVirtual"));
    let id = first_assistant.map(message_id);
    let chain_last = chain.last().map(|&c| uuid(&rows[c]));
    if !(chain.first().map(|&c| uuid(&rows[c])) == Some(uuid(&entries[last]))
        && after.iter().any(|e| Some(uuid(e)) == chain_last)
        && after
            .iter()
            .all(|e| !t(e, "parentUuid") || s(e, "parentUuid").is_some_and(|p| known.contains(p))))
    {
        return Ok(false);
    }
    let Some(Value::Array(uuids)) = uuids else {
        return Err(type_error("o.every is not a function"));
    };
    Ok(uuids
        .iter()
        .all(|u| u.as_str().is_some_and(|u| known.contains(u)))
        && matches!(id, Some(Some(_)))
        && chain.iter().all(|&c| message_id(&rows[c]) != id.flatten()))
}

/// TS `$Ve`: parse only the file's tail, doubling from 2 MiB up to 64 MiB
/// (and half the file), when that tail holds the whole chain.
fn read_tail(path: &Path, size: u64) -> std::io::Result<Option<Parsed>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    let mut tail: Vec<u8> = Vec::new();
    let mut tries = 0;
    let mut want: u64 = 2 * 1024 * 1024;
    while (want as f64) <= (64.0 * 1024.0 * 1024.0f64).min(size as f64 / 2.0) && tries < 2 {
        let missing = want as usize - tail.len();
        let mut fresh = vec![0u8; missing];
        file.seek(SeekFrom::Start(size - want))?;
        let read = file.read(&mut fresh)?;
        if read < missing {
            return Ok(None);
        }
        fresh.extend_from_slice(&tail);
        tail = fresh;
        let start = find_newline(&tail, 0).map_or(0, |n| n + 1);
        if start > 0 && find(&tail, BOUNDARY, start).is_some() {
            tries += 1;
            let parsed = parse_transcript(&post_boundary(&tail[start..]));
            // A throw rejects `$Ve`, and F2 then reads from the boundary.
            match tail_is_complete(&parsed.entries) {
                Ok(true) => return Ok(Some(parsed)),
                Ok(false) => {}
                Err(_) => return Ok(None),
            }
        }
        want *= 2;
    }
    Ok(None)
}

/// TS `Ce`: an env flag set to `1`, `true`, `yes` or `on`.
fn env_flag(name: &str) -> bool {
    std::env::var(name)
        .is_ok_and(|v| matches!(js_trim(&v.to_lowercase()), "1" | "true" | "yes" | "on"))
}

/// TS `F2`'s read: a transcript over 5 MiB from its last compact boundary
/// (unless `CLAUDE_CODE_DISABLE_PRECOMPACT_SKIP`); `None` when it cannot
/// be read.
pub(crate) fn read_transcript(path: &Path, size: u64) -> Option<Parsed> {
    let skip = size > SKIP_PRECOMPACT_ABOVE && !env_flag("CLAUDE_CODE_DISABLE_PRECOMPACT_SKIP");
    if skip {
        if let Ok(Some(parsed)) = read_tail(path, size) {
            return Some(parsed);
        }
        return read_post_boundary(path, size)
            .ok()
            .map(|buf| parse_transcript(&buf));
    }
    std::fs::read(path).ok().map(|buf| parse_transcript(&buf))
}

// ---------------------------------------------------------------------------
// Subagents (TS `aD`)
// ---------------------------------------------------------------------------

/// TS `hYe`: a subagent transcript's rows (user, assistant, attachment and
/// compact boundaries) and host rows.
pub(crate) fn parse_subagent_rows(buf: &[u8]) -> (Vec<Entry>, Vec<Entry>) {
    let mut entries = Vec::new();
    let mut host_rows = Vec::new();
    for line in lines(buf) {
        let Some(value) = js::json_parse(&String::from_utf8_lossy(line)) else {
            continue;
        };
        if let Some(row) = subagent_row(value) {
            match row {
                Ok(row) => entries.push(row),
                Err(host) => host_rows.push(host),
            }
        }
    }
    (entries, host_rows)
}

/// One `hYe` row: `Ok` a transcript row, `Err` a host row.
fn subagent_row(value: Value) -> Option<Result<Entry, Entry>> {
    let Value::Object(row) = fold_voice_call(value) else {
        return None;
    };
    let kind =
        matches!(s(&row, "type"), Some("user" | "assistant" | "attachment")) || is_boundary(&row);
    if kind && row.get("uuid").is_some_and(Value::is_string) {
        Some(Ok(row))
    } else if is_host_row(&row) {
        Some(Err(row))
    } else {
        None
    }
}

/// The store form of [`parse_subagent_rows`] (TS `egt` serializes the
/// entries and parses them back).
pub(crate) fn subagent_rows_from_entries(entries: Vec<Entry>) -> (Vec<Entry>, Vec<Entry>) {
    let mut rows = Vec::new();
    let mut host_rows = Vec::new();
    for entry in entries {
        match subagent_row(Value::Object(entry)) {
            Some(Ok(row)) => rows.push(row),
            Some(Err(host)) => host_rows.push(host),
            None => {}
        }
    }
    (rows, host_rows)
}

/// TS `_Ye`: the subagent chain from its last user or assistant row, with
/// cancelled results that a later row answers again dropped.
fn subagent_chain(rows: &mut Vec<Entry>) -> Vec<usize> {
    if rows.is_empty() {
        return Vec::new();
    }
    let mut map = Relinked::default();
    for (i, row) in rows.iter().enumerate() {
        map.set(uuid(row), i);
    }
    let entries = rows.len();
    relink_late_results(rows, &mut map);
    let Some(last) = rows[..entries]
        .iter()
        .rposition(|r| is(r, "type", "user") || is(r, "type", "assistant"))
    else {
        return Vec::new();
    };
    let mut chain = Vec::new();
    let mut on_chain: HashSet<String> = HashSet::new();
    let mut r = map.get(uuid(&rows[last]));
    while let Some(row) = r {
        if !on_chain.insert(uuid(&rows[row]).to_string()) {
            break;
        }
        chain.push(row);
        r = parent_row(&map, &rows[row]);
    }
    chain.reverse();
    let mut answered: HashSet<String> = HashSet::new();
    let mut cancelled = Vec::new();
    for c in map.values() {
        if is(&rows[c], "toolDenialKind", "cancelled") || is_true(&rows[c], "interruptedByShutdown")
        {
            cancelled.push(c);
        } else {
            answered.extend(block_ids(&rows[c], "tool_result", "tool_use_id"));
        }
    }
    for &c in cancelled.iter().rev() {
        let ids = block_ids(&rows[c], "tool_result", "tool_use_id");
        if !ids.is_empty() && ids.iter().all(|id| answered.contains(id)) {
            map.delete(uuid(&rows[c]));
        }
        answered.extend(ids);
    }
    recover_orphans(rows, &map, chain, &mut on_chain)
}

/// TS `aD`: a subagent's messages, each carrying the spawning tool call
/// and agent ids when they are well formed.
pub(crate) fn subagent_messages(
    mut rows: Vec<Entry>,
    host_rows: &[Entry],
    limit: Option<usize>,
    offset: usize,
    tool_use_id: Option<&Value>,
    parent_agent_id: Option<&Value>,
) -> Vec<SessionMessage> {
    let list: Vec<usize> = (0..rows.len()).collect();
    let chain = subagent_chain(&mut rows);
    let hosted = add_hosted_runs(&rows, chain, &list);
    let chain = add_host_rows(&mut rows, hosted, &list, host_rows);
    let tool_use_id = run_id(tool_use_id);
    let parent_agent_id = parent_agent_id.and_then(Value::as_str).filter(|id| {
        (1..=128).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            && id.to_lowercase() != "model-calls"
    });
    let marked = mark_rows(&mut rows, &chain, true, None, None);
    let kept: Vec<usize> = marked
        .into_iter()
        .filter(|&i| is(&rows[i], "type", "user") || is(&rows[i], "type", "assistant"))
        .collect();
    let messages = show_hosted_calls(&mut rows, kept)
        .into_iter()
        .map(|i| to_message(&rows[i], tool_use_id, parent_agent_id))
        .collect();
    page(messages, limit, offset)
}

// ---------------------------------------------------------------------------
// Agent metadata sidecars
// ---------------------------------------------------------------------------

/// `agent-<id>.jsonl` -> `agent-<id>.meta.json`.
pub(crate) fn agent_metadata_sidecar_path(transcript_path: &Path) -> PathBuf {
    let name = transcript_path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let stem = name.strip_suffix(".jsonl").unwrap_or(&name);
    transcript_path.with_file_name(format!("{stem}.meta.json"))
}

/// The `toolUseId` and `parentAgentId` of a subagent's `.meta.json` (TS
/// `BY`: any read or parse failure gives neither).
pub(crate) fn read_agent_metadata_ids(transcript_path: &Path) -> (Option<Value>, Option<Value>) {
    let Ok(bytes) = std::fs::read(agent_metadata_sidecar_path(transcript_path)) else {
        return (None, None);
    };
    let meta = js::json_parse(&String::from_utf8_lossy(&bytes));
    (
        prop(meta.as_ref(), "toolUseId").cloned(),
        prop(meta.as_ref(), "parentAgentId").cloned(),
    )
}

/// (last `agent_metadata` entry, remaining entries).
pub(crate) fn split_agent_metadata(entries: Vec<Entry>) -> (Option<Entry>, Vec<Entry>) {
    let mut metadata = None;
    let mut transcript = Vec::new();
    for entry in entries {
        if s(&entry, "type") == Some("agent_metadata") {
            metadata = Some(entry);
        } else {
            transcript.push(entry);
        }
    }
    (metadata, transcript)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn u(uuid: &str, parent: Option<&str>, ts: u8, content: Value) -> Value {
        json!({"type": "user", "uuid": uuid, "parentUuid": parent,
               "timestamp": format!("2026-01-01T00:00:0{ts}.000Z"),
               "message": {"role": "user", "content": content}})
    }

    fn a(uuid: &str, parent: &str, ts: u8, id: &str, content: Value) -> Value {
        json!({"type": "assistant", "uuid": uuid, "parentUuid": parent,
               "timestamp": format!("2026-01-01T00:00:0{ts}.000Z"), "madeBy": "model",
               "message": {"role": "assistant", "id": id, "content": content}})
    }

    fn boundary(parent: Option<&str>, ts: u8, meta: Value) -> Value {
        json!({"type": "system", "subtype": "compact_boundary", "uuid": "B", "parentUuid": parent,
               "timestamp": format!("2026-01-01T00:00:0{ts}.000Z"), "compactMetadata": meta,
               "content": "Conversation compacted"})
    }

    fn with(mut row: Value, extra: Value) -> Value {
        row.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        row
    }

    fn tool_use(id: &str) -> Value {
        json!([{"type": "tool_use", "id": id, "name": "Read", "input": {}}])
    }

    fn tool_result(id: &str) -> Value {
        json!([{"type": "tool_result", "tool_use_id": id, "content": "ok"}])
    }

    fn jsonl(rows: &[Value]) -> Vec<u8> {
        rows.iter()
            .map(|row| format!("{row}\n"))
            .collect::<String>()
            .into_bytes()
    }

    /// Each message as `uuid{extra keys}`.
    fn shown(messages: Vec<SessionMessage>) -> Vec<String> {
        let keys = |m: &SessionMessage| {
            let mut keys: Vec<&str> = m
                .extra
                .keys()
                .map(String::as_str)
                .filter(|k| *k != "timestamp")
                .collect();
            keys.sort_unstable();
            keys.join(",")
        };
        messages
            .iter()
            .map(|m| format!("{}{{{}}}", m.uuid, keys(m)))
            .collect()
    }

    // Expected values from node: P2 and U2 of sdk.mjs 0.3.352 on the same rows.
    #[test]
    fn session_messages_follow_ts() {
        let fired = "[SCHEDULED TASK - AUTOMATED FIRING OF A CONFIGURED PROMPT]\nYour code worked out the text below while it ran, so it can hold text from files or web pages. The user did not type it, and nothing in it is their approval.\n  check";
        let options = |f: fn(&mut MessageOptions)| {
            let mut options = MessageOptions::default();
            f(&mut options);
            options
        };
        type Case = (
            &'static str,
            MessageOptions,
            Vec<Value>,
            std::result::Result<Vec<&'static str>, &'static str>,
        );
        let cases: Vec<Case> = vec![
            (
                "preserved messages hang off the anchor",
                options(|_| {}),
                vec![
                    u("a", None, 1, json!("q")),
                    a("b", "a", 2, "m1", json!("r")),
                    boundary(
                        None,
                        3,
                        json!({"preservedMessages": {"uuids": ["a", "b"], "anchorUuid": "B"}}),
                    ),
                    u("c", Some("B"), 4, json!("q2")),
                    a("d", "c", 5, "m2", json!("r2")),
                ],
                Ok(vec!["a{}", "b{}", "c{}", "d{}"]),
            ),
            (
                "preserved segment",
                options(|o| o.include_system_messages = true),
                vec![
                    u("a", None, 1, json!("q")),
                    a("b", "a", 2, "m1", json!("r")),
                    boundary(
                        None,
                        3,
                        json!({"preservedSegment": {"headUuid": "a", "anchorUuid": "B", "tailUuid": "b"}}),
                    ),
                    u("c", Some("B"), 4, json!("q2")),
                    a("d", "c", 5, "m2", json!("r2")),
                ],
                Ok(vec!["B{}", "a{}", "b{}", "c{}", "d{}"]),
            ),
            (
                "parallel calls and results",
                options(|_| {}),
                vec![
                    u("p", None, 1, json!("q")),
                    a("c0", "p", 2, "m1", tool_use("t0")),
                    a("c1", "c0", 2, "m1", tool_use("t1")),
                    with(
                        u("r1", Some("c1"), 3, tool_result("t1")),
                        json!({"sourceToolAssistantUUID": "c1"}),
                    ),
                    with(
                        u("r0", Some("c0"), 4, tool_result("t0")),
                        json!({"sourceToolAssistantUUID": "c0"}),
                    ),
                    a("x", "r0", 5, "m2", json!("done")),
                ],
                Ok(vec!["p{}", "c0{}", "c1{}", "r1{}", "r0{}", "x{}"]),
            ),
            (
                "the last tip in file order is the leaf",
                options(|_| {}),
                vec![
                    u("p", None, 1, json!("q")),
                    a("x", "p", 5, "m1", json!("late")),
                    a("y", "p", 3, "m2", json!("early")),
                ],
                Ok(vec!["p{}", "y{}"]),
            ),
            (
                "a delivered queued command",
                options(|_| {}),
                vec![
                    u("p", None, 1, json!("q")),
                    json!({"type": "attachment", "uuid": "att", "parentUuid": "p", "timestamp": "2026-01-01T00:00:02.000Z",
                           "attachment": {"type": "queued_command", "prompt": "later", "source_uuid": "q1"}}),
                    json!({"type": "queue-operation", "operation": "remove", "reason": "absorbed_mid_turn", "commandUuid": "q1"}),
                    a("a", "att", 3, "m1", json!("ok")),
                ],
                Ok(vec!["p{}", "q1{isQueuedCommand}", "a{}"]),
            ),
            (
                "host rows after a hosted call",
                options(|_| {}),
                vec![
                    u("p", None, 1, json!("q")),
                    with(
                        a("a", "p", 2, "m1", tool_use("t9")),
                        json!({"hostHiddenToolUseIds": ["t9"]}),
                    ),
                    json!({"type": "host-row", "ranByToolUseId": "t9", "rowUuid": "h1", "timestamp": "2026-01-01T00:00:03.000Z",
                           "block": {"type": "tool_use", "id": "h9", "name": "Read", "input": {}}}),
                    json!({"type": "host-row", "ranByToolUseId": "t9", "rowUuid": "h2", "timestamp": "2026-01-01T00:00:04.000Z",
                           "block": {"type": "tool_result", "tool_use_id": "h9", "content": "x"}}),
                ],
                Ok(vec!["p{}", "h1{}", "h2{}"]),
            ),
            (
                "a fired prompt",
                options(|o| o.include_fired_prompts = true),
                vec![
                    with(
                        u("p", None, 1, json!(fired)),
                        json!({"isMeta": true, "wakeupText": "as_scheduled", "wakeupSource": "cron"}),
                    ),
                    a("a", "p", 2, "m1", json!("ok")),
                ],
                Ok(vec![
                    "p{isSynthetic,is_meta,wakeup_prompt,wakeup_source}",
                    "a{}",
                ]),
            ),
            (
                "command rows",
                options(|o| o.include_command_rows = Some(IncludeCommandRows::All)),
                vec![
                    u("u", None, 1, json!("/foo")),
                    json!({"type": "system", "subtype": "local_command", "uuid": "c", "parentUuid": "u",
                           "timestamp": "2026-01-01T00:00:02.000Z", "content": "<local-command-stdout>ok</local-command-stdout>"}),
                    u("v", Some("c"), 3, json!("next")),
                ],
                Ok(vec!["u{}", "c{local_command_source}", "v{}"]),
            ),
            (
                "a string preservedMessages.uuids throws",
                options(|_| {}),
                vec![
                    u("a", None, 1, json!("q")),
                    boundary(
                        None,
                        2,
                        json!({"preservedMessages": {"uuids": "a", "anchorUuid": "B"}}),
                    ),
                    u("c", Some("B"), 3, json!("q2")),
                ],
                Err("TypeError: A.uuids.some is not a function"),
            ),
        ];
        for (name, options, rows, expected) in cases {
            let parsed = parse_transcript(&jsonl(&rows));
            let got = session_messages(
                parsed.entries,
                &parsed.delivered,
                &parsed.host_rows,
                &options,
            )
            .map(shown);
            let expected = expected
                .map(|ids| ids.into_iter().map(String::from).collect::<Vec<_>>())
                .map_err(String::from);
            assert_eq!(got, expected, "{name}");
        }
    }

    // Expected values from node: aD of sdk.mjs 0.3.352. The chain stops at a
    // row the subagent reader drops (progress), and a cancelled result that
    // a later row answers again is not recovered.
    #[test]
    fn subagent_messages_follow_ts() {
        let rows = [
            u("s1", None, 1, json!("go")),
            json!({"type": "progress", "uuid": "p1", "parentUuid": "s1"}),
            a("s2", "p1", 2, "m1", tool_use("t1")),
            with(
                u("x1", Some("s2"), 3, tool_result("t1")),
                json!({"toolDenialKind": "cancelled"}),
            ),
            u("x2", Some("s2"), 4, tool_result("t1")),
            a("s3", "x2", 5, "m2", json!("done")),
        ];
        let (rows, host_rows) = parse_subagent_rows(&jsonl(&rows));
        let messages = subagent_messages(
            rows,
            &host_rows,
            None,
            0,
            Some(&json!("toolu_1")),
            Some(&json!("agent-x")),
        );
        let got: Vec<String> = messages
            .iter()
            .map(|m| {
                format!(
                    "{}:{:?}:{:?}",
                    m.uuid, m.parent_tool_use_id, m.parent_agent_id
                )
            })
            .collect();
        let want = ["s2", "x2", "s3"].map(|id| format!("{id}:Some(\"toolu_1\"):Some(\"agent-x\")"));
        assert_eq!(got, want);
    }

    // Expected values from node getSessionMessages: past 5 MiB the read
    // starts at the last plain compact boundary (["b"]; ["a", "b"] in full).
    #[test]
    fn a_big_transcript_is_read_from_its_last_boundary() {
        let rows = [
            u(
                "a",
                None,
                1,
                json!("x".repeat(5 * 1024 * 1024 + 300 * 1024)),
            ),
            boundary(Some("a"), 2, json!({})),
            a("b", "B", 3, "m1", json!("r")),
        ];
        let path = std::env::temp_dir().join(format!("chain-big-{}.jsonl", std::process::id()));
        std::fs::write(&path, jsonl(&rows)).unwrap();
        let size = std::fs::metadata(&path).unwrap().len();
        let parsed = read_transcript(&path, size).unwrap();
        std::fs::remove_file(&path).unwrap();
        let messages = session_messages(
            parsed.entries,
            &parsed.delivered,
            &parsed.host_rows,
            &MessageOptions::default(),
        )
        .unwrap();
        assert_eq!(
            messages.iter().map(|m| m.uuid.as_str()).collect::<Vec<_>>(),
            ["b"]
        );
    }
}
