//! Alpha: TS `copyTranscriptForFork` and `copySubagentsForFork` (0.3.358).

use crate::error::{ClaudeSDKError, Result};
use crate::sessions::fork_core::is_session_mark;
use crate::sessions::js::{
    json_parse_keeping, json_stringify_keeping, strict_eq, to_string, truthy, Key,
};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::io::Read;
use std::path::{Path, PathBuf};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, BufWriter};

type Entry = Map<String, Value>;

/// TS `ForkCopyOptions`.
#[derive(Debug, Clone, Default)]
pub struct ForkCopyOptions {
    /// The fork's session id.
    pub session_id: Option<String>,
    /// The uuid of the first message to leave out.
    pub before: Option<String>,
    /// Just the start of the copy, to show and not to resume.
    pub end_at_cut: bool,
    pub without_names: bool,
    /// The source's plan name, and that of the caller's copy.
    pub plan: Option<ForkCopyPlan>,
}

/// TS `ForkCopyOptions.plan`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForkCopyPlan {
    pub from: String,
    pub to: String,
}

/// TS `ForkCopyResult`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ForkCopyResult {
    pub was_cut: bool,
    /// Text from the transcript: show it, never open it.
    pub left_worktree: Option<String>,
}

/// One set of copy options: the caller's, or a `fork-request` row's.
struct CopyRequest {
    before: Option<String>,
    without_names: bool,
    plan: Option<ForkCopyPlan>,
}

/// A JS `Set` / `Map` key: objects and arrays are never the same object.
fn key(value: Option<&Value>) -> Option<Key> {
    Key::of(value)
}

