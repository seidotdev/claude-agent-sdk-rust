//! Session filesystem operations for Claude's on-disk JSONL transcripts.
//!
//! The local-disk halves of `list_sessions`, `get_session_info`,
//! `get_session_messages`, `list_subagents`, `get_subagent_messages`,
//! `rename_session`, `tag_session` and `delete_session`.

use crate::error::{ClaudeSDKError, Result};
use crate::sessions::archive;
use crate::sessions::chain;
use crate::sessions::lite::{
    continued_in, js_mtime, last_entry_value, parse_session_info_from_lite, read_session_lite,
    recorded_cwd, sidecar_title, LiteSessionFile,
};
use crate::sessions::paths::{
    is_valid_uuid, sanitize_full, sorted_entries, Projects, MAX_SANITIZED_LENGTH,
};
use crate::sessions::{sanitize, ListSessionsOptions, SDKSessionInfo, SessionMessage};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

// ---------------------------------------------------------------------------
// Session file lookup
// ---------------------------------------------------------------------------

/// A non-empty transcript a lookup found (TS `rw`'s rows).
#[derive(Debug, Clone)]
pub(crate) struct SessionFile {
    pub(crate) file_path: PathBuf,
    /// The project path whose folder holds it; `None` without a directory.
    pub(crate) project_path: Option<String>,
    /// TS `F2` reads a transcript over 5 MiB from its last compact boundary.
    pub(crate) file_size: u64,
}

fn non_empty(directory: Option<&str>) -> Option<&str> {
    directory.filter(|dir| !dir.is_empty())
}

/// TS `rw`: every non-empty `<id>.jsonl` (`stat` size > 0) in lookup
/// order; with `first`, only the first (TS `Wi`). With a directory: the
/// project folders of each spelling of it (TS `tw`, `Hr`, each folder once),
/// then those of its other git worktrees (TS `Dze`). Without: every entry
/// of the projects folder.
pub(crate) async fn session_files(
    projects: &Projects,
    session_id: &str,
    directory: Option<&str>,
    first: bool,
) -> Vec<SessionFile> {
    let file_name = format!("{session_id}.jsonl");
    let stat = |dir: &Path, project_path: Option<&str>| {
        let file_path = dir.join(&file_name);
        let file_size = std::fs::metadata(&file_path).ok()?.len();
        (file_size > 0).then(|| SessionFile {
            file_path,
            project_path: project_path.map(String::from),
            file_size,
        })
    };
    let mut found = Vec::new();
    let Some(directory) = non_empty(directory) else {
        for (entry, _) in sorted_entries(&projects.dir).unwrap_or_default() {
            found.extend(stat(&projects.dir.join(entry), None));
            if first && !found.is_empty() {
                break;
            }
        }
        return found;
    };
    let resolved = projects.resolve(directory);
    let mut seen = HashSet::new();
    for alias in projects.aliases(directory, &resolved) {
        for dir in projects.candidate_dirs(&alias) {
            if seen.insert(projects.fold(&dir.to_string_lossy())) {
                found.extend(stat(&dir, Some(&alias)));
                if first && !found.is_empty() {
                    return found;
                }
            }
        }
    }
    for (tree, dir) in projects.worktree_dirs(&resolved).await {
        found.extend(stat(&dir, Some(&tree)));
        if first && !found.is_empty() {
            break;
        }
    }
    found
}

/// TS `Wi`: the first transcript [`session_files`] finds.
pub(crate) async fn find_session_file(
    session_id: &str,
    directory: Option<&str>,
) -> Option<SessionFile> {
    session_files(&Projects::from_env(), session_id, directory, true)
        .await
        .into_iter()
        .next()
}

/// The project folders a lookup that does not go through TS `rw` tries,
/// in order: with a directory, those of its real path (TS `Zs`, `Hr`, no
/// `tw` spellings), then those of each other git worktree; without, every
/// entry of the projects folder. TS `nae` (rename, tag) and `eYe` (fork)
/// ask git only when the first folders do not answer, so `worktrees` runs
/// on demand.
async fn first_in_dirs<T>(
    projects: &Projects,
    directory: Option<&str>,
    mut probe: impl FnMut(&Path) -> Result<Option<T>>,
) -> Result<Option<T>> {
    let Some(directory) = non_empty(directory) else {
        for (entry, _) in sorted_entries(&projects.dir).unwrap_or_default() {
            if let Some(found) = probe(&projects.dir.join(entry))? {
                return Ok(Some(found));
            }
        }
        return Ok(None);
    };
    let resolved = projects.resolve(directory);
    for dir in projects.candidate_dirs(&resolved) {
        if let Some(found) = probe(&dir)? {
            return Ok(Some(found));
        }
    }
    for tree in projects.worktrees(&resolved).await {
        if tree != resolved {
            for dir in projects.candidate_dirs(&tree) {
                if let Some(found) = probe(&dir)? {
                    return Ok(Some(found));
                }
            }
        }
    }
    Ok(None)
}

// ---------------------------------------------------------------------------
// list_sessions / get_session_info
// ---------------------------------------------------------------------------

