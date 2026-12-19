//! Materialize a `SessionStore`-backed resume into a temp `CLAUDE_CONFIG_DIR`
//! (TS `kie`, with the session choice of `lft` / `vie`).

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::error::{ClaudeSDKError, Result};
use crate::session_store::{
    store_project_key, SessionKey, SessionListSubkeysKey, SessionStoreEntry, SessionStoreHandle,
};
use crate::sessions::js::{
    json_parse_keeping, json_stringify, json_stringify_keeping, prop, truthy,
};
use crate::sessions::paths::is_valid_uuid;
use crate::types::ClaudeAgentOptions;

/// TS `_U`.
const RESUME_PREFIX: &str = "claude-resume-";

/// TS `mT`: the OAuth environments whose files sit beside the default ones.
const OAUTH_SUFFIXES: [&str; 4] = ["", "-staging-oauth", "-local-oauth", "-custom-oauth"];

/// TS `Vpt`: user-settings keys that misbehave under a redirected
/// `CLAUDE_CONFIG_DIR`.
const RESUME_SETTINGS_STRIPPED_KEYS: [&str; 3] = [
    "enabledPlugins",
    "extraKnownMarketplaces",
    "additionalMarketplaces",
];

#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct MaterializedResume {
    /// TS `configDir`: `<root>/.claude/claude-resume-<8 hex>`, the
    /// `CLAUDE_CONFIG_DIR` the CLI gets.
    pub config_dir: PathBuf,
    /// TS `root`: `<tmpdir>/claude-resume-<uuid>`, removed by cleanup.
    pub root: PathBuf,
    pub resume_session_id: String,
}

impl MaterializedResume {
    /// TS `cR`: remove the root, retrying a busy tree up to 4 times.
    pub async fn cleanup(&self) {
        for attempt in 1.. {
            match remove_tree(&self.root) {
                Some(code) if attempt < 5 && RETRIED_REMOVE_ERRORS.contains(&code) => {
                    tokio::time::sleep(Duration::from_millis(attempt * 100)).await;
                }
                _ => return,
            }
        }
    }

    /// TS `ift`: [`Self::cleanup`] once the CLI has exited, in the
    /// background (no exit watch: at once).
    pub(crate) fn spawn_cleanup_after_exit(self, exit: Option<tokio::sync::watch::Receiver<bool>>) {
        tokio::spawn(async move {
            if let Some(exit) = exit {
                crate::internal::transport::cli_exited(exit).await;
            }
            self.cleanup().await;
        });
    }

    /// [`Self::cleanup`] for callers without a Tokio runtime (a `Drop`):
    /// the retries run on a thread, as TS runs them in the background.
    pub fn cleanup_blocking(&self) {
        let root = self.root.clone();
        std::thread::spawn(move || {
            for attempt in 1.. {
                match remove_tree(&root) {
                    Some(code) if attempt < 5 && RETRIED_REMOVE_ERRORS.contains(&code) => {
                        std::thread::sleep(Duration::from_millis(attempt * 100));
                    }
                    _ => return,
                }
            }
        });
    }
}

/// TS `sft`: the `fs.rm` error codes `cR` retries.
const RETRIED_REMOVE_ERRORS: [&str; 5] = ["EBUSY", "EMFILE", "ENFILE", "ENOTEMPTY", "EPERM"];

/// `fs.rm(path, {recursive: true, force: true})`: the error code of a
/// failure, `None` on success or when nothing was there.
fn remove_tree(path: &Path) -> Option<&'static str> {
    match std::fs::remove_dir_all(path) {
        Ok(()) => None,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => Some(error_code(&error)),
    }
}

/// The node error code of an I/O error, for the codes `cR` retries.
fn error_code(error: &std::io::Error) -> &'static str {
    #[cfg(unix)]
    let code = match error.raw_os_error() {
        Some(libc::EBUSY) => "EBUSY",
        Some(libc::EMFILE) => "EMFILE",
        Some(libc::ENFILE) => "ENFILE",
        Some(libc::ENOTEMPTY) => "ENOTEMPTY",
        Some(libc::EPERM) => "EPERM",
        _ => "",
    };
    #[cfg(not(unix))]
    let code = match error.kind() {
        std::io::ErrorKind::ResourceBusy => "EBUSY",
        std::io::ErrorKind::DirectoryNotEmpty => "ENOTEMPTY",
        std::io::ErrorKind::PermissionDenied => "EPERM",
        _ => "",
    };
    code
}