/// TS `kp`: the line from `start` as a JSON object.
fn parse_at(line: &[u8], start: usize) -> Option<Entry> {
    match json_parse_keeping(&String::from_utf8_lossy(&line[start.min(line.len())..])) {
        Some(Value::Object(row)) => Some(row),
        _ => None,
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

fn row_line(row: Entry) -> Vec<u8> {
    let mut line = json_stringify_keeping(&Value::Object(row)).into_bytes();
    line.push(b'\n');
    line
}

/// `row` with `key` set, or left out for `undefined` (`{...row, key}`).
fn with(mut row: Entry, name: &str, value: Option<Value>) -> Entry {
    match value {
        Some(value) => {
            row.insert(name.into(), value);
        }
        None => {
            row.shift_remove(name);
        }
    }
    row
}

/// TS `NSt`: the last `"slug":<from>` renamed to `<to>`.
fn rename_plan(line: Vec<u8>, plan: Option<&ForkCopyPlan>) -> Vec<u8> {
    let Some(plan) = plan else {
        return line;
    };
    let slug = |name: &str| format!("\"slug\":{}", json_stringify_keeping(&json!(name)));
    let from = slug(&plan.from).into_bytes();
    let Some(at) = line.windows(from.len()).rposition(|w| w == from.as_slice()) else {
        return line;
    };
    [
        &line[..at],
        slug(&plan.to).as_bytes(),
        &line[at + from.len()..],
    ]
    .concat()
}

/// TS `LSt`: an empty `cowork_memory_context` attachment row.
fn empty_memory_context(line: &[u8], start: usize) -> Option<Entry> {
    if !contains(line, b"\"cowork_memory_context\"") {
        return None;
    }
    let row = parse_at(line, start)?;
    let attachment = row.get("attachment").and_then(Value::as_object);
    let field = |name| attachment.and_then(|a| a.get(name));
    (field("type") == Some(&json!("cowork_memory_context"))
        && field("content") == Some(&Value::Null)
        && !truthy(field("anchor")))
    .then_some(row)
}

/// A JS `Set` of session ids, in insertion order.
#[derive(Default)]
struct Sessions(Vec<Option<Value>>);

impl Sessions {
    fn has(&self, id: Option<&Value>) -> bool {
        key(id).is_some_and(|k| self.0.iter().any(|v| key(v.as_ref()).as_ref() == Some(&k)))
    }
    fn add(&mut self, id: Option<&Value>) {
        if !self.has(id) {
            self.0.push(id.cloned());
        }
    }
}

/// Copy a session's transcript into the transcript of a fork, and end
/// `destination` (TS `copyTranscriptForFork`). Unlike
/// [`fork_session`](crate::sessions::fork_session), messages keep their
/// UUIDs and the caller opens both files.
pub async fn copy_transcript_for_fork<R, W>(
    source: R,
    destination: W,
    options: &ForkCopyOptions,
) -> Result<ForkCopyResult>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    const TRANSCRIPT: &str = "{\"parentUuid\":";
    let mut out = BufWriter::new(destination);
    let mut lines = BufReader::new(source);
    let mut result = ForkCopyResult::default();
    let mut requests = vec![CopyRequest {
        before: options.before.clone(),
        without_names: options.without_names,
        plan: options.plan.clone(),
    }];
    let mut at_head = true;
    // TS `s`: a new conversation started after the cut.
    let mut restarted = false;
    // TS `i`: session marks to repeat for each session, by their text.
    let mut marks: Vec<(String, Entry, bool)> = Vec::new();
    let mut sessions = Sessions::default();
    // TS `l`: each message's last prompt.
    let mut leaves: HashMap<Key, Option<Value>> = HashMap::new();
    let mut leaf: Option<Value> = Some(Value::Null);
    let mut last_message: Vec<u8> = b"\n".to_vec();
    // TS `p`: the uuid and session the rows after the cut chain to.
    let mut cut: Option<(Option<Value>, Option<Value>)> = None;
    let leaf_of = |leaves: &HashMap<Key, Option<Value>>, id: Option<&Value>| {
        key(id).and_then(|k| leaves.get(&k).cloned()).flatten()
    };

    'lines: loop {
        let mut line = Vec::new();
        if lines.read_until(b'\n', &mut line).await? == 0 {
            break;
        }
        let start = line.iter().position(|b| *b != 0).unwrap_or(0);
        let head: String = line[start..].iter().take(64).map(|b| *b as char).collect();
        let ended = line.last() == Some(&b'\n');
        let row = if ended && head.starts_with(TRANSCRIPT) {
            None
        } else {
            parse_at(&line, start)
        };
        let ty: Option<String> = match row.as_ref().and_then(|r| r.get("type")) {
            Some(Value::String(t)) => Some(t.clone()),
            Some(Value::Null) | None => {
                static TYPE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
                TYPE.get_or_init(|| {
                    regex::Regex::new(r#"^\{"type":"([A-Za-z0-9_-]+)""#).expect("regex")
                })
                .captures(&head)
                .map(|c| c[1].to_string())
            }
            Some(_) => None,
        };
        let ty = ty.as_deref();
        if at_head && ty == Some("fork-request") {
            let Some(row) = row else {
                return Err(ClaudeSDKError::IO(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "The fork's copy of the conversation is damaged",
                )));
            };
            requests.insert(
                0,
                CopyRequest {
                    before: row.get("before").and_then(Value::as_str).map(String::from),
                    without_names: row.get("withoutNames") == Some(&Value::Bool(true)),
                    plan: row
                        .get("plan")
                        .and_then(Value::as_object)
                        .map(|x| ForkCopyPlan {
                            from: to_string(x.get("from")),
                            to: to_string(x.get("to")),
                        }),
                },
            );
            continue;
        }
        at_head = false;
        if !ended {
            if row.is_none() {
                break;
            }
            line.push(b'\n');
        }
        result.was_cut |= requests.iter().any(|r| {
            r.before.as_ref().is_some_and(|id| {
                ["\"uuid\":", "\"source_uuid\":", "\"mergedSendUuids\":["]
                    .iter()
                    .any(|field| contains(&line, format!("{field}\"{id}\"").as_bytes()))
            })
        });
        let parsed = if head.starts_with("{\"parentUuid\":null") {
            parse_at(&line, start)
        } else {
            row.clone()
        };
        let is_root = parsed.as_ref().is_some_and(|b| {
            b.get("parentUuid") == Some(&Value::Null)
                && !truthy(b.get("isSidechain"))
                && b.get("type") != Some(&json!("progress"))
                && b.get("subtype") != Some(&json!("compact_boundary"))
        });
        restarted |= result.was_cut
            && is_root
            && !sessions.has(parsed.as_ref().and_then(|b| b.get("sessionId")));
        if let Some(row) = row.as_ref().filter(|row| {
            ty != Some("relocated")
                && !(restarted && matches!(ty, Some("ended-by-model" | "memory-mode")))
                && is_session_mark(row)
        }) {
            let above = !result.was_cut;
            if above {
                sessions.add(row.get("sessionId"));
            }
            if !above || ty != Some("data-flow-records") {
                let text =
                    json_stringify_keeping(&Value::Object(with(row.clone(), "sessionId", None)));
                marks.retain(|(t, ..)| *t != text);
                marks.push((text, row.clone(), above));
            }
        }
        let mut write = Vec::new();
        if result.was_cut {
            if cut.is_none() {
                let next = parse_at(&line, start);
                let last = parse_at(&last_message, 0).unwrap_or_default();
                let (mut id, session) = (last.get("uuid").cloned(), last.get("sessionId").cloned());
                if let Some(parent) = next.as_ref().and_then(|n| n.get("parentUuid")) {
                    let prompt = if is_root && !restarted {
                        Some(Value::Null)
                    } else {
                        key(Some(parent))
                            .and_then(|k| leaves.get(&k).cloned())
                            .flatten()
                    };
                    if prompt.is_some() && !strict_eq(prompt.as_ref(), leaf.as_ref()) {
                        let leaf_uuid = if truthy(prompt.as_ref()) {
                            parent.clone()
                        } else {
                            prompt.clone().unwrap_or(Value::Null)
                        };
                        let mut row = json!({"type": "last-prompt", "leafUuid": leaf_uuid, "explicit": true, "rewound": true})
                            .as_object()
                            .cloned()
                            .unwrap_or_default();
                        row = with(row, "sessionId", session.clone());
                        write.extend(row_line(row));
                    }
                    id = if parent.is_null() {
                        next.as_ref()
                            .and_then(|n| n.get("logicalParentUuid"))
                            .cloned()
                    } else {
                        Some(parent.clone())
                    };
                }
                cut = Some((id, session));
            }
            if options.end_at_cut {
                out.write_all(&write).await?;
                break 'lines;
            }
            if let Some(memory) = empty_memory_context(&line, start) {
                let (id, session) = cut.clone().unwrap_or_default();
                let row = with(memory, "parentUuid", Some(id.unwrap_or(Value::Null)));
                let row = with(row, "sessionId", session.clone());
                let row = with(row, "slug", None);
                cut = Some((row.get("uuid").cloned(), session));
                write.extend(row_line(row));
            }
        } else if let Some(row) = row.as_ref().filter(|_| ty == Some("file-history-snapshot")) {
            // shortcut: a snapshot that is not an object copies as `{}`; the CLI writes objects.
            let snapshot = row
                .get("snapshot")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            let snapshot = with(snapshot, "trackedFileBackups", Some(json!({})));
            let snapshot = with(snapshot, "failedFirstBackups", None);
            write.extend(row_line(with(
                row.clone(),
                "snapshot",
                Some(Value::Object(snapshot)),
            )));
        } else if let Some(row) = row
            .as_ref()
            .filter(|r| ty == Some("bridge-session") && truthy(r.get("bridgeSessionId")))
        {
            write.extend(&line);
            let mut reset = Entry::new();
            reset.insert("type".into(), json!("bridge-session"));
            let reset = with(reset, "sessionId", row.get("sessionId").cloned());
            let mut reset = reset;
            reset.insert("bridgeSessionId".into(), json!(""));
            reset.insert("lastSequenceNum".into(), json!(0));
            write.extend(row_line(reset));
        } else if let Some(row) = row.as_ref().filter(|_| ty == Some("worktree-state")) {
            result.left_worktree = row
                .get("worktreeSession")
                .and_then(|w| w.get("worktreePath"))
                .and_then(Value::as_str)
                .map(String::from);
            write.extend(row_line(with(
                row.clone(),
                "worktreeSession",
                Some(Value::Null),
            )));
        } else if !matches!(
            ty,
            Some(
                "bridge-session"
                    | "worktree-state"
                    | "file-history-delta"
                    | "file-history-snapshot"
            )
        ) && !(matches!(ty, Some("custom-title" | "ai-title" | "agent-name"))
            && requests.iter().any(|r| r.without_names))
        {
            if head.starts_with(TRANSCRIPT)
                || row.as_ref().is_some_and(|r| r.contains_key("parentUuid"))
            {
                last_message = line[start..].to_vec();
                let message = row
                    .clone()
                    .or_else(|| parse_at(&line, start))
                    .unwrap_or_default();
                let session = message.get("sessionId");
                if is_root {
                    sessions.0.clear();
                    leaves.clear();
                    marks.retain(|(_, mark, _)| strict_eq(mark.get("sessionId"), session));
                }
                sessions.add(session);
                let uuid = key(message.get("uuid"));
                let value = if truthy(message.get("message")) || is_root {
                    leaf = if truthy(message.get("message")) {
                        message.get("uuid").cloned()
                    } else {
                        Some(Value::Null)
                    };
                    leaf.clone()
                } else {
                    leaf_of(&leaves, message.get("parentUuid"))
                };
                if let Some(uuid) = uuid {
                    leaves.insert(uuid, value);
                }
            } else if let Some(row) = row.as_ref().filter(|r| {
                ty == Some("last-prompt")
                    && truthy(r.get("explicit"))
                    && (truthy(r.get("rewound"))
                        || key(r.get("leafUuid")).is_some_and(|k| leaves.contains_key(&k)))
            }) {
                leaf = if truthy(row.get("leafUuid")) {
                    leaf_of(&leaves, row.get("leafUuid"))
                } else {
                    row.get("leafUuid").cloned()
                };
            }
            write.extend(
                requests
                    .iter()
                    .fold(line, |line, r| rename_plan(line, r.plan.as_ref())),
            );
        }
        out.write_all(&write).await?;
    }

    if !options.end_at_cut {
        sessions.0.retain(Option::is_some);
        let only = (sessions.0.len() == 1)
            .then(|| sessions.0[0].clone())
            .flatten();
        if let Some(id) = options.session_id.as_ref().filter(|id| !id.is_empty()) {
            sessions.add(Some(&json!(id)));
        }
        for session in &sessions.0 {
            for (_, mark, above) in &marks {
                if !above || !strict_eq(session.as_ref(), only.as_ref()) {
                    out.write_all(&row_line(with(mark.clone(), "sessionId", session.clone())))
                        .await?;
                }
            }
        }
    }
    out.shutdown().await?;
    Ok(result)
}