/// Lite metadata plus the title sidecar and the archived mark beside
/// `path` (TS `Bl` with `Tc` and `uE`).
fn session_info(
    session_id: &str,
    path: &Path,
    lite: &LiteSessionFile,
    project_path: Option<&str>,
) -> Option<SDKSessionInfo> {
    // As TS: the sidecar is read only when the tail names no title.
    let sidecar = last_entry_value(&lite.tail, "custom-title")
        .is_none()
        .then(|| sidecar_title(path, session_id))
        .flatten();
    let mut info = parse_session_info_from_lite(session_id, lite, project_path, sidecar)?;
    info.archived = archive::archived_flag(archive::read_record(path, session_id), lite);
    Some(info)
}

/// A transcript the listing reads (TS `dE`'s rows).
struct Candidate {
    session_id: String,
    file_path: PathBuf,
    /// `stat` mtime when the listing pages, else 0.
    mtime: i64,
    project_path: Option<String>,
    /// The listed directory's spellings and git worktrees (TS
    /// `ownWorktrees`): a recorded cwd under one of them is never dropped.
    own_worktrees: Option<Arc<Vec<String>>>,
}

/// TS `dE`: every `<uuid>.jsonl` in `dir`; when paging, each `stat`ed for
/// its mtime (one that fails is left out).
fn dir_candidates(
    dir: &Path,
    paged: bool,
    project_path: Option<&str>,
    own_worktrees: Option<&Arc<Vec<String>>>,
) -> Vec<Candidate> {
    sorted_entries(dir)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(entry, _)| {
            let session_id = entry
                .strip_suffix(".jsonl")
                .filter(|id| is_valid_uuid(id))?;
            let file_path = dir.join(&entry);
            let mtime = if paged {
                js_mtime(&std::fs::metadata(&file_path).ok()?)
            } else {
                0
            };
            Some(Candidate {
                session_id: session_id.to_string(),
                file_path,
                mtime,
                project_path: project_path.map(String::from),
                own_worktrees: own_worktrees.cloned(),
            })
        })
        .collect()
}

/// TS `J2`: the candidates in the project folders of each spelling of the
/// listed directory, each folder once.
fn own_candidates(projects: &Projects, aliases: &[String], paged: bool) -> Vec<Candidate> {
    let mut seen = HashSet::new();
    let mut candidates = Vec::new();
    for alias in aliases {
        for dir in projects.candidate_dirs(alias) {
            if seen.insert(projects.fold(&dir.to_string_lossy())) {
                candidates.extend(dir_candidates(&dir, paged, Some(alias), None));
            }
        }
    }
    candidates
}

/// TS `A2e`: the candidates for a listed directory. With other git
/// worktrees, its own project folders come first, then every project
/// folder named for a worktree (longest name first; a name cut at 200 also
/// by prefix when a transcript there records that worktree, TS `ac`).
async fn project_candidates(
    projects: &Projects,
    directory: &str,
    include_worktrees: bool,
    paged: bool,
) -> Vec<Candidate> {
    let resolved = projects.resolve(directory);
    let aliases = projects.aliases(directory, &resolved);
    let trees = if include_worktrees {
        projects.worktrees(&resolved).await
    } else {
        Vec::new()
    };
    if trees.len() <= 1 {
        return own_candidates(projects, &aliases, paged);
    }
    let mut names: Vec<(&String, String, Option<String>)> = trees
        .iter()
        .map(|tree| {
            let name = projects.fold(&projects.dir_name(tree));
            let prefix = (name.len() > MAX_SANITIZED_LENGTH)
                .then(|| format!("{}-", &name[..MAX_SANITIZED_LENGTH]));
            (tree, name, prefix)
        })
        .collect();
    names.sort_by_key(|(_, name, _)| std::cmp::Reverse(name.len()));
    let Some(entries) = sorted_entries(&projects.dir) else {
        return own_candidates(projects, &aliases, paged);
    };
    let own = Arc::new(aliases.iter().chain(&trees).cloned().collect::<Vec<_>>());
    let mut seen = HashSet::new();
    let mut candidates = Vec::new();
    for alias in &aliases {
        for dir in projects.candidate_dirs(alias) {
            let name = dir.file_name().unwrap_or_default().to_string_lossy();
            if seen.insert(projects.fold(&name)) {
                candidates.extend(dir_candidates(&dir, paged, Some(alias), Some(&own)));
            }
        }
    }
    for (entry, kind) in entries {
        let name = projects.fold(&entry);
        if !kind.is_dir() || seen.contains(&name) {
            continue;
        }
        let dir = projects.dir.join(&entry);
        let tree = names.iter().find(|(tree, exact, prefix)| {
            name == *exact
                || prefix.as_ref().is_some_and(|prefix| {
                    name.starts_with(prefix) && projects.records_path(&dir, tree)
                })
        });
        if let Some((tree, _, _)) = tree {
            seen.insert(name);
            candidates.extend(dir_candidates(&dir, paged, Some(tree), Some(&own)));
        }
    }
    candidates
}

