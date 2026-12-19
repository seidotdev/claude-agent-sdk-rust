use crate::error::{ClaudeSDKError, Result};
use crate::internal::sessions_fs::find_session_file;
use crate::session_store::{
    project_key_for_directory, SessionKey, SessionStoreEntry, SessionStoreHandle,
};
use crate::sessions::chain::agent_metadata_sidecar_path;
use crate::sessions::js;
use crate::sessions::paths::is_valid_uuid;
use serde_json::Value;
use std::path::{Path, PathBuf};
use tokio::io::{AsyncBufReadExt, BufReader};

const MAX_PENDING_ENTRIES: usize = 500;
const MAX_PENDING_BYTES: usize = 1 << 20;

#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ImportSessionOptions {
    pub directory: Option<String>,
    pub include_subagents: bool,
    pub batch_size: usize,
}

impl Default for ImportSessionOptions {
    fn default() -> Self {
        Self {
            directory: None,
            include_subagents: true,
            batch_size: MAX_PENDING_ENTRIES,
        }
    }
}

pub async fn import_session_to_store(
    session_id: &str,
    store: &SessionStoreHandle,
    options: ImportSessionOptions,
) -> Result<()> {
    if !is_valid_uuid(session_id) {
        return Err(ClaudeSDKError::telemetry_safe(
            format!("Invalid sessionId: {session_id}"),
            "importSessionToStore: invalid sessionId (must be a UUID)",
        ));
    }
    let resolved = find_session_file(session_id, options.directory.as_deref())
        .await
        .map(|found| found.file_path)
        .ok_or_else(|| {
            ClaudeSDKError::IO(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("Session {session_id} not found"),
            ))
        })?;
    // As TS `Vgn`: keyed by `directory` (or the current directory), not by
    // the project folder the transcript was found in.
    let project_key = project_key_for_directory(options.directory.as_deref().map(Path::new));
    let batch_size = if options.batch_size == 0 {
        MAX_PENDING_ENTRIES
    } else {
        options.batch_size
    };

    let main_key = SessionKey {
        project_key: project_key.clone(),
        session_id: session_id.to_string(),
        subpath: None,
    };
    append_jsonl_file_in_batches(&resolved, main_key, store, batch_size).await?;

    if options.include_subagents {
        import_subagents(&resolved, &project_key, session_id, store, batch_size).await?;
    }
    Ok(())
}

async fn import_subagents(
    session_file: &Path,
    project_key: &str,
    session_id: &str,
    store: &SessionStoreHandle,
    batch_size: usize,
) -> Result<()> {
    let session_dir = session_file.with_extension("");
    let subagents_dir = session_dir.join("subagents");
    for file_path in collect_jsonl_files(&subagents_dir) {
        let subpath = subpath_for_file(&session_dir, &file_path)?;
        let key = SessionKey {
            project_key: project_key.to_string(),
            session_id: session_id.to_string(),
            subpath: Some(subpath),
        };
        append_jsonl_file_in_batches(&file_path, key.clone(), store, batch_size).await?;
        if let Some(meta) = read_meta_sidecar(&file_path) {
            store.append(key, vec![meta]).await?;
        }
    }
    Ok(())
}

async fn append_jsonl_file_in_batches(
    file_path: &Path,
    key: SessionKey,
    store: &SessionStoreHandle,
    batch_size: usize,
) -> Result<()> {
    let file = tokio::fs::File::open(file_path).await?;
    let mut reader = BufReader::new(file);
    let mut batch = Vec::new();
    let mut nbytes = 0usize;
    let mut raw = Vec::new();

    // As TS `sae`: lines split on `\n` (one trailing `\r` dropped), decoded
    // lossily, blank and unparseable ones skipped; the flush threshold
    // counts UTF-16 units.
    loop {
        raw.clear();
        if reader.read_until(b'\n', &mut raw).await? == 0 {
            break;
        }
        let text = String::from_utf8_lossy(&raw);
        let line = text.strip_suffix('\n').unwrap_or(&text);
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.is_empty() {
            continue;
        }
        // A line that parses to a non-object is skipped, where TS appends
        // it: a `SessionStoreEntry` is an object.
        let Some(Value::Object(entry)) = js::json_parse(line) else {
            continue;
        };
        nbytes += line.encode_utf16().count();
        batch.push(entry);
        if batch.len() >= batch_size || nbytes >= MAX_PENDING_BYTES {
            store
                .append(key.clone(), std::mem::take(&mut batch))
                .await?;
            nbytes = 0;
        }
    }
    if !batch.is_empty() {
        store.append(key, batch).await?;
    }
    Ok(())
}

/// The `.meta.json` sidecar as `{type: "agent_metadata", ...meta}`, as TS:
/// an unreadable or unparseable sidecar is skipped. The spread copies an
/// object's keys (its own `type` wins), an array's items and a string's
/// UTF-16 units by index (a lone surrogate as U+FFFD, the `json_parse`
/// form of a string a Rust caller receives), and nothing of other
/// values; index keys come first, as in any JS object.
fn read_meta_sidecar(file_path: &Path) -> Option<SessionStoreEntry> {
    let bytes = std::fs::read(agent_metadata_sidecar_path(file_path)).ok()?;
    let meta = js::json_parse(&String::from_utf8_lossy(&bytes))?;
    let mut entry = SessionStoreEntry::new();
    entry.insert("type".to_string(), Value::from("agent_metadata"));
    let indexed = |items: Vec<Value>| {
        items
            .into_iter()
            .enumerate()
            .map(|(i, v)| (i.to_string(), v))
    };
    match meta {
        Value::Object(map) => entry.extend(map),
        Value::Array(items) => entry.extend(indexed(items)),
        Value::String(text) => entry.extend(indexed(
            text.encode_utf16()
                .map(|unit| Value::from(String::from_utf16_lossy(&[unit])))
                .collect(),
        )),
        _ => {}
    }
    Some(js::js_key_order(entry))
}

fn collect_jsonl_files(base_dir: &Path) -> Vec<PathBuf> {
    let mut output = Vec::new();
    collect_jsonl_files_inner(base_dir, &mut output);
    output
}

fn collect_jsonl_files_inner(base_dir: &Path, output: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(base_dir) else {
        return;
    };
    let mut entries = entries.flatten().collect::<Vec<_>>();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        // As TS `Yft`: symlinks are neither followed nor imported.
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            collect_jsonl_files_inner(&path, output);
        } else if kind.is_file() && entry.file_name().to_string_lossy().ends_with(".jsonl") {
            output.push(path);
        }
    }
}

fn subpath_for_file(session_dir: &Path, file_path: &Path) -> Result<String> {
    let relative = file_path.strip_prefix(session_dir).map_err(|_| {
        ClaudeSDKError::Session("subagent path escaped session directory".to_string())
    })?;
    let mut parts = relative
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(value) => Some(value.to_string_lossy().to_string()),
            _ => None,
        })
        .collect::<Vec<_>>();
    if let Some(last) = parts.last_mut() {
        if let Some(stripped) = last.strip_suffix(".jsonl") {
            *last = stripped.to_string();
        }
    }
    Ok(parts.join("/"))
}