/// TS `Vm`: a regular file's text (not followed when a link, not blocking
/// on a FIFO), `None` when it is not one, is over `limit` bytes, or a read
/// fails. With `transient`, a failure other than a missing or unusable path
/// (TS `cZe`) is an error.
fn read_capped(path: &Path, limit: u64, transient: bool) -> std::io::Result<Option<String>> {
    let fail = |error: std::io::Error| match node_code(&error) {
        "ENOENT" | "ENOTDIR" | "ELOOP" | "EMLINK" | "EFTYPE" | "EISDIR" | "ENAMETOOLONG"
        | "EINVAL" => Ok(None),
        _ if transient => Err(error),
        _ => Ok(None),
    };
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(not(unix))]
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => return Ok(None),
        Err(error) => return fail(error),
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) => return fail(error),
    };
    let result = (|| {
        let meta = file.metadata()?;
        if !meta.is_file() || meta.len() > limit {
            return Ok(None);
        }
        let mut bytes = Vec::new();
        (&file).take(limit + 1).read_to_end(&mut bytes)?;
        Ok((bytes.len() as u64 <= limit).then(|| String::from_utf8_lossy(&bytes).into_owned()))
    })();
    result.or_else(fail)
}

/// The node error code of an I/O error (TS `Z`), for warnings.
fn node_code(error: &std::io::Error) -> &'static str {
    #[cfg(unix)]
    if let Some(code) = error.raw_os_error() {
        return match code {
            libc::ENOENT => "ENOENT",
            libc::ENOTDIR => "ENOTDIR",
            libc::ELOOP => "ELOOP",
            libc::EMLINK => "EMLINK",
            libc::EISDIR => "EISDIR",
            libc::ENAMETOOLONG => "ENAMETOOLONG",
            libc::EINVAL => "EINVAL",
            libc::EACCES => "EACCES",
            libc::EPERM => "EPERM",
            libc::EEXIST => "EEXIST",
            libc::ENOSPC => "ENOSPC",
            libc::EIO => "EIO",
            libc::EMFILE => "EMFILE",
            libc::EBUSY => "EBUSY",
            libc::EROFS => "EROFS",
            // shortcut: rarer codes print as TS prints a code-less error.
            _ => "undefined",
        };
    }
    use std::io::ErrorKind::*;
    match error.kind() {
        NotFound => "ENOENT",
        NotADirectory => "ENOTDIR",
        IsADirectory => "EISDIR",
        PermissionDenied => "EACCES",
        AlreadyExists => "EEXIST",
        InvalidInput => "EINVAL",
        _ => "undefined",
    }
}