/// TS `b2e`: a candidate's listing row, or `None` when it does not read,
/// is programmatic and those are left out (TS `_K`), handed over to a
/// session that started in the same folder (TS `Y2`, `q2`), has nothing to
/// show (TS `Bl`), or records another directory with the same folder name
/// (TS `OK`, `RK`).
fn listing_row(
    projects: &Projects,
    candidate: &Candidate,
    include_programmatic: bool,
) -> Option<SDKSessionInfo> {
    let lite = read_session_lite(&candidate.file_path)?;
    if !include_programmatic && archive::is_programmatic(&lite) {
        return None;
    }
    if let Some(next) = continued_in(&lite.tail) {
        if continuation_started(&candidate.file_path.with_file_name(format!("{next}.jsonl"))) {
            return None;
        }
    }
    let mut info = session_info(
        &candidate.session_id,
        &candidate.file_path,
        &lite,
        candidate.project_path.as_deref(),
    )?;
    if let (Some(cwd), Some(project)) = (recorded_cwd(&lite), &candidate.project_path) {
        if !in_worktrees(projects, &cwd, candidate.own_worktrees.as_deref())
            && foreign_cwd(projects, &cwd, project)
        {
            return None;
        }
    }
    if candidate.mtime != 0 {
        info.last_modified = candidate.mtime;
    }
    Some(info)
}

/// TS `q2` / `Z2`: whether the transcript at `path` holds an entry (a
/// `"parentUuid":`). Past its first and last 64 KiB, up to 16 MiB is
/// scanned; a longer one counts as started.
fn continuation_started(path: &Path) -> bool {
    use std::io::Read;
    const MARK: &[u8] = b"\"parentUuid\":";
    const CHUNK: usize = 1 << 20;
    const LIMIT: u64 = 16 << 20;
    let Some(lite) = read_session_lite(path) else {
        return false;
    };
    if lite.head.contains("\"parentUuid\":") || lite.tail.contains("\"parentUuid\":") {
        return true;
    }
    if lite.size <= crate::sessions::lite::LITE_READ_BUF_SIZE as i64 {
        return false;
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(not(unix))]
    if !std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file()) {
        return false;
    }
    let Ok(file) = options.open(path) else {
        return false;
    };
    if !file.metadata().is_ok_and(|meta| meta.is_file()) {
        return false;
    }
    let mut reader = file.take(LIMIT);
    let mut buf = vec![0; CHUNK + MARK.len()];
    let (mut kept, mut total) = (0, 0u64);
    loop {
        let read = match reader.read(&mut buf[kept..kept + CHUNK]) {
            Ok(0) => return total >= LIMIT,
            Ok(read) => read,
            Err(_) => return false,
        };
        let end = kept + read;
        if buf[..end].windows(MARK.len()).any(|window| window == MARK) {
            return true;
        }
        kept = MARK.len().min(end);
        buf.copy_within(end - kept..end, 0);
        total += read as u64;
    }
}

/// TS `Y_`: `\\` as `/`, lowercased when paths ignore case.
fn slashed(projects: &Projects, path: &str) -> String {
    let path = path.replace('\\', "/");
    if projects.paths_ignore_case() {
        path.to_lowercase()
    } else {
        path
    }
}

/// TS `OK`: `cwd` is one of the listed directory's spellings or worktrees,
/// or below one.
fn in_worktrees(projects: &Projects, cwd: &str, own: Option<&Vec<String>>) -> bool {
    let Some(own) = own else {
        return false;
    };
    let cwd = slashed(projects, &projects.darwin_nfc(cwd));
    own.iter().any(|tree| {
        let tree = slashed(projects, &projects.darwin_nfc(tree));
        cwd == tree
            || cwd.starts_with(&if tree.ends_with('/') {
                tree
            } else {
                format!("{tree}/")
            })
    })
}

/// TS `fK`: `a` and `b` give the same uncut folder name but are different
/// paths.
fn same_name_other_path(projects: &Projects, a: &str, b: &str) -> bool {
    let (a, b) = (projects.darwin_nfc(a), projects.darwin_nfc(b));
    let fold = |name: String| {
        if projects.paths_ignore_case() {
            name.to_lowercase()
        } else {
            name
        }
    };
    fold(sanitize_full(&a)) == fold(sanitize_full(&b))
        && slashed(projects, &a) != slashed(projects, &b)
}

/// TS `RK`: `cwd` is another directory than `project` whose folder name is
/// the same, both as recorded and once both are resolved. Paths that may
/// reach the network (TS `So`, `n$`, whose walk follows this machine's
/// file system rules) are never resolved, nor dropped.
fn foreign_cwd(projects: &Projects, cwd: &str, project: &str) -> bool {
    use crate::alpha::netpath::{special, unwalkable};
    if !same_name_other_path(projects, cwd, project)
        || special(cwd)
        || special(project)
        || unwalkable(cwd)
        || unwalkable(project)
    {
        return false;
    }
    let Ok(real) = std::fs::canonicalize(cwd) else {
        return false;
    };
    let real = projects.resolve(&real.to_string_lossy());
    same_name_other_path(projects, &real, &projects.resolve(project))
}

/// `list_sessions`.
pub async fn list_sessions(opts: &ListSessionsOptions) -> Vec<SDKSessionInfo> {
    list_sessions_in(&Projects::from_env(), opts).await
}

