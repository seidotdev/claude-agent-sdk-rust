//! Local-disk `fork_session`.

use crate::error::{ClaudeSDKError, Result};
use crate::internal::sessions_fs::find_fork_source;
use crate::sessions::fork_core::{
    build_fork_entries, derive_title_from_bytes, ForkSessionResult, ForkSource,
};
use crate::sessions::js::json_stringify;
use crate::sessions::lite::sidecar_title;
use crate::sessions::paths::{is_valid_uuid, Projects};

/// Fork a session into a new branch with fresh UUIDs (TS `kY`). The fork is
/// written next to the source transcript as `<new id>.jsonl` (mode 0600).
pub async fn fork_session(
    session_id: &str,
    directory: Option<&str>,
    up_to_message_id: Option<&str>,
    title: Option<&str>,
) -> Result<ForkSessionResult> {
    if !is_valid_uuid(session_id) {
        return Err(ClaudeSDKError::telemetry_safe(
            format!("Invalid sessionId: {session_id}"),
            "forkSession: invalid sessionId (not a UUID)",
        ));
    }

    let Some((content, project_dir)) =
        find_fork_source(&Projects::from_env(), session_id, directory).await
    else {
        let suffix = directory
            .filter(|dir| !dir.is_empty())
            .map(|dir| format!(" in project directory for {dir}"))
            .unwrap_or_default();
        return Err(ClaudeSDKError::IO(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("Session {session_id} not found{suffix}"),
        )));
    };
    let file_path = project_dir.join(format!("{session_id}.jsonl"));
    let (forked_session_id, entries) = build_fork_entries(
        ForkSource::from_bytes(&content, session_id),
        session_id,
        up_to_message_id,
        title,
        || derive_title_from_bytes(&content, sidecar_title(&file_path, session_id)),
    )?;

    // TS `zBe`: one `JSON.stringify` line per entry.
    let data: String = entries
        .into_iter()
        .map(|entry| json_stringify(&serde_json::Value::Object(entry)) + "\n")
        .collect();
    write_file(
        &project_dir.join(format!("{forked_session_id}.jsonl")),
        data.as_bytes(),
    )?;

    Ok(ForkSessionResult {
        session_id: forked_session_id,
    })
}

/// Write `data` to `path` as a `"w"` stream with mode 0600 does.
fn write_file(path: &std::path::Path, data: &[u8]) -> Result<()> {
    use std::io::Write;

    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(data)?;
    Ok(())
}