/// TS `Rp`: a JSON object, or `{}`.
fn object_of(text: &str) -> Entry {
    match json_parse_keeping(text) {
        Some(Value::Object(row)) => row,
        _ => Entry::new(),
    }
}

/// TS `yF`: the subagents that `rows`' `tool_use` blocks launched.
fn launched(rows: &[Entry], by_tool_use: &HashMap<String, String>) -> Vec<String> {
    rows.iter()
        .filter_map(|row| row.get("message")?.as_object()?.get("content")?.as_array())
        .flatten()
        .filter(|block| block.get("type") == Some(&json!("tool_use")))
        .filter_map(|block| by_tool_use.get(block.get("id")?.as_str()?).cloned())
        .collect()
}

/// TS `l_t`: meta keys a copy keeps as they are.
const PLAIN_META_KEYS: [&str; 24] = [
    "agentType",
    "description",
    "effort",
    "enclosingToolUseId",
    "finished",
    "isBuiltIn",
    "isFork",
    "launchedOnNamedModel",
    "launchedWithDefaults",
    "model",
    "modelNotNamed",
    "name",
    "pickedEffortModel",
    "reportTaken",
    "requestNonInteractive",
    "requestShape",
    "restartResumes",
    "restartResumesSetBackBy",
    "revivedAt",
    "spawnDepth",
    "sweptByStop",
    "toolUseId",
    "warningOwed",
    "worktreeCleanlyRemoved",
];