/// TS `Q2`. Without paging (no positive `limit`, no `offset`), every row is
/// read, the newest per id kept and the rows sorted (TS `O2e`). With
/// paging, the candidates are sorted by `stat` mtime first and read in that
/// order until the page is full, the first row per id kept (TS `R2e`).
/// Newest first, ties by descending session id (TS `C2e`).
pub(crate) async fn list_sessions_in(
    projects: &Projects,
    opts: &ListSessionsOptions,
) -> Vec<SDKSessionInfo> {
    let offset = opts.offset.unwrap_or(0);
    let limit = opts.limit.filter(|&limit| limit > 0);
    let paged = limit.is_some() || offset > 0;
    let mut candidates = match non_empty(opts.directory.as_deref()) {
        Some(directory) => {
            project_candidates(projects, directory, opts.include_worktrees, paged).await
        }
        None => sorted_entries(&projects.dir)
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, kind)| kind.is_dir())
            .flat_map(|(entry, _)| dir_candidates(&projects.dir.join(entry), paged, None, None))
            .collect(),
    };
    if !paged {
        let mut by_id: HashMap<String, SDKSessionInfo> = HashMap::new();
        for row in candidates
            .iter()
            .filter_map(|candidate| listing_row(projects, candidate, opts.include_programmatic))
        {
            match by_id.get(&row.session_id) {
                Some(kept) if kept.last_modified >= row.last_modified => {}
                _ => {
                    by_id.insert(row.session_id.clone(), row);
                }
            }
        }
        let mut rows: Vec<_> = by_id.into_values().collect();
        rows.sort_by(|a, b| {
            (b.last_modified, &b.session_id).cmp(&(a.last_modified, &a.session_id))
        });
        return rows;
    }
    candidates.sort_by(|a, b| (b.mtime, &b.session_id).cmp(&(a.mtime, &a.session_id)));
    let mut seen = HashSet::new();
    let mut skipped = 0;
    let mut rows = Vec::new();
    for candidate in &candidates {
        if limit.is_some_and(|limit| rows.len() >= limit) {
            break;
        }
        let Some(row) = listing_row(projects, candidate, opts.include_programmatic) else {
            continue;
        };
        if !seen.insert(row.session_id.clone()) {
            continue;
        }
        if skipped < offset {
            skipped += 1;
            continue;
        }
        rows.push(row);
    }
    rows
}

/// `get_session_info`.
pub async fn get_session_info(session_id: &str, directory: Option<&str>) -> Option<SDKSessionInfo> {
    get_session_info_in(&Projects::from_env(), session_id, directory).await
}

/// TS `Die`: the first transcript found (TS `Wi`), read; no other is tried
/// when that one does not read.
pub(crate) async fn get_session_info_in(
    projects: &Projects,
    session_id: &str,
    directory: Option<&str>,
) -> Option<SDKSessionInfo> {
    if !is_valid_uuid(session_id) {
        return None;
    }
    let found = session_files(projects, session_id, directory, true)
        .await
        .into_iter()
        .next()?;
    let lite = read_session_lite(&found.file_path)?;
    session_info(
        session_id,
        &found.file_path,
        &lite,
        found.project_path.as_deref(),
    )
}

// ---------------------------------------------------------------------------
// get_session_messages / subagents
// ---------------------------------------------------------------------------

/// `get_session_messages` (TS `F2`).
pub(crate) async fn get_session_messages(
    session_id: &str,
    directory: Option<&str>,
    options: &chain::MessageOptions,
) -> std::result::Result<Vec<SessionMessage>, chain::Thrown> {
    if !is_valid_uuid(session_id) {
        return Ok(Vec::new());
    }
    let Some(found) = find_session_file(session_id, directory).await else {
        return Ok(Vec::new());
    };
    let Some(parsed) = chain::read_transcript(&found.file_path, found.file_size) else {
        return Ok(Vec::new());
    };
    chain::session_messages(
        parsed.entries,
        &parsed.delivered,
        &parsed.host_rows,
        options,
    )
}

/// TS `HY`: the `agent-<id>.jsonl` files under `base_dir`, depth first in
/// `readdir` order, without aside chat histories (TS `qO`); links are
/// neither followed nor listed.
fn collect_agent_files(base_dir: &Path) -> Vec<(String, PathBuf)> {
    // TS `qO`, with JS `.` (it stops at line terminators).
    const ASIDE: &str = r"^(?:agent-)?aside_chat-[^\n\r\u{2028}\u{2029}]*-history(?:\.jsonl)?$";
    static ASIDE_CHAT_HISTORY: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(ASIDE).expect("valid regex"));
    fn walk(dir: &Path, output: &mut Vec<(String, PathBuf)>) {
        for (name, kind) in sorted_entries(dir).unwrap_or_default() {
            let path = dir.join(&name);
            if kind.is_file() {
                if let Some(agent_id) = name
                    .strip_prefix("agent-")
                    .filter(|_| !ASIDE_CHAT_HISTORY.is_match(&name))
                    .and_then(|rest| rest.strip_suffix(".jsonl"))
                {
                    output.push((agent_id.to_string(), path));
                }
            } else if kind.is_dir() {
                walk(&path, output);
            }
        }
    }
    let mut output = Vec::new();
    walk(base_dir, &mut output);
    output
}

/// TS `UY`: the `subagents` folder beside a transcript TS `Wi` found.
fn subagents_dir(found: &SessionFile) -> PathBuf {
    found.file_path.with_extension("").join("subagents")
}

/// `list_subagents`.
pub async fn list_subagents(session_id: &str, directory: Option<&str>) -> Vec<String> {
    list_subagents_in(&Projects::from_env(), session_id, directory).await
}

