use sei_claude_agent_sdk::sessions::{
    archive_session, delete_session, fork_session, get_session_info, get_session_messages,
    get_subagent_messages, list_sessions, list_subagents, rename_session, tag_session,
    unarchive_session, ListSessionsOptions, SessionMutationOptions, SessionQueryOptions,
};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use tokio::sync::{Mutex, MutexGuard};

static ENV_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn unique_tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "claude-agent-sdk-rust-local-sessions-{name}-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::canonicalize(dir).unwrap()
}

async fn env_lock() -> MutexGuard<'static, ()> {
    ENV_LOCK.get_or_init(|| Mutex::new(())).lock().await
}

struct EnvGuard {
    old: Option<std::ffi::OsString>,
}

impl EnvGuard {
    fn set(config: &Path) -> Self {
        let old = std::env::var_os("CLAUDE_CONFIG_DIR");
        std::env::set_var("CLAUDE_CONFIG_DIR", config);
        Self { old }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        if let Some(old) = &self.old {
            std::env::set_var("CLAUDE_CONFIG_DIR", old);
        } else {
            std::env::remove_var("CLAUDE_CONFIG_DIR");
        }
    }
}

fn write_jsonl(path: &Path, entries: &[serde_json::Value]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut content = String::new();
    for entry in entries {
        content.push_str(&serde_json::to_string(entry).unwrap());
        content.push('\n');
    }
    std::fs::write(path, content).unwrap();
}