/// TS `u_t`: the transcript's first readable `attributionAgent` is a
/// general-purpose agent or a fork.
fn attributed_to_general(transcript: &str) -> bool {
    let mut lines: Vec<&str> = transcript.split('\n').collect();
    lines.pop();
    for line in lines
        .into_iter()
        .filter(|l| l.contains("\"attributionAgent\":"))
    {
        let row = object_of(line);
        if row.is_empty() || row.contains_key("attributionAgent") {
            return matches!(
                row.get("attributionAgent").and_then(Value::as_str),
                Some("general-purpose" | "fork")
            );
        }
    }
    false
}

/// TS `Lle`: the meta a copied subagent gets, `None` for none.
fn copied_meta(
    meta: Option<&str>,
    files: &[String],
    transcript: &str,
    unlimited: &HashSet<String>,
    nested: bool,
    named_by_result: bool,
) -> Option<Entry> {
    let kinds: Vec<&str> = files
        .iter()
        .map(|f| f.find('.').map_or(f.as_str(), |at| &f[at + 1..]))
        .collect();
    let has_meta = meta.is_some() || kinds.iter().any(|k| k.starts_with("meta.json"));
    let l = if has_meta {
        object_of(meta.unwrap_or(""))
    } else {
        json!({"agentType": "general-purpose"})
            .as_object()
            .cloned()
            .unwrap_or_default()
    };
    let is_true = |k: &str| l.get(k) == Some(&Value::Bool(true));
    let kind_ok = regex::Regex::new(r"^(jsonl|meta\.json|prefix\.json)(\.tmp\.[A-Za-z0-9_]+)?$")
        .expect("regex");
    let plain = kinds.iter().all(|k| kind_ok.is_match(k))
        && l.get("isBuiltIn") != Some(&Value::Bool(false))
        && (!nested || l.contains_key("parentAgentId"))
        && l.iter().all(|(k, v)| {
            PLAIN_META_KEYS.contains(&k.as_str())
                || (k == "parentAgentId"
                    && v.as_str()
                        .is_some_and(|id| unlimited.contains(&format!("agent-{id}"))))
                || (k == "stoppedByUser" && (v == &Value::Bool(false) || is_true("sweptByStop")))
                || (k == "spawnedWithWorktree" && is_true("worktreeCleanlyRemoved"))
        });
    let general = l.get("agentType") == Some(&json!("general-purpose")) || is_true("isFork");
    if plain && (is_true("finished") || !named_by_result) && (general || is_true("isBuiltIn")) {
        return Some(if general {
            with(
                with(l, "agentType", Some(json!("general-purpose"))),
                "isFork",
                None,
            )
        } else {
            l
        });
    }
    if plain
        && general
        && !l.contains_key("parentAgentId")
        && !l.contains_key("warningOwed")
        && (has_meta || attributed_to_general(transcript))
    {
        return None;
    }
    let read_only = is_true("isBuiltIn")
        && matches!(
            l.get("agentType").and_then(Value::as_str),
            Some("Explore" | "Plan" | "web-fetch")
        );
    let finished = is_true("finished") && !kinds.contains(&"stopped-by-user");
    let mut out = Entry::new();
    if read_only {
        out.insert("agentType".into(), l["agentType"].clone());
        out.insert("isBuiltIn".into(), Value::Bool(true));
    }
    if is_true("finished") {
        out.insert("finished".into(), Value::Bool(true));
    }
    out.insert("requireCanUseTool".into(), Value::Bool(true));
    out.insert(
        "stoppedByUser".into(),
        Value::Bool(
            !read_only || !finished || (is_true("stoppedByUser") && !is_true("sweptByStop")),
        ),
    );
    if !read_only && finished && (!is_true("stoppedByUser") || is_true("stoppedForCopy")) {
        out.insert("stoppedForCopy".into(), Value::Bool(true));
    }
    let out = with(out, "toolUseId", l.get("toolUseId").cloned());
    Some(with(out, "parentAgentId", l.get("parentAgentId").cloned()))
}