pub(crate) async fn list_subagents_in(
    projects: &Projects,
    session_id: &str,
    directory: Option<&str>,
) -> Vec<String> {
    if !is_valid_uuid(session_id) {
        return Vec::new();
    }
    let Some(found) = session_files(projects, session_id, directory, true)
        .await
        .into_iter()
        .next()
    else {
        return Vec::new();
    };
    collect_agent_files(&subagents_dir(&found))
        .into_iter()
        .map(|(agent_id, _)| agent_id)
        .collect()
}

/// `get_subagent_messages`.
pub async fn get_subagent_messages(
    session_id: &str,
    agent_id: &str,
    directory: Option<&str>,
    limit: Option<usize>,
    offset: usize,
) -> Vec<SessionMessage> {
    if !is_valid_uuid(session_id) || agent_id.is_empty() {
        return Vec::new();
    }
    let Some(found) = find_session_file(session_id, directory).await else {
        return Vec::new();
    };
    let Some((_, agent_file)) = collect_agent_files(&subagents_dir(&found))
        .into_iter()
        .find(|(found_id, _)| found_id == agent_id)
    else {
        return Vec::new();
    };
    let Ok(content) = std::fs::read(&agent_file) else {
        return Vec::new();
    };
    let (tool_use_id, parent_agent_id) = chain::read_agent_metadata_ids(&agent_file);
    let (rows, host_rows) = chain::parse_subagent_rows(&content);
    chain::subagent_messages(
        rows,
        &host_rows,
        limit,
        offset,
        tool_use_id.as_ref(),
        parent_agent_id.as_ref(),
    )
}

// ---------------------------------------------------------------------------
// Mutations
// ---------------------------------------------------------------------------

/// TS `Ru`: a missing session, `code` `SESSION_NOT_FOUND`; `telemetry` is
/// the `telemetryMessage` of the TS `Ee` it wraps, if any.
fn not_found(message: String, telemetry: Option<&'static str>) -> ClaudeSDKError {
    ClaudeSDKError::ts_io(
        std::io::ErrorKind::NotFound,
        message,
        Some("SESSION_NOT_FOUND"),
        telemetry,
    )
}

/// `Invalid sessionId: <id>`: TS `Ee` with `telemetry`, or a plain
/// `Error` without.
fn invalid_session_id(session_id: &str, telemetry: Option<&str>) -> ClaudeSDKError {
    let message = format!("Invalid sessionId: {session_id}");
    match telemetry {
        Some(telemetry) => ClaudeSDKError::telemetry_safe(message, telemetry),
        None => ClaudeSDKError::Session(message),
    }
}