fn read_lines(path: &Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn query_opts(session_id: &str) -> SessionQueryOptions {
    let mut options = SessionQueryOptions::new(session_id);
    options.include_messages = true;
    options
}

fn mutation_opts(session_id: &str) -> SessionMutationOptions {
    SessionMutationOptions::new(session_id)
}

fn query_opts_for_dir(session_id: &str, directory: &Path) -> SessionQueryOptions {
    let mut options = query_opts(session_id);
    options.directory = Some(directory.to_string_lossy().to_string());
    options
}

fn project_dir_for(config: &Path, project: &Path) -> PathBuf {
    config
        .join("projects")
        .join(sei_claude_agent_sdk::project_key_for_directory(Some(
            project,
        )))
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[tokio::test]
async fn list_and_info_return_session_info_from_lite_parse() {
    let _lock = env_lock().await;
    let root = unique_tmp("list");
    let config = root.join(".claude");
    let _guard = EnvGuard::set(&config);
    let session_id = new_id();
    let transcript = config
        .join("projects")
        .join("-Users-test-project")
        .join(format!("{session_id}.jsonl"));
    write_jsonl(
        &transcript,
        &[
            json!({"type": "permission-mode", "mode": "default"}),
            json!({
                "type": "user",
                "uuid": "u1",
                "parentUuid": null,
                "sessionId": session_id,
                "cwd": "/Users/test/project",
                "gitBranch": "main",
                "timestamp": "2026-01-01T00:00:00Z",
                "message": {"role": "user", "content": "What is 2+2?"}
            }),
            json!({
                "type": "assistant",
                "uuid": "a1",
                "parentUuid": "u1",
                "sessionId": session_id,
                "gitBranch": "feature",
                "timestamp": "2026-01-01T00:00:01Z",
                "message": {"role": "assistant", "content": [{"type": "text", "text": "4"}]}
            }),
            json!({"type": "summary", "summary": "Math question"}),
        ],
    );
    let file_size = std::fs::metadata(&transcript).unwrap().len() as i64;

    let sessions = list_sessions(&ListSessionsOptions::default())
        .await
        .unwrap();
    assert_eq!(sessions.len(), 1);
    let info = &sessions[0];
    assert_eq!(info.session_id, session_id);
    assert_eq!(info.summary, "Math question");
    assert_eq!(info.custom_title, None);
    assert_eq!(info.first_prompt.as_deref(), Some("What is 2+2?"));
    assert_eq!(info.git_branch.as_deref(), Some("feature"));
    assert_eq!(info.cwd.as_deref(), Some("/Users/test/project"));
    assert_eq!(info.tag, None);
    assert_eq!(info.created_at, Some(1_767_225_600_000));
    assert_eq!(info.file_size, Some(file_size));
    assert!(info.last_modified > 0);

    let single = get_session_info(&session_id, &query_opts(&session_id))
        .await
        .unwrap()
        .expect("info");
    assert_eq!(&single, info);

    // JSON shape of SDKSessionInfo.
    let value = serde_json::to_value(info).unwrap();
    let keys: Vec<_> = value.as_object().unwrap().keys().cloned().collect();
    assert_eq!(
        keys,
        [
            "session_id",
            "summary",
            "last_modified",
            "file_size",
            "custom_title",
            "first_prompt",
            "git_branch",
            "cwd",
            "tag",
            "created_at",
            "archived"
        ]
    );
}

/// As TS `Bl` / `Tc`: the `custom-title.json` sidecar names a session whose
/// tail has no title, and a `relocated` entry moves its `cwd`.
#[tokio::test]
async fn title_sidecar_and_relocated_cwd() {
    let _lock = env_lock().await;
    let root = unique_tmp("sidecar");
    let config = root.join(".claude");
    let _guard = EnvGuard::set(&config);
    let session_id = new_id();
    let project = config.join("projects").join("-Users-test-project");
    let transcript = project.join(format!("{session_id}.jsonl"));
    write_jsonl(
        &transcript,
        &[
            json!({"type": "user", "uuid": "u1", "cwd": "/Users/test/project",
                "message": {"role": "user", "content": "hello"}}),
            json!({"type": "relocated", "sessionId": session_id, "relocatedCwd": "/Users/test/moved"}),
        ],
    );
    std::fs::create_dir_all(project.join(&session_id)).unwrap();
    std::fs::write(
        project.join(&session_id).join("custom-title.json"),
        r#"{"customTitle":"  Sidecar\u0007title ","by":"user","at":"2026-01-01T00:00:00.000Z"}"#,
    )
    .unwrap();

    let info = get_session_info(&session_id, &query_opts(&session_id))
        .await
        .unwrap()
        .expect("info");
    assert_eq!(info.custom_title.as_deref(), Some("Sidecar title"));
    assert_eq!(info.summary, "Sidecar title");
    assert_eq!(info.first_prompt.as_deref(), Some("hello"));
    assert_eq!(info.cwd.as_deref(), Some("/Users/test/moved"));

    rename_session(&session_id, "Renamed", &mutation_opts(&session_id))
        .await
        .unwrap();
    let listed = list_sessions(&ListSessionsOptions::default())
        .await
        .unwrap();
    assert_eq!(listed[0].custom_title.as_deref(), Some("Renamed"));
}

#[tokio::test]
async fn get_session_info_returns_none_for_invalid_missing_sidechain_and_empty() {
    let _lock = env_lock().await;
    let root = unique_tmp("info-none");
    let config = root.join(".claude");
    let _guard = EnvGuard::set(&config);
    let project_dir = config.join("projects").join("-proj");
    let sidechain = new_id();
    let empty = new_id();
    let metadata_only = new_id();
    write_jsonl(
        &project_dir.join(format!("{sidechain}.jsonl")),
        &[json!({"type": "user", "uuid": "u", "isSidechain": true, "message": {"content": "hi"}})],
    );
    std::fs::write(project_dir.join(format!("{empty}.jsonl")), "").unwrap();
    write_jsonl(
        &project_dir.join(format!("{metadata_only}.jsonl")),
        &[json!({"type": "permission-mode", "mode": "default"})],
    );

    for id in ["not-a-uuid", "550e8400e29b41d4a716446655440000", &new_id()] {
        assert!(get_session_info(id, &query_opts(id))
            .await
            .unwrap()
            .is_none());
    }
    for id in [&sidechain, &empty, &metadata_only] {
        assert!(get_session_info(id, &query_opts(id))
            .await
            .unwrap()
            .is_none());
    }
    assert!(list_sessions(&ListSessionsOptions::default())
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn list_sessions_sorts_pages_and_skips_non_uuid_files() {
    let _lock = env_lock().await;
    let root = unique_tmp("paging");
    let config = root.join(".claude");
    let _guard = EnvGuard::set(&config);
    let project_dir = config.join("projects").join("-proj");
    let mut ids = Vec::new();
    for idx in 0..3 {
        let id = new_id();
        let path = project_dir.join(format!("{id}.jsonl"));
        write_jsonl(
            &path,
            &[
                json!({"type": "user", "uuid": "u", "message": {"content": format!("prompt {idx}")}}),
            ],
        );
        // 0.6 ms past the second: TS reads `stat.mtime.getTime()`, which rounds.
        let mtime = std::time::SystemTime::UNIX_EPOCH
            + std::time::Duration::from_secs(1_700_000_000 + idx * 10)
            + std::time::Duration::from_micros(600);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(mtime)
            .unwrap();
        ids.push(id);
    }
    write_jsonl(
        &project_dir.join("not-a-session.jsonl"),
        &[json!({"type": "user", "uuid": "x", "message": {"content": "ignored"}})],
    );

    let all = list_sessions(&ListSessionsOptions::default())
        .await
        .unwrap();
    let listed: Vec<_> = all.iter().map(|info| info.session_id.clone()).collect();
    assert_eq!(listed, vec![ids[2].clone(), ids[1].clone(), ids[0].clone()]);
    assert_eq!(all[0].last_modified, 1_700_000_020_001);

    let page = list_sessions(&{
        let mut options = ListSessionsOptions::default();
        options.limit = Some(1);
        options.offset = Some(1);
        options
    })
    .await
    .unwrap();
    assert_eq!(page.len(), 1);
    assert_eq!(page[0].session_id, ids[1]);
}

#[tokio::test]
async fn messages_follow_parent_chain_and_return_raw_api_message() {
    let _lock = env_lock().await;
    let root = unique_tmp("messages");
    let config = root.join(".claude");
    let _guard = EnvGuard::set(&config);
    let session_id = new_id();
    let transcript = config
        .join("projects")
        .join("-proj")
        .join(format!("{session_id}.jsonl"));
    write_jsonl(
        &transcript,
        &[
            json!({"type": "user", "uuid": "u1", "parentUuid": null, "sessionId": session_id,
                   "message": {"role": "user", "content": "first"}}),
            json!({"type": "assistant", "uuid": "abandoned", "parentUuid": "u1", "sessionId": session_id,
                   "message": {"role": "assistant", "content": "old"}}),
            json!({"type": "assistant", "uuid": "a1", "parentUuid": "u1", "sessionId": session_id,
                   "message": {"role": "assistant", "model": "m", "content": [{"type": "text", "text": "hi"}]}}),
            json!({"type": "user", "uuid": "meta", "parentUuid": "a1", "isMeta": true, "sessionId": session_id,
                   "message": {"role": "user", "content": "hidden"}}),
            json!({"type": "user", "uuid": "team", "parentUuid": "meta", "teamName": "", "sessionId": session_id,
                   "message": {"role": "user", "content": "empty team name is visible"}}),
            json!({"type": "tag", "tag": "x", "sessionId": session_id}),
        ],
    );

    let messages = get_session_messages(&session_id, &query_opts(&session_id))
        .await
        .unwrap();
    let uuids: Vec<_> = messages.iter().map(|m| m.uuid.as_str()).collect();
    assert_eq!(uuids, ["u1", "a1", "team"]);
    assert_eq!(messages[1].r#type, "assistant");
    assert_eq!(messages[1].session_id, session_id);
    assert_eq!(
        serde_json::to_string(&messages[1].message).unwrap(),
        r#"{"role":"assistant","model":"m","content":[{"type":"text","text":"hi"}]}"#
    );
    assert_eq!(messages[1].parent_tool_use_id, None);
    assert_eq!(messages[1].parent_agent_id, None);
    assert_eq!(
        serde_json::to_value(&messages[0]).unwrap(),
        json!({
            "type": "user",
            "uuid": "u1",
            "session_id": session_id,
            "message": {"role": "user", "content": "first"},
            "parent_tool_use_id": null,
            "parent_agent_id": null
        })
    );

    let mut opts = query_opts(&session_id);
    opts.limit = Some(1);
    opts.offset = Some(1);
    let page = get_session_messages(&session_id, &opts).await.unwrap();
    assert_eq!(page.len(), 1);
    assert_eq!(page[0].uuid, "a1");

    // Invalid UUIDs return empty results instead of errors.
    assert!(get_session_messages("../../etc/passwd", &query_opts("x"))
        .await
        .unwrap()
        .is_empty());
    assert!(list_subagents("nope", &query_opts("x"))
        .await
        .unwrap()
        .is_empty());
}

fn parallel_turn(
    sid: &str,
    parent: &str,
    tools: usize,
    result_order: &[usize],
) -> (Vec<serde_json::Value>, Vec<serde_json::Value>) {
    let mut calls: Vec<serde_json::Value> = Vec::new();
    for i in 0..tools {
        let parent_uuid = calls
            .last()
            .map(|call| call["uuid"].clone())
            .unwrap_or(json!(parent));
        calls.push(json!({
            "type": "assistant", "uuid": format!("call-{i}"), "parentUuid": parent_uuid,
            "sessionId": sid, "timestamp": format!("2026-01-01T00:00:01.{i:03}Z"),
            "message": {"role": "assistant", "id": "msg_parallel",
                        "content": [{"type": "tool_use", "id": format!("toolu_{i}"), "name": "Read", "input": {}}]}
        }));
    }
    let results = result_order
        .iter()
        .enumerate()
        .map(|(position, i)| {
            json!({
                "type": "user", "uuid": format!("result-{i}"), "parentUuid": format!("call-{i}"),
                "sessionId": sid, "sourceToolAssistantUUID": format!("call-{i}"),
                "timestamp": format!("2026-01-01T00:00:02.{position:03}Z"),
                "message": {"role": "user",
                            "content": [{"type": "tool_result", "tool_use_id": format!("toolu_{i}"), "content": "ok"}]}
            })
        })
        .collect();
    (calls, results)
}

#[tokio::test]
async fn messages_keep_every_parallel_tool_call_and_result() {
    let _lock = env_lock().await;
    let root = unique_tmp("parallel");
    let config = root.join(".claude");
    let project = root.join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let _guard = EnvGuard::set(&config);
    for order in [[0usize, 1, 2], [2, 1, 0], [1, 2, 0], [0, 2, 1]] {
        let sid = new_id();
        let (calls, results) = parallel_turn(&sid, "prompt", 3, &order);
        let mut entries = vec![json!({"type": "user", "uuid": "prompt", "parentUuid": null,
                                      "sessionId": sid, "message": {"role": "user", "content": "read them"}})];
        entries.extend(calls);
        let last_result = results.last().unwrap()["uuid"].clone();
        entries.extend(results);
        entries.push(
            json!({"type": "assistant", "uuid": "answer", "parentUuid": last_result,
                            "sessionId": sid, "message": {"role": "assistant", "content": "done"}}),
        );
        write_jsonl(
            &project_dir_for(&config, &project).join(format!("{sid}.jsonl")),
            &entries,
        );

        let messages = get_session_messages(&sid, &query_opts_for_dir(&sid, &project))
            .await
            .unwrap();
        assert_eq!(messages.len(), 8, "order {order:?}");
        assert_eq!(messages[0].uuid, "prompt");
        let types: Vec<_> = messages[1..7].iter().map(|m| m.r#type.as_str()).collect();
        assert_eq!(
            types,
            [
                "assistant",
                "assistant",
                "assistant",
                "user",
                "user",
                "user"
            ]
        );
        assert_eq!(messages[7].uuid, "answer");
    }

    // Last-turn recovery keeps completion order.
    let sid = new_id();
    let (calls, results) = parallel_turn(&sid, "prompt", 2, &[1, 0]);
    let mut entries = vec![json!({"type": "user", "uuid": "prompt", "parentUuid": null,
                                  "sessionId": sid, "message": {"role": "user", "content": "go"}})];
    entries.extend(calls);
    entries.extend(results);
    write_jsonl(
        &project_dir_for(&config, &project).join(format!("{sid}.jsonl")),
        &entries,
    );
    let messages = get_session_messages(&sid, &query_opts_for_dir(&sid, &project))
        .await
        .unwrap();
    let uuids: Vec<_> = messages.iter().map(|m| m.uuid.as_str()).collect();
    assert_eq!(
        uuids,
        ["prompt", "call-0", "call-1", "result-1", "result-0"]
    );
}

#[tokio::test]
async fn rename_appends_custom_title_line_and_skips_empty_stubs() {
    let _lock = env_lock().await;
    let root = unique_tmp("rename");
    let config = root.join(".claude");
    let _guard = EnvGuard::set(&config);
    let session_id = new_id();
    let real = config
        .join("projects")
        .join("-real")
        .join(format!("{session_id}.jsonl"));
    let stub = config
        .join("projects")
        .join("-stub")
        .join(format!("{session_id}.jsonl"));
    write_jsonl(
        &real,
        &[json!({"type": "user", "uuid": "u", "message": {"content": "Visible prompt"}})],
    );
    std::fs::create_dir_all(stub.parent().unwrap()).unwrap();
    std::fs::write(&stub, "").unwrap();

    rename_session(
        &session_id,
        "  Caf\u{e9} title  ",
        &mutation_opts(&session_id),
    )
    .await
    .unwrap();
    let content = std::fs::read_to_string(&real).unwrap();
    let last = content.lines().last().unwrap();
    assert_eq!(
        last,
        format!(
            "{{\"type\":\"custom-title\",\"customTitle\":\"Caf\u{e9} title\",\"sessionId\":\"{session_id}\"}}"
        )
    );
    assert_eq!(std::fs::metadata(&stub).unwrap().len(), 0);

    let info = get_session_info(&session_id, &query_opts(&session_id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(info.custom_title.as_deref(), Some("Caf\u{e9} title"));
    assert_eq!(info.summary, "Caf\u{e9} title");

    let err = rename_session(&session_id, "   ", &mutation_opts(&session_id))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("title must be non-empty"));
    let err = rename_session("bad", "x", &mutation_opts("bad"))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("Invalid sessionId: bad"));
    assert_eq!(err.error_code(), None);
    // A plain `Error` in TS's local rename, unlike the store form.
    assert_eq!(err.telemetry_message(), None);

    let missing = new_id();
    let err = rename_session(&missing, "x", &mutation_opts(&missing))
        .await
        .unwrap_err();
    assert!(err.to_string().contains(&format!(
        "Session {missing} not found in any project directory"
    )));
    assert_eq!(err.error_code(), Some("SESSION_NOT_FOUND"));
    let project = root.join("p");
    std::fs::create_dir_all(&project).unwrap();
    let err = rename_session(&missing, "x", &{
        let mut options = SessionMutationOptions::new(missing.clone());
        options.directory = Some(project.to_string_lossy().to_string());
        options
    })
    .await
    .unwrap_err();
    assert!(err.to_string().contains(&format!(
        "Session {missing} not found in project directory for {}",
        project.display()
    )));
    assert_eq!(err.error_code(), Some("SESSION_NOT_FOUND"));
}

#[tokio::test]
async fn tag_lines_start_with_type_and_are_visible_to_lite_parse() {
    let _lock = env_lock().await;
    let root = unique_tmp("tag");
    let config = root.join(".claude");
    let _guard = EnvGuard::set(&config);
    let session_id = new_id();
    let transcript = config
        .join("projects")
        .join("-Users-test-project")
        .join(format!("{session_id}.jsonl"));
    write_jsonl(
        &transcript,
        &[json!({"type": "user", "uuid": "visible", "message": {"content": "Visible prompt"}})],
    );

    tag_session(
        &session_id,
        Some("  exp\u{200b}eri\u{202e}ment\u{feff}  "),
        &mutation_opts(&session_id),
    )
    .await
    .unwrap();
    let content = std::fs::read_to_string(&transcript).unwrap();
    assert_eq!(
        content.lines().nth(1).unwrap(),
        format!(r#"{{"type":"tag","tag":"experiment","sessionId":"{session_id}"}}"#)
    );
    let info = get_session_info(&session_id, &query_opts(&session_id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(info.tag.as_deref(), Some("experiment"));

    tag_session(&session_id, None, &mutation_opts(&session_id))
        .await
        .unwrap();
    let lines = read_lines(&transcript);
    assert_eq!(
        lines[2],
        json!({"type": "tag", "tag": "", "sessionId": session_id})
    );
    let info = get_session_info(&session_id, &query_opts(&session_id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(info.tag, None);

    let err = tag_session(
        &session_id,
        Some(" \u{200b}\u{200d} "),
        &mutation_opts(&session_id),
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("tag must be non-empty"));
}

#[tokio::test]
async fn delete_removes_transcript_and_errors_when_missing() {
    let _lock = env_lock().await;
    let root = unique_tmp("delete");
    let config = root.join(".claude");
    let _guard = EnvGuard::set(&config);
    let session_id = "11111111-1111-4111-8111-111111111111".to_string();
    let project_dir = config.join("projects").join("-Users-test-project");
    let transcript = project_dir.join(format!("{session_id}.jsonl"));
    let sidecar_dir = project_dir.join(&session_id);
    std::fs::create_dir_all(sidecar_dir.join("subagents")).unwrap();
    std::fs::write(sidecar_dir.join("subagents").join("agent-1.jsonl"), "{}\n").unwrap();
    std::fs::write(
        project_dir.join(format!("{session_id}.jsonl.superseded-rc-1")),
        "x",
    )
    .unwrap();
    std::fs::create_dir(project_dir.join(format!("{session_id}.superseded-2"))).unwrap();
    write_jsonl(
        &transcript,
        &[json!({"type": "user", "uuid": "u", "message": {"content": "x"}})],
    );
    let names = |dir: &Path| {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    };
    // node v26.15.0, TS 0.3.352: everything of the session goes, and the
    // tombstones of `-Users-test-project/<id>.jsonl` and `<id>.jsonl` stay.
    let tombstones = config.join("state").join("deleted-transcripts");
    let expected_tombstones = [
        "10690f4535ccec60015116b44a9e4cbacd7a598ed646650d9c3e40fdc440bdbc",
        "a965937b606f95e4d8398c3d137c4e78db6f47b44235a5f858fceeca392cb5d9",
    ];

    delete_session(&session_id, &mutation_opts(&session_id))
        .await
        .unwrap();
    assert!(names(&project_dir).is_empty());
    assert_eq!(names(&tombstones), expected_tombstones);

    // A leftover session folder goes where a tombstone marks the delete.
    std::fs::create_dir_all(sidecar_dir.join("x")).unwrap();
    delete_session(&session_id, &mutation_opts(&session_id))
        .await
        .unwrap();
    assert!(names(&project_dir).is_empty());

    let err = delete_session(&session_id, &mutation_opts(&session_id))
        .await
        .unwrap_err();
    assert!(err.to_string().contains(&format!(
        "Session {session_id} not found in any project directory"
    )));
    assert_eq!(err.error_code(), Some("SESSION_NOT_FOUND"));
    assert_eq!(err.telemetry_message(), None);
    let err = delete_session("bad", &mutation_opts("bad"))
        .await
        .unwrap_err();
    assert_eq!(
        err.telemetry_message(),
        Some("deleteSession: invalid sessionId (must be a UUID)")
    );

    // A 0-byte stub is not a session.
    std::fs::write(&transcript, "").unwrap();
    assert!(delete_session(&session_id, &mutation_opts(&session_id))
        .await
        .is_err());
    assert!(transcript.exists());
}

#[tokio::test]
async fn subagent_messages_keep_sidechain_lines_and_read_meta_sidecar() {
    let _lock = env_lock().await;
    let root = unique_tmp("subagents");
    let config = root.join(".claude");
    let _guard = EnvGuard::set(&config);
    let session_id = new_id();
    let project_dir = config.join("projects").join("-Users-test-project");
    write_jsonl(
        &project_dir.join(format!("{session_id}.jsonl")),
        &[json!({"type": "user", "uuid": "root", "message": {"content": "parent prompt"}})],
    );
    let subagent_file = project_dir
        .join(&session_id)
        .join("subagents")
        .join("workflows")
        .join("run-1")
        .join("agent-deep.jsonl");
    // Real CLI subagent transcripts set isSidechain:true on every line.
    write_jsonl(
        &subagent_file,
        &[
            json!({"type": "assistant", "uuid": "branch", "parentUuid": "missing", "isSidechain": true,
                   "message": {"content": "old branch"}}),
            json!({"type": "user", "uuid": "s1", "isSidechain": true, "sessionId": session_id,
                   "message": {"content": "sub prompt"}}),
            json!({"type": "progress", "uuid": "p1", "parentUuid": "s1", "isSidechain": true}),
            json!({"type": "assistant", "uuid": "s2", "parentUuid": "s1", "isSidechain": true,
                   "message": {"content": [{"type": "text", "text": "sub answer"}]}}),
            json!({"type": "agent-name", "agentName": "x"}),
        ],
    );
    std::fs::write(
        subagent_file.with_file_name("agent-deep.meta.json"),
        r#"{"agentType":"general","toolUseId":"toolu_parent","parentAgentId":"agent-outer"}"#,
    )
    .unwrap();
    // An aside chat's history is not a subagent (TS 0.3.353 `qO`).
    std::fs::write(
        subagent_file.with_file_name("agent-aside_chat-x-history.jsonl"),
        "{}\n",
    )
    .unwrap();

    let opts = query_opts(&session_id);
    assert_eq!(
        list_subagents(&session_id, &opts).await.unwrap(),
        vec!["deep".to_string()]
    );

    let messages = get_subagent_messages(&session_id, "deep", &opts)
        .await
        .unwrap();
    let uuids: Vec<_> = messages.iter().map(|m| m.uuid.as_str()).collect();
    assert_eq!(uuids, ["s1", "s2"]);
    assert_eq!(messages[0].session_id, session_id);
    assert_eq!(messages[1].message["content"][0]["text"], "sub answer");
    for message in &messages {
        assert_eq!(message.parent_tool_use_id.as_deref(), Some("toolu_parent"));
        assert_eq!(message.parent_agent_id.as_deref(), Some("agent-outer"));
    }

    // Corrupt sidecar degrades to no metadata.
    std::fs::write(
        subagent_file.with_file_name("agent-deep.meta.json"),
        "{not json",
    )
    .unwrap();
    let messages = get_subagent_messages(&session_id, "deep", &opts)
        .await
        .unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].parent_tool_use_id, None);

    assert!(get_subagent_messages(&session_id, "missing", &opts)
        .await
        .unwrap()
        .is_empty());
    assert!(get_subagent_messages(&session_id, "", &opts)
        .await
        .unwrap()
        .is_empty());
    assert!(get_subagent_messages("bad-id", "deep", &opts)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn directory_scoping_and_long_path_prefix_fallback() {
    let _lock = env_lock().await;
    let root = unique_tmp("directory");
    let config = root.join(".claude");
    let project_a = root.join("project-a");
    let project_b = root.join("project-b");
    std::fs::create_dir_all(&project_a).unwrap();
    std::fs::create_dir_all(&project_b).unwrap();
    let _guard = EnvGuard::set(&config);
    let session_a = new_id();
    let session_b = new_id();
    write_jsonl(
        &project_dir_for(&config, &project_a).join(format!("{session_a}.jsonl")),
        &[json!({"type": "user", "uuid": "a1", "message": {"content": "a one"}})],
    );
    write_jsonl(
        &project_dir_for(&config, &project_b).join(format!("{session_b}.jsonl")),
        &[json!({"type": "user", "uuid": "b1", "message": {"content": "b one"}})],
    );

    // A transcript in project-a's folder that records project/a, another
    // directory with the same folder name, is not listed for project-a.
    let same_name = root.join("project").join("a");
    std::fs::create_dir_all(&same_name).unwrap();
    write_jsonl(
        &project_dir_for(&config, &project_a).join(format!("{}.jsonl", new_id())),
        &[json!({"type": "user", "uuid": "c1", "cwd": same_name, "message": {"content": "c"}})],
    );

    let sessions = list_sessions(&{
        let mut options = ListSessionsOptions::default();
        options.directory = Some(project_a.to_string_lossy().to_string());
        options
    })
    .await
    .unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].session_id, session_a);
    assert!(
        get_session_messages(&session_b, &query_opts_for_dir(&session_b, &project_a))
            .await
            .unwrap()
            .is_empty()
    );

    // A >200-char project path whose on-disk dir carries a different hash
    // suffix (Bun.hash vs simpleHash) is still found by prefix, when a
    // transcript there records that path; not one that records another
    // path with the same first 200 characters.
    let long = root.join("x".repeat(240));
    let key = sei_claude_agent_sdk::project_key_for_directory(Some(&long));
    assert!(key.len() > 200);
    let long_session = new_id();
    write_jsonl(
        &config
            .join("projects")
            .join(format!("{}-otherhash", &key[..200]))
            .join(format!("{long_session}.jsonl")),
        &[json!({"type": "user", "uuid": "l1", "cwd": long, "message": {"content": "long"}})],
    );
    write_jsonl(
        &config
            .join("projects")
            .join(format!("{}-elsewhere", &key[..200]))
            .join(format!("{}.jsonl", new_id())),
        &[
            json!({"type": "user", "uuid": "l2", "cwd": root.join(format!("{}y", "x".repeat(239))),
            "message": {"content": "other"}}),
        ],
    );
    let sessions = list_sessions(&{
        let mut options = ListSessionsOptions::default();
        options.directory = Some(long.to_string_lossy().to_string());
        options
    })
    .await
    .unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].session_id, long_session);
    assert_eq!(sessions[0].cwd.as_deref(), Some(long.to_str().unwrap()));
}

fn git(dir: &Path, args: &[&str]) -> bool {
    std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

#[tokio::test]
async fn git_worktree_sessions_are_listed_and_resolved() {
    let _lock = env_lock().await;
    let root = unique_tmp("worktrees");
    let config = root.join(".claude");
    let repo = root.join("repo");
    let worktree = root.join("repo-wt");
    std::fs::create_dir_all(&repo).unwrap();
    if !(git(&repo, &["init", "-q"])
        && git(
            &repo,
            &[
                "-c",
                "user.email=t@example.com",
                "-c",
                "user.name=t",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "init",
            ],
        )
        && git(
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                worktree.to_str().unwrap(),
                "-b",
                "wt",
            ],
        ))
    {
        eprintln!("git unavailable; skipping worktree test");
        return;
    }
    let _guard = EnvGuard::set(&config);
    let main_session = new_id();
    let wt_session = new_id();
    write_jsonl(
        &project_dir_for(&config, &repo).join(format!("{main_session}.jsonl")),
        &[json!({"type": "user", "uuid": "m", "message": {"content": "main"}})],
    );
    write_jsonl(
        &project_dir_for(&config, &worktree).join(format!("{wt_session}.jsonl")),
        &[json!({"type": "user", "uuid": "w", "message": {"content": "worktree"}})],
    );

    let directory = Some(repo.to_string_lossy().to_string());
    let mut ids: Vec<_> = list_sessions(&{
        let mut options = ListSessionsOptions::default();
        options.directory = directory.clone();
        options
    })
    .await
    .unwrap()
    .into_iter()
    .map(|info| info.session_id)
    .collect();
    ids.sort();
    let mut expected = vec![main_session.clone(), wt_session.clone()];
    expected.sort();
    assert_eq!(ids, expected);

    let only_main = list_sessions(&{
        let mut options = ListSessionsOptions::default();
        options.directory = directory.clone();
        options.include_worktrees = false;
        options
    })
    .await
    .unwrap();
    assert_eq!(only_main.len(), 1);
    assert_eq!(only_main[0].session_id, main_session);

    // Lookups with the main checkout as directory fall back to worktrees.
    let messages = get_session_messages(&wt_session, &query_opts_for_dir(&wt_session, &repo))
        .await
        .unwrap();
    assert_eq!(messages.len(), 1);
    let info = get_session_info(&wt_session, &query_opts_for_dir(&wt_session, &repo))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(info.cwd.as_deref(), Some(worktree.to_str().unwrap()));
    tag_session(&wt_session, Some("wt"), &{
        let mut options = SessionMutationOptions::new(wt_session.clone());
        options.directory = directory.clone();
        options
    })
    .await
    .unwrap();
}

/// The fork's lines with new uuids as `<newN>` (in order of appearance)
/// and the current time as `<now>`.
fn normalized_fork(text: &str, kept: &[&str]) -> String {
    let uuid =
        regex::Regex::new("[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}").unwrap();
    let mut seen: Vec<String> = Vec::new();
    let text = uuid.replace_all(text, |c: &regex::Captures| {
        let id = &c[0];
        if kept.iter().any(|k| id.starts_with(k)) {
            return id.to_string();
        }
        let at = seen.iter().position(|s| s == id).unwrap_or_else(|| {
            seen.push(id.to_string());
            seen.len() - 1
        });
        format!("<new{at}>")
    });
    let now = regex::Regex::new(r#""20(2[5-9]|[3-9][0-9])-[0-9T:.-]+Z""#).unwrap();
    now.replace_all(&text, "\"<now>\"").into_owned()
}

#[tokio::test]
async fn fork_builds_fork_lines() {
    let _lock = env_lock().await;
    let root = unique_tmp("fork");
    let config = root.join(".claude");
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let _guard = EnvGuard::set(&config);
    let session_id = "11111111-1111-4111-8111-111111111111".to_string();
    let u = |n: u32| format!("00000000-0000-4000-8000-{n:012}");
    let project_dir = project_dir_for(&config, &project);
    write_jsonl(
        &project_dir.join(format!("{session_id}.jsonl")),
        &[
            json!({"type": "session-owner", "accountUuid": "acct", "restricted": ["ldr", "x"], "via": "login"}),
            json!({"type": "api-request-route", "provider": "bedrock", "credential": "weird"}),
            json!({"type": "user", "uuid": u(1), "parentUuid": null, "sessionId": session_id, "timestamp": "2024-01-01T00:00:00.000Z", "teamName": "t", "message": {"role": "user", "content": "Original prompt"}}),
            json!({"type": "progress", "uuid": u(2), "parentUuid": u(1), "sessionId": session_id}),
            json!({"type": "assistant", "uuid": u(3), "parentUuid": u(2), "sessionId": session_id, "timestamp": "2024-01-01T00:00:01.000Z", "logicalParentUuid": u(1), "message": {"id": "msg_1", "role": "assistant", "content": "two"}}),
            json!({"type": "attachment", "uuid": u(4), "parentUuid": u(3), "sessionId": session_id, "timestamp": "2024-01-01T00:00:02.000Z", "attachment": {"type": "deferred_tools_record", "nameOnlyAnnouncements": [u(1), u(99)]}}),
            json!({"type": "data-flow-records", "v": 1, "sessionId": session_id, "records": [{"tool_use_id": "toolu_1", "tool_name": "Bash"}, {"response_id": "msg_1", "listed": []}]}),
            json!({"type": "derived-from", "v": 1, "sessionId": session_id, "sessions": [{"type": "claude_code_session", "id": "22222222-2222-4222-8222-222222222222", "via": "resume"}]}),
            json!({"type": "user", "uuid": u(5), "parentUuid": u(4), "sessionId": session_id, "timestamp": "2024-01-01T00:00:03.000Z", "message": {"role": "user", "content": "three"}}),
            json!({"type": "system", "subtype": "plugin", "content": "", "pluginRow": {"name": "state:kept"}, "uuid": u(6), "parentUuid": u(5), "sessionId": session_id}),
            json!({"type": "user", "uuid": u(7), "parentUuid": u(5), "sessionId": session_id, "isSidechain": true, "message": {"role": "user", "content": "side"}}),
        ],
    );
    let opts = {
        let mut options = SessionMutationOptions::new(session_id.clone());
        options.directory = Some(project.to_string_lossy().to_string());
        options
    };

    let fork = fork_session(&session_id, &opts, Some(&u(5)), None)
        .await
        .unwrap();
    let fork_path = project_dir.join(format!("{}.jsonl", fork.session_id));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&fork_path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    // node v26.15.0, TS 0.3.352 `forkSession` on the same transcript: the
    // owner and route lines first, progress skipped (its child re-parented),
    // the cut at u(5) keeping the `state:kept` row after it, row references
    // renamed, the data-flow ledger and derived-from lines, the title last.
    let expected = [
        r#"{"type":"session-owner","sessionId":"<new0>","accountUuid":"acct","restricted":["ldr"],"via":"login"}"#,
        r#"{"type":"api-request-route","provider":"bedrock","credential":"other","sessionId":"<new0>"}"#,
        r#"{"type":"user","uuid":"<new1>","parentUuid":null,"sessionId":"<new0>","timestamp":"2024-01-01T00:00:00.000Z","message":{"role":"user","content":"Original prompt"},"isSidechain":false,"forkedFrom":{"sessionId":"11111111-1111-4111-8111-111111111111","messageUuid":"00000000-0000-4000-8000-000000000001"}}"#,
        r#"{"type":"assistant","uuid":"<new2>","parentUuid":"<new1>","sessionId":"<new0>","timestamp":"2024-01-01T00:00:01.000Z","logicalParentUuid":"<new1>","message":{"id":"msg_1","role":"assistant","content":"two"},"isSidechain":false,"requestSessionId":"11111111-1111-4111-8111-111111111111","forkedFrom":{"sessionId":"11111111-1111-4111-8111-111111111111","messageUuid":"00000000-0000-4000-8000-000000000003"}}"#,
        r#"{"type":"attachment","uuid":"<new3>","parentUuid":"<new2>","sessionId":"<new0>","timestamp":"2024-01-01T00:00:02.000Z","attachment":{"type":"deferred_tools_record","nameOnlyAnnouncements":["<new1>"]},"isSidechain":false,"forkedFrom":{"sessionId":"11111111-1111-4111-8111-111111111111","messageUuid":"00000000-0000-4000-8000-000000000004"}}"#,
        r#"{"type":"user","uuid":"<new4>","parentUuid":"<new3>","sessionId":"<new0>","timestamp":"2024-01-01T00:00:03.000Z","message":{"role":"user","content":"three"},"isSidechain":false,"forkedFrom":{"sessionId":"11111111-1111-4111-8111-111111111111","messageUuid":"00000000-0000-4000-8000-000000000005"}}"#,
        r#"{"type":"system","subtype":"plugin","content":"","pluginRow":{"name":"state:kept"},"uuid":"<new5>","parentUuid":"<new4>","sessionId":"<new0>","isSidechain":false,"forkedFrom":{"sessionId":"11111111-1111-4111-8111-111111111111","messageUuid":"00000000-0000-4000-8000-000000000006"},"timestamp":"<now>"}"#,
        r#"{"type":"data-flow-incomplete","v":1,"sessionId":"<new0>","codes":[11]}"#,
        r#"{"type":"data-flow-records","v":1,"sessionId":"<new0>","records":[{"tool_name":"Bash","tool_use_id":"toolu_1"},{"response_id":"msg_1"}],"snapshot":true}"#,
        r#"{"type":"derived-from","v":1,"sessionId":"<new0>","sessions":[{"type":"claude_code_session","id":"22222222-2222-4222-8222-222222222222","via":"resume"},{"type":"claude_code_session","id":"11111111-1111-4111-8111-111111111111","via":"fork"}]}"#,
        r#"{"type":"custom-title","sessionId":"<new0>","customTitle":"Original prompt (fork)","uuid":"<new6>","timestamp":"<now>"}"#,
    ];
    let text = std::fs::read_to_string(&fork_path).unwrap();
    assert_eq!(
        normalized_fork(&text, &["00000000-", "11111111-", "22222222-"]),
        expected.join("\n") + "\n"
    );

    let titled = fork_session(&session_id, &opts, None, Some("  Fork title  "))
        .await
        .unwrap();
    let entries = read_lines(&project_dir.join(format!("{}.jsonl", titled.session_id)));
    assert_eq!(entries.last().unwrap()["customTitle"], "Fork title");

    let missing = new_id();
    let err = fork_session(&session_id, &opts, Some(&missing), None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains(&format!(
        "Message {missing} not found in session {session_id}"
    )));
    assert_eq!(
        err.telemetry_message(),
        Some("forkSession: upToMessageId not found in session")
    );
    let err = fork_session("bad", &opts, None, None).await.unwrap_err();
    assert_eq!(
        err.telemetry_message(),
        Some("forkSession: invalid sessionId (not a UUID)")
    );
    // TS does not check that upToMessageId is a UUID; it is just not found.
    let err = fork_session(&session_id, &opts, Some("not-a-uuid"), None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains(&format!(
        "Message not-a-uuid not found in session {session_id}"
    )));
    let err = fork_session(&missing, &opts, None, None).await.unwrap_err();
    assert!(err.to_string().contains(&format!(
        "Session {missing} not found in project directory for {}",
        project.display()
    )));
    // TS marks only the mutations' missing session; fork's IO(NotFound) has no code.
    assert!(
        matches!(&err, sei_claude_agent_sdk::ClaudeSDKError::IO(io) if io.kind() == std::io::ErrorKind::NotFound)
    );
    assert_eq!(err.error_code(), None);
}

#[tokio::test]
async fn fork_marks_a_model_ended_session_and_carried_calls() {
    let _lock = env_lock().await;
    let root = unique_tmp("fork-ended");
    let config = root.join(".claude");
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let _guard = EnvGuard::set(&config);
    let project_dir = project_dir_for(&config, &project);
    let u = |n: u32| format!("00000000-0000-4000-8000-{n:012}");
    let (s, s2) = (
        "11111111-1111-4111-8111-111111111111",
        "11111111-1111-4111-8111-111111111112",
    );
    let (t, r) = (
        "22222222-2222-4222-8222-222222222222",
        "33333333-3333-4333-8333-333333333333",
    );
    let fork = |id: &'static str, rows: Vec<serde_json::Value>| {
        write_jsonl(&project_dir.join(format!("{id}.jsonl")), &rows);
        let mut options = SessionMutationOptions::new(id);
        options.directory = Some(project.to_string_lossy().to_string());
        let project_dir = project_dir.clone();
        async move {
            let fork = fork_session(id, &options, None, None).await.unwrap();
            let text =
                std::fs::read_to_string(project_dir.join(format!("{}.jsonl", fork.session_id)))
                    .unwrap();
            normalized_fork(&text, &["00000000-", "11111111-", "22222222-", "33333333-"])
        }
    };
    let route = r#"{"type":"api-request-route","provider":"unrecorded","credential":"unrecorded","sessionId":"<new0>"}"#;

    // node v26.15.0, TS 0.3.353 `forkSession` on the same transcripts. The
    // model ended session `t`, but the rows after the last root belong to
    // `s`: no `ended-by-model` line. A `session_cron_carry` attachment for
    // calls gets a `requestSessionId`; one not for calls does not.
    let got = fork(
        s,
        vec![
            json!({"type": "user", "uuid": u(1), "parentUuid": null, "sessionId": t, "timestamp": "2024-01-01T00:00:00.000Z", "message": {"role": "user", "content": "first"}}),
            json!({"type": "ended-by-model", "sessionId": t}),
            json!({"type": "user", "uuid": u(2), "parentUuid": null, "sessionId": s, "timestamp": "2024-01-01T00:00:01.000Z", "message": {"role": "user", "content": "again"}}),
            json!({"type": "attachment", "uuid": u(3), "parentUuid": u(2), "sessionId": s, "timestamp": "2024-01-01T00:00:02.000Z", "requestSessionId": r, "attachment": {"type": "session_cron_carry", "forCalls": true}}),
            json!({"type": "attachment", "uuid": u(4), "parentUuid": u(3), "sessionId": s, "timestamp": "2024-01-01T00:00:03.000Z", "requestSessionId": r, "attachment": {"type": "session_cron_carry", "forCalls": false}}),
        ],
    )
    .await;
    let expected = [
        route,
        r#"{"type":"user","uuid":"<new1>","parentUuid":null,"sessionId":"<new0>","timestamp":"2024-01-01T00:00:00.000Z","message":{"role":"user","content":"first"},"isSidechain":false,"forkedFrom":{"sessionId":"11111111-1111-4111-8111-111111111111","messageUuid":"00000000-0000-4000-8000-000000000001"}}"#,
        r#"{"type":"user","uuid":"<new2>","parentUuid":null,"sessionId":"<new0>","timestamp":"2024-01-01T00:00:01.000Z","message":{"role":"user","content":"again"},"isSidechain":false,"forkedFrom":{"sessionId":"11111111-1111-4111-8111-111111111111","messageUuid":"00000000-0000-4000-8000-000000000002"}}"#,
        r#"{"type":"attachment","uuid":"<new3>","parentUuid":"<new2>","sessionId":"<new0>","timestamp":"2024-01-01T00:00:02.000Z","requestSessionId":"33333333-3333-4333-8333-333333333333","attachment":{"type":"session_cron_carry","forCalls":true},"isSidechain":false,"forkedFrom":{"sessionId":"11111111-1111-4111-8111-111111111111","messageUuid":"00000000-0000-4000-8000-000000000003"}}"#,
        r#"{"type":"attachment","uuid":"<new4>","parentUuid":"<new3>","sessionId":"<new0>","timestamp":"<now>","attachment":{"type":"session_cron_carry","forCalls":false},"isSidechain":false,"forkedFrom":{"sessionId":"11111111-1111-4111-8111-111111111111","messageUuid":"00000000-0000-4000-8000-000000000004"}}"#,
        r#"{"type":"custom-title","sessionId":"<new0>","customTitle":"first (fork)","uuid":"<new5>","timestamp":"<now>"}"#,
    ];
    assert_eq!(got, expected.join("\n") + "\n");

    // A row after the last root is of the ended session: the fork ends too.
    let got = fork(
        s2,
        vec![
            json!({"type": "user", "uuid": u(5), "parentUuid": null, "sessionId": t, "timestamp": "2024-01-01T00:00:00.000Z", "message": {"role": "user", "content": "first"}}),
            json!({"type": "assistant", "uuid": u(6), "parentUuid": u(5), "sessionId": s2, "timestamp": "2024-01-01T00:00:01.000Z", "message": {"role": "assistant", "content": "done"}}),
            json!({"type": "ended-by-model", "sessionId": s2}),
        ],
    )
    .await;
    let expected = [
        route,
        r#"{"type":"ended-by-model","sessionId":"<new0>"}"#,
        r#"{"type":"user","uuid":"<new1>","parentUuid":null,"sessionId":"<new0>","timestamp":"2024-01-01T00:00:00.000Z","message":{"role":"user","content":"first"},"isSidechain":false,"forkedFrom":{"sessionId":"11111111-1111-4111-8111-111111111112","messageUuid":"00000000-0000-4000-8000-000000000005"}}"#,
        r#"{"type":"assistant","uuid":"<new2>","parentUuid":"<new1>","sessionId":"<new0>","timestamp":"<now>","message":{"role":"assistant","content":"done"},"isSidechain":false,"requestSessionId":"11111111-1111-4111-8111-111111111112","forkedFrom":{"sessionId":"11111111-1111-4111-8111-111111111112","messageUuid":"00000000-0000-4000-8000-000000000006"}}"#,
        r#"{"type":"custom-title","sessionId":"<new0>","customTitle":"first (fork)","uuid":"<new3>","timestamp":"<now>"}"#,
    ];
    assert_eq!(got, expected.join("\n") + "\n");
}

// TS 0.3.358 `forkSession`, traced by hand. A fork at `/compact`'s output
// keeps the skills the compaction restored after it, but not a goal that a
// following `/goal` sets again (`M4`). A voice-call `origin` and the
// session's `memory-mode` rows point at the fork's new ids.
#[tokio::test]
async fn fork_at_compact_output_keeps_restored_skills_and_renames_memory_and_voice_rows() {
    let _lock = env_lock().await;
    let root = unique_tmp("fork-compact");
    let config = root.join(".claude");
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let _guard = EnvGuard::set(&config);
    let project_dir = project_dir_for(&config, &project);
    let u = |n: u32| format!("00000000-0000-4000-8000-{n:012}");
    let s = "11111111-1111-4111-8111-111111111113";
    let at = |n: u32| format!("2024-01-01T00:00:0{n}.000Z");
    write_jsonl(
        &project_dir.join(format!("{s}.jsonl")),
        &[
            json!({"type": "user", "uuid": u(1), "parentUuid": null, "sessionId": s, "timestamp": at(0), "message": {"role": "user", "content": "start"}, "origin": {"kind": "voice-call", "inReplyToUuid": u(3)}}),
            json!({"type": "user", "uuid": u(2), "parentUuid": u(1), "sessionId": s, "timestamp": at(1), "message": {"role": "user", "content": "<command-name>/compact</command-name>"}}),
            json!({"type": "assistant", "uuid": u(3), "parentUuid": u(2), "sessionId": s, "timestamp": at(2), "message": {"role": "assistant", "content": "compacted"}}),
            json!({"type": "attachment", "uuid": u(4), "parentUuid": u(3), "sessionId": s, "timestamp": at(3), "attachment": {"type": "invoked_skills"}}),
            json!({"type": "attachment", "uuid": u(5), "parentUuid": u(4), "sessionId": s, "timestamp": at(4), "attachment": {"type": "goal_status"}}),
            json!({"type": "user", "uuid": u(6), "parentUuid": u(5), "sessionId": s, "timestamp": at(5), "message": {"role": "user", "content": "<command-name>/goal</command-name><command-args>ship it</command-args>"}}),
            json!({"type": "memory-mode", "sessionId": s, "mode": "x", "afterUuid": u(3)}),
            json!({"type": "memory-mode", "sessionId": "other", "mode": "y"}),
        ],
    );
    let mut options = SessionMutationOptions::new(s);
    options.directory = Some(project.to_string_lossy().to_string());
    let fork = fork_session(s, &options, Some(&u(3)), None).await.unwrap();
    let text =
        std::fs::read_to_string(project_dir.join(format!("{}.jsonl", fork.session_id))).unwrap();
    let from = |n: u32| {
        format!(
            r#""forkedFrom":{{"sessionId":"{s}","messageUuid":"{}"}}"#,
            u(n)
        )
    };
    let expected = [
        r#"{"type":"api-request-route","provider":"unrecorded","credential":"unrecorded","sessionId":"<new0>"}"#.to_string(),
        format!(r#"{{"type":"user","uuid":"<new1>","parentUuid":null,"sessionId":"<new0>","timestamp":"{}","message":{{"role":"user","content":"start"}},"origin":{{"kind":"voice-call","inReplyToUuid":"<new2>"}},"isSidechain":false,{}}}"#, at(0), from(1)),
        format!(r#"{{"type":"user","uuid":"<new3>","parentUuid":"<new1>","sessionId":"<new0>","timestamp":"{}","message":{{"role":"user","content":"<command-name>/compact</command-name>"}},"isSidechain":false,{}}}"#, at(1), from(2)),
        format!(r#"{{"type":"assistant","uuid":"<new2>","parentUuid":"<new3>","sessionId":"<new0>","timestamp":"{}","message":{{"role":"assistant","content":"compacted"}},"isSidechain":false,"requestSessionId":"{s}",{}}}"#, at(2), from(3)),
        format!(r#"{{"type":"attachment","uuid":"<new4>","parentUuid":"<new2>","sessionId":"<new0>","timestamp":"<now>","attachment":{{"type":"invoked_skills"}},"isSidechain":false,{}}}"#, from(4)),
        r#"{"type":"memory-mode","sessionId":"<new0>","mode":"x","afterUuid":"<new2>"}"#.to_string(),
        r#"{"type":"custom-title","sessionId":"<new0>","customTitle":"start (fork)","uuid":"<new5>","timestamp":"<now>"}"#.to_string(),
    ];
    assert_eq!(
        normalized_fork(&text, &["00000000-", "11111111-"]),
        expected.join("\n") + "\n"
    );
}

#[tokio::test]
async fn messages_carry_hook_framing_and_a_fully_compacted_context() {
    let _lock = env_lock().await;
    let root = unique_tmp("hook-framing");
    let config = root.join(".claude");
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let _guard = EnvGuard::set(&config);
    let id = "44444444-4444-4444-8444-444444444444";
    let row = |uuid: &str, parent: Option<&str>, second: u32, extra: serde_json::Value| {
        let mut row = json!({"uuid": uuid, "parentUuid": parent, "sessionId": id,
                             "timestamp": format!("2024-01-01T00:00:0{second}.000Z")});
        row.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        row
    };
    let call = |tool: &str| json!({"role": "assistant", "content": [{"type": "tool_use", "id": tool, "name": "Bash", "input": {}}]});
    let result = |tool: &str| json!({"role": "user", "content": [{"type": "tool_result", "tool_use_id": tool, "content": "no"}]});
    write_jsonl(
        &project_dir_for(&config, &project).join(format!("{id}.jsonl")),
        &[
            row(
                "u0",
                None,
                0,
                json!({"type": "user", "message": {"role": "user", "content": "go"}}),
            ),
            row(
                "a1",
                Some("u0"),
                1,
                json!({"type": "assistant", "apiErrorParams": {"context_full": "fully_compacted"}, "message": call("t1")}),
            ),
            row(
                "u2",
                Some("a1"),
                2,
                json!({"type": "user", "permissionDecision": {"decision": "reject", "reasonType": "hook", "hookFraming": {"lead": "Blocked by a hook"}}, "message": result("t1")}),
            ),
            row(
                "a3",
                Some("u2"),
                3,
                json!({"type": "assistant", "apiErrorParams": {"context_full": "partial"}, "message": call("t2")}),
            ),
            row(
                "u4",
                Some("a3"),
                4,
                json!({"type": "user", "permissionDecision": {"decision": "reject", "reasonType": "rule", "hookFraming": {"lead": "Not a hook"}}, "message": result("t2")}),
            ),
        ],
    );

    let messages = get_session_messages(id, &query_opts_for_dir(id, &project))
        .await
        .unwrap();
    let got: Vec<String> = messages
        .into_iter()
        .map(|mut m| {
            m.extra.remove("timestamp");
            format!("{} {}", m.uuid, serde_json::Value::Object(m.extra))
        })
        .collect();
    // node v26.15.0, TS 0.3.353 `getSessionMessages`: the hook's lead only
    // on a call a hook refused.
    assert_eq!(
        got,
        [
            r#"u0 {}"#,
            r#"a1 {"api_error_params":{"context_full":"fully_compacted"}}"#,
            r#"u2 {"tool_result_meta":[{"id":"t1","refused_by":"hook","hook_framing":{"lead":"Blocked by a hook"}}]}"#,
            r#"a3 {}"#,
            r#"u4 {"tool_result_meta":[{"id":"t2","refused_by":"rule"}]}"#,
        ]
    );
}

#[tokio::test]
async fn archive_programmatic_filter_and_system_messages() {
    let _lock = env_lock().await;
    let root = unique_tmp("archive");
    let config = root.join(".claude");
    let _guard = EnvGuard::set(&config);
    let project = config.join("projects").join("-Users-test-archive");
    let (human, sdk) = (new_id(), new_id());
    let user = |id: &str, extra: serde_json::Value| {
        let mut entry = json!({
            "type": "user", "uuid": "u1", "parentUuid": null, "sessionId": id,
            "timestamp": "2026-01-01T00:00:00Z", "message": {"role": "user", "content": "hello"}
        });
        entry
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        entry
    };
    let transcript = project.join(format!("{human}.jsonl"));
    write_jsonl(
        &transcript,
        &[
            user(&human, json!({})),
            json!({"type": "system", "subtype": "informational", "uuid": "s1", "parentUuid": "u1",
                "sessionId": human, "timestamp": "2026-01-01T00:00:01Z", "content": "note"}),
            json!({"type": "assistant", "uuid": "a1", "parentUuid": "s1", "sessionId": human,
                "timestamp": "2026-01-01T00:00:02Z",
                "message": {"role": "assistant", "content": [{"type": "text", "text": "hi"}]}}),
        ],
    );
    write_jsonl(
        &project.join(format!("{sdk}.jsonl")),
        &[user(&sdk, json!({"entrypoint": "sdk-ts"}))],
    );
    // Handed over to `human`, whose transcript has entries: not listed.
    let handed_over = new_id();
    write_jsonl(
        &project.join(format!("{handed_over}.jsonl")),
        &[
            user(&handed_over, json!({})),
            json!({"type": "continued-in", "continuedInSessionId": human}),
        ],
    );
    let before = std::fs::read(&transcript).unwrap();

    let listed = |include_programmatic| async move {
        list_sessions(&{
            let mut options = ListSessionsOptions::default();
            options.include_programmatic = include_programmatic;
            options
        })
        .await
        .unwrap()
    };
    assert_eq!(listed(true).await.len(), 2);
    let humans = listed(false).await;
    assert_eq!(humans.len(), 1);
    assert_eq!(humans[0].session_id, human);
    assert_eq!(humans[0].archived, None);

    archive_session(&human, &mutation_opts(&human))
        .await
        .unwrap();
    let record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(project.join(&human).join("archived.json")).unwrap())
            .unwrap();
    assert_eq!(record["archived"], true);
    assert_eq!(record["by"], "sdk");
    let info = get_session_info(&human, &query_opts(&human))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(info.archived, Some(true));
    unarchive_session(&human, &mutation_opts(&human))
        .await
        .unwrap();
    assert_eq!(listed(false).await[0].archived, Some(false));
    assert_eq!(
        std::fs::read(&transcript).unwrap(),
        before,
        "transcript untouched"
    );
    let err = archive_session(&new_id(), &mutation_opts(&human))
        .await
        .unwrap_err();
    assert_eq!(err.error_code(), Some("SESSION_NOT_FOUND"));
    assert_eq!(
        err.telemetry_message(),
        Some("setSessionArchived: session not found")
    );
    let err = archive_session("bad", &mutation_opts("bad"))
        .await
        .unwrap_err();
    assert_eq!(
        err.telemetry_message(),
        Some("setSessionArchived: invalid sessionId (must be a UUID)")
    );

    let types = |include_system_messages| {
        let human = human.clone();
        async move {
            get_session_messages(&human, &{
                let mut options = query_opts(&human);
                options.include_system_messages = include_system_messages;
                options
            })
            .await
            .unwrap()
            .into_iter()
            .map(|message| message.r#type)
            .collect::<Vec<_>>()
        }
    };
    assert_eq!(types(false).await, ["user", "assistant"]);
    assert_eq!(types(true).await, ["user", "system", "assistant"]);
}