/// TS `Nle`.
fn is_general(meta: Option<&Entry>) -> bool {
    meta.is_none_or(|m| {
        matches!(
            m.get("agentType").and_then(Value::as_str),
            Some("general-purpose" | "claude")
        )
    })
}

/// Copy subagents from a session to its fork (TS `copySubagentsForFork`),
/// each named by its transcript's path: those in `agent_ids`, those that
/// the fork's transcript launched, and those that they launched.
/// `create_file(folder, name, content)` writes each file; problems go to
/// `warn`, so nothing fails.
pub async fn copy_subagents_for_fork<F, Fut, Wn>(
    source_file: &str,
    fork_file: &str,
    agent_ids: &[String],
    mut create_file: F,
    mut warn: Wn,
) where
    F: FnMut(PathBuf, String, String) -> Fut,
    Fut: Future<Output = std::io::Result<()>>,
    Wn: FnMut(String),
{
    // shortcut: TS `c_t.MAX_STRING_LENGTH` taken as V8's on 64-bit; check it if huge transcripts matter.
    const MAX_STRING_LENGTH: u64 = (1 << 29) - 24;
    const META_LIMIT: u64 = 2 * 1024 * 1024;
    let strip = |path: &str| PathBuf::from(path.strip_suffix(".jsonl").unwrap_or(path));
    let from = strip(source_file).join("subagents");
    let to = strip(fork_file).join("subagents");
    // TS `i`: transcripts read from beside the session instead.
    let mut elsewhere: HashMap<String, PathBuf> = HashMap::new();
    let path_of = |elsewhere: &HashMap<String, PathBuf>, name: &str| {
        elsewhere
            .get(name)
            .cloned()
            .unwrap_or_else(|| from.join(name))
    };
    let mut files: indexmap::IndexMap<String, Vec<String>> = indexmap::IndexMap::new();
    let mut wanted: indexmap::IndexSet<String> =
        agent_ids.iter().map(|id| format!("agent-{id}")).collect();
    // `None`: the session or its subagents folder is not a folder, so nothing is copied.
    let listed = (|| -> std::io::Result<Option<Vec<String>>> {
        for dir in [from.parent().unwrap_or(&from), from.as_path()] {
            if !std::fs::symlink_metadata(dir)?.is_dir() {
                return Ok(None);
            }
        }
        Ok(Some(
            std::fs::read_dir(&from)?
                .filter_map(|e| e.ok()?.file_name().into_string().ok())
                .collect(),
        ))
    })();
    match listed {
        Ok(None) => return,
        Ok(Some(names)) => {
            for name in names.into_iter().filter(|n| n.starts_with("agent-")) {
                let agent = name.split('.').next().unwrap_or(&name).to_string();
                files.entry(agent).or_default().push(name);
            }
        }
        Err(error) if node_code(&error) == "ENOENT" => {}
        Err(error) => {
            warn(format!(
                "Couldn't list the subagents to copy: {}",
                node_code(&error)
            ));
            return;
        }
    }
    let word = regex::Regex::new(r"^[A-Za-z0-9_-]+$").expect("regex");
    for agent in &wanted {
        if !files.contains_key(agent) && word.is_match(agent) {
            let name = format!("{agent}.jsonl");
            files.insert(agent.clone(), vec![name.clone()]);
            let project = from.parent().and_then(Path::parent).unwrap_or(&from);
            elsewhere.insert(name.clone(), project.join(&name));
        }
    }
    // TS `f`: the subagent each unrequested `tool_use` launched.
    let mut by_tool_use: HashMap<String, String> = HashMap::new();
    for agent in files.keys().filter(|a| !wanted.contains(*a)) {
        let meta = read_capped(
            &path_of(&elsewhere, &format!("{agent}.meta.json")),
            META_LIMIT,
            false,
        )
        .ok()
        .flatten();
        if let Some(Value::String(id)) = object_of(meta.as_deref().unwrap_or("")).get("toolUseId") {
            by_tool_use.insert(id.clone(), agent.clone());
        }
    }
    let mut named_by_result: HashSet<String> = wanted.iter().cloned().collect();
    // TS `g`: what a transcript line launched.
    let launched_by = |line: &str, named: &mut HashSet<String>| -> Vec<String> {
        let row = if line.contains("\"tool_use\"") || line.contains("\"toolUseResult\"") {
            object_of(line)
        } else {
            Entry::new()
        };
        let agent = format!(
            "agent-{}",
            to_string(
                row.get("toolUseResult")
                    .and_then(|r| r.as_object())
                    .and_then(|r| r.get("agentId"))
            )
        );
        if !files.contains_key(&agent) {
            return launched(&[row], &by_tool_use);
        }
        named.insert(agent.clone());
        vec![agent]
    };
    if !by_tool_use.is_empty() {
        match read_lines(Path::new(fork_file)) {
            Ok(lines) => {
                let found: Vec<String> = lines
                    .iter()
                    .flat_map(|l| launched_by(l, &mut named_by_result))
                    .collect();
                wanted.extend(found);
            }
            Err(error) => warn(format!(
                "Couldn't read the fork for its subagents: {}",
                node_code(&error)
            )),
        }
    }
    let stat = |path: &Path| std::fs::symlink_metadata(path).ok();
    let mut order: Vec<(String, f64)> = files
        .keys()
        .filter(|a| wanted.contains(*a))
        .map(|a| {
            let mtime = stat(&path_of(&elsewhere, &format!("{a}.jsonl")))
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0.0, |d| d.as_secs_f64() * 1000.0);
            (a.clone(), mtime)
        })
        .collect();
    order.sort_by(|(a, at), (b, bt)| {
        named_by_result
            .contains(b)
            .cmp(&named_by_result.contains(a))
            .then(bt.partial_cmp(at).unwrap_or(std::cmp::Ordering::Equal))
    });
    let mut queue: indexmap::IndexSet<String> = order.into_iter().map(|(a, _)| a).collect();
    let mut unlimited: HashSet<String> = HashSet::new();
    let mut next = 0;
    while let Some(agent) = queue.get_index(next).cloned() {
        next += 1;
        let transcript_name = format!("{agent}.jsonl");
        let meta_name = format!("{agent}.meta.json");
        let attempt: std::io::Result<Vec<String>> = async {
            let meta =
                read_capped(&from.join(&meta_name), META_LIMIT, true).unwrap_or(Some("{}".into()));
            let transcript = read_capped(
                &path_of(&elsewhere, &transcript_name),
                MAX_STRING_LENGTH,
                false,
            )?;
            if transcript.is_none() {
                warn(format!(
                    "{transcript_name} is unreadable or over the size limit"
                ));
            }
            let listed = files.get(&agent).cloned().unwrap_or_default();
            let Some(transcript) = transcript.filter(|_| listed.contains(&transcript_name)) else {
                return Ok(Vec::new());
            };
            let mut written: Vec<(String, String)> = Vec::new();
            let copied = copied_meta(
                meta.as_deref(),
                &listed,
                &transcript,
                &unlimited,
                !wanted.contains(&agent),
                named_by_result.contains(&agent),
            );
            if let Some(copied) = copied
                .as_ref()
                .filter(|_| !elsewhere.contains_key(&transcript_name))
            {
                written.push((
                    meta_name.clone(),
                    json_stringify_keeping(&Value::Object(copied.clone())),
                ));
            }
            if is_general(copied.as_ref()) {
                unlimited.insert(agent.clone());
            }
            let nested: Vec<String> = transcript
                .split('\n')
                .flat_map(|l| launched_by(l, &mut named_by_result))
                .collect();
            written.push((transcript_name.clone(), transcript));
            create_dir(&to)?;
            for (name, content) in &written {
                create_file(to.clone(), name.clone(), content.clone()).await?;
            }
            for name in [&transcript_name, &meta_name] {
                if written.iter().any(|(n, _)| n == name) && listed.contains(name) {
                    let meta = std::fs::symlink_metadata(path_of(&elsewhere, name))?;
                    let times = std::fs::FileTimes::new()
                        .set_accessed(meta.accessed()?)
                        .set_modified(meta.modified()?);
                    std::fs::File::options()
                        .write(true)
                        .open(to.join(name))?
                        .set_times(times)?;
                }
            }
            Ok(nested)
        }
        .await;
        match attempt {
            Ok(nested) => queue.extend(nested),
            Err(error) => warn(format!(
                "Couldn't copy {transcript_name}: {}",
                node_code(&error)
            )),
        }
    }
}