/// TS `fR`: `Ok(false)` when the file is missing (ENOENT/ENOTDIR) or
/// empty, so the search continues; other errors propagate.
fn try_append(path: &Path, data: &[u8]) -> Result<bool> {
    use std::io::Write;

    let mut file = match std::fs::OpenOptions::new().append(true).open(path) {
        Ok(file) => file,
        Err(error) if is_missing(&error) => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    if file.metadata()?.len() == 0 {
        return Ok(false);
    }
    let mut written = 0;
    while written < data.len() {
        match file.write(&data[written..]) {
            Ok(0) => {
                return Err(ClaudeSDKError::ts_io(
                    std::io::ErrorKind::WriteZero,
                    format!(
                        "tryAppend: short write to {} stalled with {} bytes remaining",
                        path.display(),
                        data.len() - written
                    ),
                    None,
                    Some("tryAppend: zero-progress short write"),
                ))
            }
            Ok(n) => written += n,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(true)
}

fn is_missing(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::NotFound
        || error.kind() == std::io::ErrorKind::NotADirectory
}

fn not_found_for(
    session_id: &str,
    directory: Option<&str>,
    telemetry: Option<&'static str>,
) -> ClaudeSDKError {
    let message = match non_empty(directory) {
        Some(dir) => format!("Session {session_id} not found in project directory for {dir}"),
        None => format!("Session {session_id} not found in any project directory"),
    };
    not_found(message, telemetry)
}

/// TS `nae`: append `data` to the first non-empty transcript in the
/// folders [`first_in_dirs`] tries.
async fn append_to_session(
    projects: &Projects,
    session_id: &str,
    data: &str,
    directory: Option<&str>,
) -> Result<()> {
    if non_empty(directory).is_none() && std::fs::read_dir(&projects.dir).is_err() {
        return Err(not_found(
            format!("Session {session_id} not found (no projects directory)"),
            None,
        ));
    }
    let file_name = format!("{session_id}.jsonl");
    first_in_dirs(projects, directory, |dir| {
        Ok(try_append(&dir.join(&file_name), data.as_bytes())?.then_some(()))
    })
    .await?
    .ok_or_else(|| not_found_for(session_id, directory, None))
}

/// `rename_session`: appends `{"type":"custom-title","customTitle":...,"sessionId":...}`.
pub async fn rename_session(session_id: &str, title: &str, directory: Option<&str>) -> Result<()> {
    rename_session_in(&Projects::from_env(), session_id, title, directory).await
}

pub(crate) async fn rename_session_in(
    projects: &Projects,
    session_id: &str,
    title: &str,
    directory: Option<&str>,
) -> Result<()> {
    if !is_valid_uuid(session_id) {
        return Err(invalid_session_id(session_id, None));
    }
    let title = title.trim();
    if title.is_empty() {
        return Err(ClaudeSDKError::Session(
            "title must be non-empty".to_string(),
        ));
    }
    let line = custom_title_line(session_id, title);
    append_to_session(projects, session_id, &line, directory).await
}

/// `tag_session`: appends `{"type":"tag","tag":...,"sessionId":...}`; `None`
/// writes an empty tag, which readers treat as cleared.
pub async fn tag_session(
    session_id: &str,
    tag: Option<&str>,
    directory: Option<&str>,
) -> Result<()> {
    if !is_valid_uuid(session_id) {
        return Err(invalid_session_id(session_id, None));
    }
    let tag = tag.map(sanitize::sanitize_tag).transpose()?;
    let line = tag_line(session_id, tag.as_deref().unwrap_or_default());
    append_to_session(&Projects::from_env(), session_id, &line, directory).await
}

/// The exact line `rename_session` appends (with trailing newline).
pub(crate) fn custom_title_line(session_id: &str, title: &str) -> String {
    let entry = serde_json::json!({
        "type": "custom-title",
        "customTitle": title,
        "sessionId": session_id,
    });
    format!(
        "{}\n",
        serde_json::to_string(&entry).expect("JSON values always serialize")
    )
}

/// The exact line `tag_session` appends (with trailing newline).
pub(crate) fn tag_line(session_id: &str, tag: &str) -> String {
    let entry = serde_json::json!({
        "type": "tag",
        "tag": tag,
        "sessionId": session_id,
    });
    format!(
        "{}\n",
        serde_json::to_string(&entry).expect("JSON values always serialize")
    )
}

/// TS `eYe`: the bytes of the first non-empty transcript in the folders
/// [`first_in_dirs`] tries, and its folder.
pub(crate) async fn find_fork_source(
    projects: &Projects,
    session_id: &str,
    directory: Option<&str>,
) -> Option<(Vec<u8>, PathBuf)> {
    let file_name = format!("{session_id}.jsonl");
    first_in_dirs(projects, directory, |dir| {
        Ok(std::fs::read(dir.join(&file_name))
            .ok()
            .filter(|bytes| !bytes.is_empty())
            .map(|bytes| (bytes, dir.to_path_buf())))
    })
    .await
    .ok()
    .flatten()
}

/// `archive_session` / `unarchive_session`: write the mark beside every copy
/// of the transcript (TS `setSessionArchived`). The transcript is untouched.
pub async fn set_session_archived(
    session_id: &str,
    archived: bool,
    directory: Option<&str>,
) -> Result<()> {
    set_session_archived_in(&Projects::from_env(), session_id, archived, directory).await
}

/// TS `Jie`: every transcript TS `rw` finds, each path once.
pub(crate) async fn set_session_archived_in(
    projects: &Projects,
    session_id: &str,
    archived: bool,
    directory: Option<&str>,
) -> Result<()> {
    if !is_valid_uuid(session_id) {
        return Err(invalid_session_id(
            session_id,
            Some("setSessionArchived: invalid sessionId (must be a UUID)"),
        ));
    }
    let mut transcripts: Vec<PathBuf> = Vec::new();
    for found in session_files(projects, session_id, directory, false).await {
        if !transcripts.contains(&found.file_path) {
            transcripts.push(found.file_path);
        }
    }
    if transcripts.is_empty() {
        return Err(not_found_for(
            session_id,
            directory,
            Some("setSessionArchived: session not found"),
        ));
    }
    // As TS: try every copy, then report the first failure.
    let results: Vec<_> = transcripts
        .iter()
        .map(|path| archive::write_record(path, session_id, archived))
        .collect();
    results.into_iter().collect::<std::io::Result<Vec<_>>>()?;
    Ok(())
}

/// `delete_session` (TS `Xie`): removes the transcript, its subagent
/// folder and its leftovers, or errors when there is none.
pub async fn delete_session(session_id: &str, directory: Option<&str>) -> Result<()> {
    delete_session_in(&Projects::from_env(), session_id, directory).await
}

/// TS `Pft`: the folders a delete tries, in order: with a directory, those
/// of its real path and then of each other git worktree; without, every
/// folder (or link) in the projects folder.
async fn delete_dirs(projects: &Projects, directory: Option<&str>) -> Vec<PathBuf> {
    let Some(directory) = non_empty(directory) else {
        return sorted_entries(&projects.dir)
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, kind)| kind.is_dir() || kind.is_symlink())
            .map(|(entry, _)| projects.dir.join(entry))
            .collect();
    };
    let resolved = projects.resolve(directory);
    let mut dirs = projects.candidate_dirs(&resolved);
    for tree in projects.worktrees(&resolved).await {
        if tree != resolved {
            dirs.extend(projects.candidate_dirs(&tree));
        }
    }
    dirs
}

/// What TS `ns` did to a path.
#[derive(Debug, PartialEq, Eq)]
enum Removal {
    Removed,
    Absent,
    /// A folder with something in it.
    Directory,
}

/// TS `ns`: `unlink`, else `rmdir`.
fn remove_entry(path: &Path) -> std::io::Result<Removal> {
    use std::io::ErrorKind;
    let unlinked = match std::fs::remove_file(path) {
        Ok(()) => return Ok(Removal::Removed),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Removal::Absent),
        Err(error) => error,
    };
    match std::fs::remove_dir(path) {
        Ok(()) => Ok(Removal::Removed),
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::DirectoryNotEmpty | ErrorKind::AlreadyExists
            ) =>
        {
            Ok(Removal::Directory)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {
            match std::fs::symlink_metadata(path) {
                Err(gone) if gone.kind() == ErrorKind::NotFound => Ok(Removal::Absent),
                _ => Err(unlinked),
            }
        }
        Err(error) if error.kind() == ErrorKind::NotADirectory => Err(unlinked),
        Err(error) => Err(error),
    }
}