/// Removes a half-built resume root (it may already hold
/// `.credentials.json`) unless disarmed, including when the future building
/// it is dropped mid-flight, so cancellation cleans up too (TS `kie`'s
/// `catch` runs `cR`).
struct TempDirGuard {
    path: Option<PathBuf>,
}

impl TempDirGuard {
    fn disarm(mut self) -> PathBuf {
        self.path.take().expect("guard is armed")
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

/// The session a store-backed `resume` / `continue` names, materialized
/// (TS `lft`, `vie`). `None` when there is nothing to materialize: the CLI
/// then starts with the options as given.
pub async fn materialize_resume_session(
    options: &ClaudeAgentOptions,
) -> Result<Option<MaterializedResume>> {
    let Some(store) = options.session_store.clone() else {
        return Ok(None);
    };
    let resume = options.resume.as_deref().filter(|id| !id.is_empty());
    if resume.is_none() && !options.continue_conversation {
        return Ok(None);
    }
    let cwd = node_resolve(&node_cwd(), options.cwd.as_deref().unwrap_or("."));
    let timeout_ms = options.load_timeout_ms;
    let session_id = match resume {
        Some(id) => id.to_string(),
        None => {
            let project_key = store_project_key(&cwd, options.env.as_ref());
            let mut sessions = with_timeout(
                store.list_sessions(&project_key),
                timeout_ms,
                format!("SessionStore.listSessions() timed out after {timeout_ms}ms"),
            )
            .await?;
            // TS `.slice().sort((a, b) => b.mtime - a.mtime)[0]` (stable).
            sessions.sort_by_key(|session| std::cmp::Reverse(session.mtime));
            match sessions.into_iter().next() {
                Some(newest) if !newest.session_id.is_empty() => newest.session_id,
                _ => return Ok(None),
            }
        }
    };
    let Some((config_dir, root)) =
        materialize(&store, &session_id, &cwd, options.env.as_ref(), timeout_ms).await?
    else {
        return Ok(None);
    };
    Ok(Some(MaterializedResume {
        config_dir,
        root,
        resume_session_id: session_id,
    }))
}

/// The options the CLI starts with: `--resume <id>`, and the materialized
/// `CLAUDE_CONFIG_DIR` with the caller's secure-storage dir, so its
/// Keychain item stays the one it reads (TS `lft`'s `updateResume` and
/// `updateEnv`, or `vU` with `resumeConfigDir`).
pub fn apply_materialized_options(
    options: &ClaudeAgentOptions,
    materialized: &MaterializedResume,
) -> ClaudeAgentOptions {
    let mut options = options.clone();
    let caller = |name: &str| options.env.as_ref().and_then(|env| env.get(name).cloned());
    let secure_storage = caller("CLAUDE_SECURESTORAGE_CONFIG_DIR")
        .or_else(|| caller("CLAUDE_CONFIG_DIR"))
        .or_else(|| std::env::var("CLAUDE_SECURESTORAGE_CONFIG_DIR").ok())
        .or_else(|| std::env::var("CLAUDE_CONFIG_DIR").ok())
        .unwrap_or_default();
    // On top of the environment the CLI would get anyway (TS sets them on
    // the final env); inserting into `None` would replace everything else.
    let env = options
        .env
        .get_or_insert_with(crate::internal::transport::process_env);
    env.insert(
        "CLAUDE_CONFIG_DIR".to_string(),
        materialized.config_dir.to_string_lossy().into_owned(),
    );
    env.insert(
        "CLAUDE_SECURESTORAGE_CONFIG_DIR".to_string(),
        secure_storage,
    );
    options.resume = Some(materialized.resume_session_id.clone());
    // TS never passes `--continue` with a session store.
    options.continue_conversation = false;
    options
}

/// TS `kie`: write the session (and its subagent transcripts) under a fresh
/// config dir seeded with the caller's auth files. `(config dir, root)`, or
/// `None` for an invalid id or an empty session.
async fn materialize(
    store: &SessionStoreHandle,
    session_id: &str,
    cwd: &Path,
    env: Option<&HashMap<String, String>>,
    timeout_ms: i32,
) -> Result<Option<(PathBuf, PathBuf)>> {
    if !is_valid_uuid(session_id) {
        return Ok(None);
    }
    let project_key = store_project_key(cwd, env);
    let entries = with_timeout(
        store.load(SessionKey {
            project_key: project_key.clone(),
            session_id: session_id.to_string(),
            subpath: None,
        }),
        timeout_ms,
        format!("SessionStore.load() timed out after {timeout_ms}ms for session {session_id}"),
    )
    .await?;
    let Some(entries) = entries.filter(|entries| !entries.is_empty()) else {
        return Ok(None);
    };

    let id = uuid::Uuid::new_v4().to_string();
    let root = node_resolve(&node_tmpdir(), &format!("{RESUME_PREFIX}{id}"));
    let config_dir = root
        .join(".claude")
        .join(format!("{RESUME_PREFIX}{}", &id[..8]));
    // From here until it is handed to the caller, the root is removed on
    // any exit: an error, a panic, or the future being dropped.
    let guard = TempDirGuard {
        path: Some(root.clone()),
    };
    let project_dir = config_dir.join("projects").join(&project_key);
    create_private_dirs(&project_dir)?;
    write_jsonl(&project_dir.join(format!("{session_id}.jsonl")), &entries)?;
    copy_auth_files(&config_dir, env).await?;
    if store.supports_list_subkeys() {
        materialize_subkeys(
            store,
            &project_key,
            session_id,
            &project_dir.join(session_id),
            timeout_ms,
        )
        .await?;
    }
    Ok(Some((config_dir, guard.disarm())))
}

/// TS `Zpt`: each subagent transcript and its `.meta.json` sidecar.
async fn materialize_subkeys(
    store: &SessionStoreHandle,
    project_key: &str,
    session_id: &str,
    session_dir: &Path,
    timeout_ms: i32,
) -> Result<()> {
    let subkeys = with_timeout(
        store.list_subkeys(SessionListSubkeysKey {
            project_key: project_key.to_string(),
            session_id: session_id.to_string(),
        }),
        timeout_ms,
        format!(
            "SessionStore.listSubkeys() timed out after {timeout_ms}ms for session {session_id}"
        ),
    )
    .await?;
    for subpath in subkeys {
        if !is_safe_subpath(&subpath, session_dir) {
            tracing::warn!("[SessionStore] skipping unsafe subpath from listSubkeys: {subpath}");
            continue;
        }
        let transcript_file = node_resolve(session_dir, &format!("{subpath}.jsonl"));
        let Some(entries) = with_timeout(
            store.load(SessionKey {
                project_key: project_key.to_string(),
                session_id: session_id.to_string(),
                subpath: Some(subpath.clone()),
            }),
            timeout_ms,
            format!(
                "SessionStore.load() timed out after {timeout_ms}ms for session {session_id} subpath {subpath}"
            ),
        )
        .await?
        .filter(|entries| !entries.is_empty()) else {
            continue;
        };

        // TS `hh`: an `agent_metadata` entry.
        let (metadata, transcript): (Vec<_>, Vec<_>) = entries
            .into_iter()
            .partition(|entry| entry.get("type").and_then(Value::as_str) == Some("agent_metadata"));
        if !transcript.is_empty() {
            if let Some(parent) = transcript_file.parent() {
                std::fs::create_dir_all(parent)?;
            }
            write_jsonl(&transcript_file, &transcript)?;
        }
        if let Some(mut metadata) = metadata.into_iter().last() {
            let meta_file = node_resolve(session_dir, &format!("{subpath}.meta.json"));
            if let Some(parent) = meta_file.parent() {
                std::fs::create_dir_all(parent)?;
            }
            metadata.shift_remove("type");
            write_new_private(
                &meta_file,
                json_stringify(&Value::Object(metadata)).as_bytes(),
            )?;
        }
    }
    Ok(())
}

/// TS `Zpt`'s check: a relative subpath without a `..` segment (either
/// separator) whose `<subpath>.jsonl` resolves under `session_dir`.
pub(crate) fn is_safe_subpath(subpath: &str, session_dir: &Path) -> bool {
    let target = node_resolve(session_dir, &format!("{subpath}.jsonl"));
    !subpath.is_empty()
        && !Path::new(subpath).has_root()
        && !subpath.split(['/', '\\']).any(|segment| segment == "..")
        && target.to_string_lossy().starts_with(&format!(
            "{}{}",
            session_dir.to_string_lossy(),
            std::path::MAIN_SEPARATOR
        ))
}

/// `mkdir(path, {recursive: true, mode: 0o700})`.
fn create_private_dirs(path: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

/// `writeFile(path, data, {mode: 0o600})`: the mode applies to a new file.
fn write_new_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    std::io::Write::write_all(&mut options.open(path)?, data)
}

/// TS `nc`: one `JSON.stringify` line per entry, mode 0600.
fn write_jsonl(path: &Path, entries: &[SessionStoreEntry]) -> Result<()> {
    let mut out = String::new();
    for entry in entries {
        out.push_str(&json_stringify(&Value::Object(entry.clone())));
        out.push('\n');
    }
    write_new_private(path, out.as_bytes())?;
    Ok(())
}

/// TS `_o`: the store call, or the `label` error once `timeout_ms` passes
/// (node's `setTimeout` waits at least 1 ms).
async fn with_timeout<F, T>(future: F, timeout_ms: i32, label: String) -> Result<T>
where
    F: std::future::Future<Output = Result<T>>,
{
    let wait = Duration::from_millis(u64::try_from(timeout_ms).unwrap_or(0).max(1));
    tokio::time::timeout(wait, future)
        .await
        .unwrap_or(Err(ClaudeSDKError::Session(label)))
}

/// TS `kie`'s auth seeding: `.credentials.json` (refresh tokens removed;
/// from the macOS Keychain when the caller has no config dir or API key),
/// `.claude.json` and its OAuth-environment variants, `.config.json`, user
/// `settings.json` / `cowork_settings.json` with plugin declarations
/// stripped, and `state/hybrid-settings*.json`.
pub(crate) async fn copy_auth_files(
    config_dir: &Path,
    env: Option<&HashMap<String, String>>,
) -> Result<()> {
    let caller_env = |name: &str| match env {
        Some(env) => env.get(name).cloned(),
        None => std::env::var(name).ok(),
    };
    // `env?.CLAUDE_CONFIG_DIR ?? process.env.CLAUDE_CONFIG_DIR`.
    let caller_config_dir = env
        .and_then(|env| env.get("CLAUDE_CONFIG_DIR").cloned())
        .or_else(|| std::env::var("CLAUDE_CONFIG_DIR").ok())
        .filter(|dir| !dir.is_empty());
    let home = node_homedir();
    let source = match &caller_config_dir {
        Some(dir) => PathBuf::from(dir),
        None => node_resolve(&home, ".claude"),
    };
    let global = match &caller_config_dir {
        Some(dir) => PathBuf::from(dir),
        None => home,
    };

    let mut credentials = match std::fs::read(source.join(".credentials.json")) {
        Ok(bytes) => Some(String::from_utf8_lossy(&bytes).into_owned()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let set = |name: &str| truthy(caller_env(name).map(Value::String).as_ref());
    if caller_config_dir.is_none() && !set("ANTHROPIC_API_KEY") && !set("CLAUDE_CODE_OAUTH_TOKEN") {
        if let Some(keychain) = super::keychain::read_credentials().await? {
            credentials = Some(keychain);
        }
    }
    if let Some(credentials) = credentials.filter(|text| !text.is_empty()) {
        write_new_private(
            &config_dir.join(".credentials.json"),
            redact_credentials(&credentials).as_bytes(),
        )?;
    }

    copy_if_present(
        &global.join(".claude.json"),
        &config_dir.join(".claude.json"),
        None,
    );
    copy_if_present(
        &source.join(".config.json"),
        &config_dir.join(".config.json"),
        None,
    );
    for suffix in OAUTH_SUFFIXES.iter().filter(|suffix| !suffix.is_empty()) {
        let name = format!(".claude{suffix}.json");
        copy_if_present(&global.join(&name), &config_dir.join(&name), None);
    }
    for name in ["settings.json", "cowork_settings.json"] {
        copy_if_present(
            &source.join(name),
            &config_dir.join(name),
            Some(strip_settings_for_resume),
        );
    }
    for suffix in OAUTH_SUFFIXES {
        let name = format!("hybrid-settings{suffix}.json");
        let src = source.join("state").join(&name);
        if std::fs::symlink_metadata(&src).is_ok_and(|meta| meta.is_file()) {
            create_private_dirs(&config_dir.join("state"))?;
            copy_if_present(&src, &config_dir.join("state").join(&name), None);
        }
    }
    Ok(())
}

/// TS `bie`: drop `enabledPlugins`, `extraKnownMarketplaces`,
/// `additionalMarketplaces` and `env.CLAUDE_CONFIG_DIR`. Content that is
/// not a JSON object, or needs no change, is returned untouched.
pub(crate) fn strip_settings_for_resume(content: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(content);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let Some(Value::Object(mut settings)) = json_parse_keeping(text) else {
        return content.to_vec();
    };
    let mut stripped = false;
    for key in RESUME_SETTINGS_STRIPPED_KEYS {
        stripped |= settings.shift_remove(key).is_some();
    }
    if let Some(Value::Object(env)) = settings.get_mut("env") {
        stripped |= env.shift_remove("CLAUDE_CONFIG_DIR").is_some();
    }
    if !stripped {
        return content.to_vec();
    }
    json_stringify_keeping(&Value::Object(settings)).into_bytes()
}

/// TS `Ypt`: drop the refresh tokens of `claudeAiOauth`, `hybridOauth` and
/// a cloud-bound `hybridGatewayIdp`, and the whole `chatHistoryOauth`.
/// Unchanged (or unparsable) content is written as read.
pub(crate) fn redact_credentials(content: &str) -> String {
    let Some(Value::Object(mut credentials)) = json_parse_keeping(content) else {
        return content.to_string();
    };
    let gateway = credentials.get("hybridGatewayIdp");
    let cloud_gateway = matches!(prop(gateway, "binding"), Some(Value::Object(_)))
        && truthy(prop(prop(gateway, "binding"), "cloud"));
    let mut changed = false;
    for name in ["claudeAiOauth", "hybridOauth", "hybridGatewayIdp"] {
        if name == "hybridGatewayIdp" && !cloud_gateway {
            continue;
        }
        if let Some(Value::Object(section)) = credentials.get_mut(name) {
            if truthy(section.get("refreshToken")) {
                section.shift_remove("refreshToken");
                changed = true;
            }
        }
    }
    changed |= credentials.shift_remove("chatHistoryOauth").is_some();
    if changed {
        json_stringify_keeping(&Value::Object(credentials))
    } else {
        content.to_string()
    }
}

/// A content transform applied while copying a file.
type Transform = fn(&[u8]) -> Vec<u8>;

/// TS `Cu`: copy (`copyFile`, which keeps the mode) or transform (written
/// with mode 0600). A missing source is skipped silently; any other failure
/// removes the destination and is logged.
fn copy_if_present(src: &Path, dst: &Path, transform: Option<Transform>) {
    let result = match transform {
        Some(transform) => {
            std::fs::read(src).and_then(|content| write_new_private(dst, &transform(&content)))
        }
        None => std::fs::copy(src, dst).map(|_| ()),
    };
    match result {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            let _ = std::fs::remove_file(dst);
            tracing::debug!("sessionStore resume: skipping {} ({error})", src.display());
        }
    }
}

/// `process.cwd()`.
fn node_cwd() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"))
}

/// `os.homedir()` (libuv `uv_os_homedir`): `HOME` (`USERPROFILE` on
/// Windows) whenever it is set, even empty, else the account's home.
pub(crate) fn node_homedir() -> PathBuf {
    let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(name)
        .map(PathBuf::from)
        .or_else(dirs::home_dir)
        .unwrap_or_default()
}

/// `os.tmpdir()`: `TMPDIR`, `TMP` or `TEMP`, else `/tmp`, without a
/// trailing slash.
fn node_tmpdir() -> PathBuf {
    if cfg!(windows) {
        return std::env::temp_dir();
    }
    let dir = ["TMPDIR", "TMP", "TEMP"]
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|dir| !dir.is_empty()))
        .unwrap_or_else(|| "/tmp".to_string());
    match dir.strip_suffix('/') {
        Some(trimmed) if !trimmed.is_empty() => PathBuf::from(trimmed),
        _ => PathBuf::from(dir),
    }
}

/// `path.resolve(base, path)`: `path` against `base`, with `.` and `..`
/// segments resolved lexically.
pub(crate) fn node_resolve(base: &Path, path: &str) -> PathBuf {
    let mut resolved = PathBuf::new();
    for component in base.join(path).components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                resolved.pop();
            }
            other => resolved.push(other.as_os_str()),
        }
    }
    resolved
}