/// `mkdir -p` with mode 0700 for what it creates.
fn create_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)
}

/// TS `NS` over a file opened not following a link: its lines, a trailing
/// `\r` cut off, and a last line without `\n` when it is not empty.
fn read_lines(path: &Path) -> std::io::Result<Vec<String>> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut bytes = Vec::new();
    options.open(path)?.read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<String> = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l).to_string())
        .collect();
    if lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn transcript_copy_follows_the_fork_request_and_repeats_session_marks() {
        let source = [
            r#"{"type":"fork-request","before":"u3","withoutNames":true,"plan":{"from":"old-plan","to":"new-plan"}}"#,
            r#"{"parentUuid":null,"isSidechain":false,"type":"user","message":{"content":"hi"},"uuid":"u1","sessionId":"s1","slug":"old-plan"}"#,
            r#"{"type":"custom-title","customTitle":"T","sessionId":"s1"}"#,
            r#"{"type":"tools-used","tools":["Bash"],"sessionId":"s1"}"#,
            r#"{"type":"file-history-snapshot","messageId":"u1","snapshot":{"messageId":"u1","trackedFileBackups":{"a":1},"failedFirstBackups":["x"],"timestamp":"t"},"isSnapshotUpdate":false}"#,
            r#"{"type":"worktree-state","worktreeSession":{"worktreePath":"/w"},"sessionId":"s1"}"#,
            r#"{"parentUuid":"u1","isSidechain":false,"type":"assistant","message":{"content":"yo"},"uuid":"u2","sessionId":"s1"}"#,
            r#"{"parentUuid":"u1","isSidechain":false,"type":"user","message":{"content":"again"},"uuid":"u3","sessionId":"s1"}"#,
            r#"{"parentUuid":"u3","type":"assistant","message":{},"uuid":"u4","sessionId":"s1"}"#,
        ]
        .join("\n");
        let mut out = Vec::new();
        let options = ForkCopyOptions {
            session_id: Some("fork".into()),
            ..Default::default()
        };
        let result = copy_transcript_for_fork(source.as_bytes(), &mut out, &options)
            .await
            .unwrap();
        // Expected lines traced by hand through TS 0.3.358 `PSt`.
        let want = [
            r#"{"parentUuid":null,"isSidechain":false,"type":"user","message":{"content":"hi"},"uuid":"u1","sessionId":"s1","slug":"new-plan"}"#,
            r#"{"type":"tools-used","tools":["Bash"],"sessionId":"s1"}"#,
            r#"{"type":"file-history-snapshot","messageId":"u1","snapshot":{"messageId":"u1","trackedFileBackups":{},"timestamp":"t"},"isSnapshotUpdate":false}"#,
            r#"{"type":"worktree-state","worktreeSession":null,"sessionId":"s1"}"#,
            r#"{"parentUuid":"u1","isSidechain":false,"type":"assistant","message":{"content":"yo"},"uuid":"u2","sessionId":"s1"}"#,
            r#"{"type":"last-prompt","leafUuid":"u1","explicit":true,"rewound":true,"sessionId":"s1"}"#,
            r#"{"type":"tools-used","tools":["Bash"],"sessionId":"fork"}"#,
        ];
        assert_eq!(
            String::from_utf8(out).unwrap(),
            want.map(|l| format!("{l}\n")).concat()
        );
        assert_eq!(
            result,
            ForkCopyResult {
                was_cut: true,
                left_worktree: Some("/w".into())
            }
        );
    }

    #[tokio::test]
    async fn subagent_copy_takes_the_requested_agents_only() {
        let root = std::env::temp_dir().join(format!("fork-copy-test-{}", uuid::Uuid::new_v4()));
        let from = root.join("s").join("subagents");
        std::fs::create_dir_all(&from).unwrap();
        std::fs::write(root.join("s.jsonl"), "").unwrap();
        std::fs::write(root.join("f.jsonl"), "").unwrap();
        std::fs::write(from.join("agent-a.jsonl"), "{\"x\":1}\n").unwrap();
        std::fs::write(
            from.join("agent-a.meta.json"),
            r#"{"agentType":"general-purpose","isFork":true,"finished":true}"#,
        )
        .unwrap();
        std::fs::write(from.join("agent-b.jsonl"), "{}\n").unwrap();
        let mut warnings = Vec::new();
        let (source, fork) = (root.join("s.jsonl"), root.join("f.jsonl"));
        copy_subagents_for_fork(
            source.to_str().unwrap(),
            fork.to_str().unwrap(),
            &["a".to_string()],
            |dir, name, content| async move { std::fs::write(dir.join(name), content) },
            |w| warnings.push(w),
        )
        .await;
        let to = root.join("f").join("subagents");
        let mut copied: Vec<String> = std::fs::read_dir(&to)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        copied.sort();
        assert_eq!(copied, ["agent-a.jsonl", "agent-a.meta.json"]);
        // A finished general-purpose agent keeps its meta, without `isFork` (TS `Lle`).
        assert_eq!(
            std::fs::read_to_string(to.join("agent-a.meta.json")).unwrap(),
            r#"{"agentType":"general-purpose","finished":true}"#
        );
        assert_eq!(
            std::fs::read_to_string(to.join("agent-a.jsonl")).unwrap(),
            "{\"x\":1}\n"
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        std::fs::remove_dir_all(root).unwrap();
    }
}