/// TS `FU` (`L_` over `jie` / `Xp`): removes `path`, a folder with all in
/// it (links not followed), trying three times 50 and 100 ms apart while
/// something refills it.
async fn remove_tree(path: &Path) -> Result<()> {
    for attempt in 1..=3u64 {
        let mut emptied = true;
        if remove_entry(path)? == Removal::Directory {
            if let Err(error) = std::fs::remove_dir_all(path) {
                if error.kind() != std::io::ErrorKind::DirectoryNotEmpty {
                    return Err(error.into());
                }
                emptied = false;
            }
        }
        match std::fs::symlink_metadata(path) {
            Err(error) if is_missing(&error) => return Ok(()),
            Err(error)
                if emptied
                    && cfg!(windows)
                    && matches!(
                        error.kind(),
                        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ResourceBusy
                    ) =>
            {
                return Ok(())
            }
            Err(error) => return Err(error.into()),
            Ok(_) => {}
        }
        if attempt == 3 {
            return Err(ClaudeSDKError::ts_io(
                std::io::ErrorKind::DirectoryNotEmpty,
                format!(
                    "'{}' is still on disk after three tries to delete it. A program may be writing to it, such as a running Claude Code session, or you may not have permission to change it. Stop that program or fix the permissions, then delete it yourself.",
                    path.display()
                ),
                Some("ENOTEMPTY"),
                Some("removeTree: still on disk after three tries"),
            ));
        }
        tokio::time::sleep(std::time::Duration::from_millis(attempt * 50)).await;
    }
    Ok(())
}

/// A folder's entry names (`readdir`).
fn entry_names(dir: &Path) -> std::io::Result<Vec<std::ffi::OsString>> {
    std::fs::read_dir(dir)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect()
}

/// TS `Nie`: `<config>/state/deleted-transcripts`.
fn tombstone_dir(projects: &Projects) -> PathBuf {
    let config = projects.dir.parent().unwrap_or(&projects.dir);
    config.join("state").join("deleted-transcripts")
}

/// TS `Mie`: the tombstone of `key` (its lowercase SHA-256).
fn tombstone(projects: &Projects, key: &str) -> PathBuf {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(key.to_lowercase().as_bytes());
    tombstone_dir(projects).join(format!("{digest:x}"))
}

fn base_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// TS `path.dirname`: the root is its own parent.
fn dir_name(path: &Path) -> &Path {
    path.parent().unwrap_or(path)
}

/// TS `Uie`: the tombstone of `<folder>/<id>.jsonl`.
fn folder_tombstone(projects: &Projects, transcript: &Path) -> PathBuf {
    let key = format!(
        "{}/{}",
        base_name(dir_name(transcript)),
        base_name(transcript)
    );
    tombstone(projects, &key)
}

/// TS `Qie` (with `Fie`, `Cft`): before a transcript is deleted, empty
/// tombstones (mode 0600, touched now) for `<folder>/<id>.jsonl` and
/// `<id>.jsonl`, and for the folder's real name when it differs. Failures
/// are ignored.
fn write_tombstones(projects: &Projects, transcript: &Path) {
    let folder = dir_name(transcript);
    let real = std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    let mut paths = vec![transcript.to_path_buf()];
    if base_name(&real) != base_name(folder) {
        paths.push(real.join(base_name(transcript)));
    }
    let dir = tombstone_dir(projects);
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    let _ = builder.create(&dir);
    for path in paths {
        for mark in [
            folder_tombstone(projects, &path),
            tombstone(projects, &base_name(&path)),
        ] {
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            let _ = options.open(&mark);
            touch(&mark);
        }
    }
}

/// `fs.lutimes(path, now, now)`, errors ignored.
fn touch(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        if let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) {
            // SAFETY: a valid C string; null times mean now.
            unsafe {
                libc::utimensat(
                    libc::AT_FDCWD,
                    path.as_ptr(),
                    std::ptr::null(),
                    libc::AT_SYMLINK_NOFOLLOW,
                );
            }
        }
    }
    #[cfg(not(unix))]
    if let Ok(file) = std::fs::OpenOptions::new().write(true).open(path) {
        let _ = file.set_modified(std::time::SystemTime::now());
    }
}

/// TS `_p` reads `kind: "directory"`: `readlink` fails with `EINVAL` (the
/// path exists and is no link).
fn is_unlinked(path: &Path) -> bool {
    match std::fs::read_link(path) {
        Ok(_) => false,
        #[cfg(unix)]
        Err(error) => error.raw_os_error() == Some(libc::EINVAL),
        // ERROR_NOT_A_REPARSE_POINT, which libuv maps to `EINVAL`.
        #[cfg(not(unix))]
        Err(error) => {
            error.raw_os_error() == Some(4390) || error.kind() == std::io::ErrorKind::InvalidInput
        }
    }
}

/// TS `/^<id>\..*jsonl/i`: another transcript of the session.
fn names_transcript(name: &str, session_id: &str) -> bool {
    let Some(rest) = name
        .get(..session_id.len())
        .filter(|head| head.eq_ignore_ascii_case(session_id))
        .and_then(|_| name[session_id.len()..].strip_prefix('.'))
    else {
        return false;
    };
    let line = rest
        .find(['\n', '\r', '\u{2028}', '\u{2029}'])
        .map_or(rest, |end| &rest[..end]);
    line.as_bytes()
        .windows(5)
        .any(|w| w.eq_ignore_ascii_case(b"jsonl"))
}

/// TS `/^<id>(\.superseded-\d+)?$/`: the session's folder or a
/// superseded copy of it.
fn names_session_folder(name: &str, session_id: &str) -> bool {
    match name.strip_prefix(session_id) {
        Some("") => true,
        Some(rest) => rest
            .strip_prefix(".superseded-")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())),
        None => false,
    }
}

pub(crate) async fn delete_session_in(
    projects: &Projects,
    session_id: &str,
    directory: Option<&str>,
) -> Result<()> {
    if !is_valid_uuid(session_id) {
        return Err(invalid_session_id(
            session_id,
            Some("deleteSession: invalid sessionId (must be a UUID)"),
        ));
    }
    let dirs = delete_dirs(projects, directory).await;
    let file_name = format!("{session_id}.jsonl");
    let mut deleted = false;
    for dir in &dirs {
        // TS `vft`: `<id>.jsonl.superseded-rc-*` go first.
        let superseded = format!("{file_name}.superseded-rc-");
        for name in entry_names(dir).unwrap_or_default() {
            if name.to_string_lossy().starts_with(&superseded) {
                match std::fs::remove_file(dir.join(&name)) {
                    Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                        return Err(error.into())
                    }
                    _ => {}
                }
            }
        }
        let path = dir.join(&file_name);
        let size = match std::fs::metadata(&path) {
            Ok(meta) => meta.len(),
            Err(error) if is_missing(&error) => continue,
            Err(error) => return Err(error.into()),
        };
        if size == 0 {
            continue;
        }
        write_tombstones(projects, &path);
        match std::fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
        remove_tree(&dir.join(session_id)).await?;
        deleted = true;
        break;
    }

    // Leftovers: the session folder where a tombstone says the transcript
    // was deleted, and `<id>` / `<id>.superseded-N` folders once no
    // project folder holds a transcript of the session.
    let mut leftovers: Vec<PathBuf> = Vec::new();
    let add = |path: PathBuf, list: &mut Vec<PathBuf>| {
        if !list.contains(&path) {
            list.push(path);
        }
    };
    if !deleted {
        for dir in &dirs {
            let mark = folder_tombstone(projects, &dir.join(&file_name));
            if std::fs::symlink_metadata(mark).is_ok() {
                add(dir.join(session_id), &mut leftovers);
            }
        }
    }
    let names = if deleted || !leftovers.is_empty() {
        entry_names(&projects.dir).ok()
    } else {
        None
    };
    if let Some(names) = names {
        let mut folders: Vec<PathBuf> = Vec::new();
        for dir in dirs
            .iter()
            .cloned()
            .chain(names.iter().map(|name| projects.dir.join(name)))
        {
            add(dir, &mut folders);
        }
        let mut swept: Vec<PathBuf> = Vec::new();
        for folder in folders {
            let searched = dirs.contains(&folder);
            if !searched && swept.is_empty() {
                break;
            }
            let entries = match entry_names(&folder) {
                Ok(entries) => entries,
                Err(error) if error.kind() == std::io::ErrorKind::NotADirectory => Vec::new(),
                Err(_) => {
                    swept.clear();
                    break;
                }
            };
            if entries
                .iter()
                .any(|name| names_transcript(&name.to_string_lossy(), session_id))
            {
                swept.clear();
                break;
            }
            if searched {
                for name in &entries {
                    if names_session_folder(&name.to_string_lossy(), session_id) {
                        swept.push(folder.join(name));
                    }
                }
            }
        }
        for path in swept {
            add(path, &mut leftovers);
        }
    }
    for path in leftovers {
        // Only inside a real project folder of the real config folder.
        let folder = dir_name(&path);
        let projects_dir = dir_name(folder);
        if !is_unlinked(projects_dir) || !is_unlinked(folder) {
            continue;
        }
        let config = std::fs::canonicalize(dir_name(projects_dir)).ok();
        let real = std::fs::canonicalize(folder).ok();
        if real.is_none() || real.as_deref().map(|r| dir_name(dir_name(r))) != config.as_deref() {
            continue;
        }
        let removal = remove_entry(&path)?;
        if removal == Removal::Directory {
            remove_tree(&path).await?;
        }
        deleted |= removal != Removal::Absent;
    }
    if deleted {
        Ok(())
    } else {
        Err(not_found_for(session_id, directory, None))
    }
}
