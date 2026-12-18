use super::session_resume::{
    apply_materialized_options, copy_auth_files, is_safe_subpath, materialize_resume_session,
    redact_credentials, strip_settings_for_resume,
};
use crate::session_store::{
    project_key_for_directory, InMemorySessionStore, SessionKey, SessionListSubkeysKey,
    SessionStore, SessionStoreEntry,
};
use crate::types::ClaudeAgentOptions;
use async_trait::async_trait;

#[cfg(unix)]
fn mode(path: &std::path::Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

/// Delegates to an in-memory store but fails `list_subkeys`.
struct SubkeyFailingStore {
    inner: InMemorySessionStore,
    supports: bool,
}

#[async_trait]
impl SessionStore for SubkeyFailingStore {
    fn supports_list_subkeys(&self) -> bool {
        self.supports
    }

    async fn append(&self, key: SessionKey, entries: Vec<SessionStoreEntry>) -> crate::Result<()> {
        self.inner.append(key, entries).await
    }

    async fn load(&self, key: SessionKey) -> crate::Result<Option<Vec<SessionStoreEntry>>> {
        self.inner.load(key).await
    }

    async fn list_subkeys(&self, _key: SessionListSubkeysKey) -> crate::Result<Vec<String>> {
        Err(crate::ClaudeSDKError::Session("subkeys down".to_string()))
    }
}

#[tokio::test]
async fn resume_temp_dir_is_private_and_subkeys_keep_extension_suffix() {
    let cwd = std::env::temp_dir().join(format!("claude-rust-private-{}", uuid::Uuid::new_v4()));
    tokio::fs::create_dir_all(&cwd).await.unwrap();
    let project_key = project_key_for_directory(Some(&cwd));
    let session_id = uuid::Uuid::new_v4().to_string();
    let store = InMemorySessionStore::new();
    store
        .append(
            SessionKey {
                project_key: project_key.clone(),
                session_id: session_id.clone(),
                subpath: None,
            },
            vec![entry("caf\u{e9}")],
        )
        .await
        .unwrap();
    store
        .append(
            SessionKey {
                project_key: project_key.clone(),
                session_id: session_id.clone(),
                subpath: Some("subagents/agent-a.b".to_string()),
            },
            vec![
                entry("sub"),
                serde_json::json!({"type": "agent_metadata", "agentType": "old"})
                    .as_object()
                    .unwrap()
                    .clone(),
                serde_json::json!({"agentType": "new", "type": "agent_metadata", "toolUseId": "t"})
                    .as_object()
                    .unwrap()
                    .clone(),
            ],
        )
        .await
        .unwrap();
    let mut env = std::collections::HashMap::new();
    env.insert(
        "CLAUDE_CONFIG_DIR".to_string(),
        cwd.join("no-such-config").to_string_lossy().to_string(),
    );
    let options = ClaudeAgentOptions::builder()
        .cwd(cwd.to_string_lossy().to_string())
        .env(env)
        .session_store(store)
        .resume(session_id.clone())
        .build();

    let materialized = materialize_resume_session(&options)
        .await
        .unwrap()
        .expect("materialized");
    let name = materialized
        .config_dir
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_string();
    assert!(name.starts_with("claude-resume-"), "{name}");
    // TS `kie`: `<tmpdir>/claude-resume-<uuid>/.claude/claude-resume-<uuid[..8]>`.
    let root_name = materialized.root.file_name().unwrap().to_string_lossy();
    assert_eq!(root_name.len(), "claude-resume-".len() + 36, "{root_name}");
    assert_eq!(
        materialized.config_dir,
        materialized.root.join(".claude").join(format!(
            "claude-resume-{}",
            &root_name["claude-resume-".len()..][..8]
        ))
    );
    let project_dir = materialized.config_dir.join("projects").join(&project_key);
    let main = project_dir.join(format!("{session_id}.jsonl"));
    // Standard JSON: non-ASCII is written as raw UTF-8.
    let content = std::fs::read_to_string(&main).unwrap();
    assert!(content.contains("caf\u{e9}"), "{content}");
    let sub = project_dir
        .join(&session_id)
        .join("subagents/agent-a.b.jsonl");
    let meta = project_dir
        .join(&session_id)
        .join("subagents/agent-a.b.meta.json");
    assert!(sub.exists());
    assert_eq!(
        std::fs::read_to_string(&meta).unwrap(),
        r#"{"agentType":"new","toolUseId":"t"}"#
    );
    #[cfg(unix)]
    {
        assert_eq!(mode(&materialized.config_dir), 0o700);
        assert_eq!(mode(&main), 0o600);
        assert_eq!(mode(&sub), 0o600);
        assert_eq!(mode(&meta), 0o600);
    }

    materialized.cleanup().await;
    assert!(!materialized.root.exists());
    let _ = tokio::fs::remove_dir_all(cwd).await;
}

#[tokio::test]
async fn list_subkeys_errors_abort_resume_and_unsupported_stores_skip_it() {
    let cwd = std::env::temp_dir().join(format!("claude-rust-subkey-err-{}", uuid::Uuid::new_v4()));
    tokio::fs::create_dir_all(&cwd).await.unwrap();
    let project_key = project_key_for_directory(Some(&cwd));
    let session_id = uuid::Uuid::new_v4().to_string();
    for supports in [true, false] {
        let inner = InMemorySessionStore::new();
        inner
            .append(
                SessionKey {
                    project_key: project_key.clone(),
                    session_id: session_id.clone(),
                    subpath: None,
                },
                vec![entry("main")],
            )
            .await
            .unwrap();
        let mut env = std::collections::HashMap::new();
        env.insert(
            "CLAUDE_CONFIG_DIR".to_string(),
            cwd.join("no-such-config").to_string_lossy().to_string(),
        );
        let options = ClaudeAgentOptions::builder()
            .cwd(cwd.to_string_lossy().to_string())
            .env(env)
            .session_store(SubkeyFailingStore { inner, supports })
            .resume(session_id.clone())
            .build();
        let result = materialize_resume_session(&options).await;
        if supports {
            // TS `Zpt` lets the store's own error through.
            let err = result.unwrap_err().to_string();
            assert!(err.contains("subkeys down"), "{err}");
        } else {
            result.unwrap().expect("materialized").cleanup().await;
        }
    }
    let _ = tokio::fs::remove_dir_all(cwd).await;
}

#[tokio::test]
async fn copy_auth_files_seeds_credentials_claude_json_and_stripped_settings() {
    // Expected files follow TS `kie`: `Ypt` for credentials, `Cu` (a
    // `copyFile`, which keeps the source mode) for the rest, `bie` for the
    // settings.
    let root = std::env::temp_dir().join(format!("claude-rust-auth-{}", uuid::Uuid::new_v4()));
    let source = root.join("source");
    let dest = root.join("dest");
    std::fs::create_dir_all(source.join("state")).unwrap();
    std::fs::create_dir_all(&dest).unwrap();
    std::fs::write(
        source.join(".credentials.json"),
        r#"{"claudeAiOauth":{"accessToken":"a","refreshToken":"r"},"chatHistoryOauth":{"x":1}}"#,
    )
    .unwrap();
    std::fs::write(source.join(".claude.json"), "{\"x\": 1}").unwrap();
    std::fs::write(source.join(".claude-custom-oauth.json"), "custom").unwrap();
    std::fs::write(source.join(".config.json"), "config").unwrap();
    std::fs::write(source.join("state/hybrid-settings.json"), "hybrid").unwrap();
    std::fs::write(
        source.join("settings.json"),
        r#"{"apiKeyHelper":"helper","enabledPlugins":{"p":true},"additionalMarketplaces":{},"env":{"CLAUDE_CONFIG_DIR":"/x","A":"b"}}"#,
    )
    .unwrap();
    std::fs::write(source.join("cowork_settings.json"), "{ \"keep\": true }").unwrap();
    let mut env = std::collections::HashMap::new();
    env.insert(
        "CLAUDE_CONFIG_DIR".to_string(),
        source.to_string_lossy().to_string(),
    );

    copy_auth_files(&dest, Some(&env)).await.unwrap();

    let read = |name: &str| std::fs::read_to_string(dest.join(name)).unwrap();
    assert_eq!(
        read(".credentials.json"),
        r#"{"claudeAiOauth":{"accessToken":"a"}}"#
    );
    assert_eq!(read(".claude.json"), "{\"x\": 1}");
    assert_eq!(read(".claude-custom-oauth.json"), "custom");
    assert_eq!(read(".config.json"), "config");
    assert_eq!(read("state/hybrid-settings.json"), "hybrid");
    assert_eq!(
        read("settings.json"),
        r#"{"apiKeyHelper":"helper","env":{"A":"b"}}"#
    );
    // Nothing stripped: original bytes are kept.
    assert_eq!(read("cowork_settings.json"), "{ \"keep\": true }");
    #[cfg(unix)]
    {
        for name in [".credentials.json", "settings.json", "cowork_settings.json"] {
            assert_eq!(mode(&dest.join(name)), 0o600, "{name}");
        }
        assert_eq!(
            mode(&dest.join(".claude.json")),
            mode(&source.join(".claude.json"))
        );
        assert_eq!(mode(&dest.join("state")), 0o700);
    }
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn settings_strip_and_credential_redaction() {
    // BOM-prefixed settings parse; non-object / invalid content is untouched.
    let bom = b"\xef\xbb\xbf{\"extraKnownMarketplaces\":{},\"b\":1,\"2\":0}";
    // `JSON.stringify` puts integer keys first.
    assert_eq!(
        strip_settings_for_resume(bom),
        b"{\"2\":0,\"b\":1}".to_vec()
    );
    assert_eq!(strip_settings_for_resume(b"[1]"), b"[1]".to_vec());
    assert_eq!(strip_settings_for_resume(b"{bad"), b"{bad".to_vec());
    assert_eq!(
        strip_settings_for_resume(b"{\"env\": \"not-an-object\"}"),
        b"{\"env\": \"not-an-object\"}".to_vec()
    );
    // TS `Ypt`: rewritten only when something is removed; a falsy
    // refreshToken stays; a gateway IdP loses its token only when bound to
    // the cloud.
    for unchanged in [
        r#"{"claudeAiOauth":{"accessToken":"a"}}"#,
        r#"{"claudeAiOauth":{"refreshToken":""}}"#,
        r#"{"hybridGatewayIdp":{"refreshToken":"r","binding":{"cloud":false}}}"#,
        "not json",
    ] {
        assert_eq!(redact_credentials(unchanged), unchanged);
    }
    assert_eq!(
        redact_credentials(
            r#"{"hybridOauth":{"refreshToken":"r"},"hybridGatewayIdp":{"refreshToken":"r","binding":{"cloud":"x"}}}"#
        ),
        r#"{"hybridOauth":{},"hybridGatewayIdp":{"binding":{"cloud":"x"}}}"#
    );
}

fn entry(content: &str) -> SessionStoreEntry {
    serde_json::json!({
        "type": "user",
        "uuid": uuid::Uuid::new_v4().to_string(),
        "message": {"content": content},
    })
    .as_object()
    .unwrap()
    .clone()
}

/// Delegates to an in-memory store; `list_subkeys` records the resume
/// directory being built (found by its transcript) and then never returns.
struct HangingSubkeyStore {
    inner: InMemorySessionStore,
    transcript: std::path::PathBuf,
    found: std::sync::Arc<std::sync::Mutex<Option<std::path::PathBuf>>>,
}

#[async_trait]
impl SessionStore for HangingSubkeyStore {
    fn supports_list_subkeys(&self) -> bool {
        true
    }

    async fn append(&self, key: SessionKey, entries: Vec<SessionStoreEntry>) -> crate::Result<()> {
        self.inner.append(key, entries).await
    }

    async fn load(&self, key: SessionKey) -> crate::Result<Option<Vec<SessionStoreEntry>>> {
        self.inner.load(key).await
    }

    async fn list_subkeys(&self, _key: SessionListSubkeysKey) -> crate::Result<Vec<String>> {
        let dir = std::fs::read_dir(std::env::temp_dir())
            .unwrap()
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .find(|root| {
                root.file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with("claude-resume-"))
                    && std::fs::read_dir(root.join(".claude")).is_ok_and(|mut dirs| {
                        dirs.any(|dir| {
                            dir.is_ok_and(|dir| dir.path().join(&self.transcript).exists())
                        })
                    })
            });
        *self.found.lock().unwrap() = dir;
        futures::future::pending::<()>().await;
        Ok(Vec::new())
    }
}

#[tokio::test]
async fn cancelled_materialize_removes_the_half_built_resume_dir() {
    let cwd = std::env::temp_dir().join(format!("claude-rust-cancel-{}", uuid::Uuid::new_v4()));
    tokio::fs::create_dir_all(&cwd).await.unwrap();
    let project_key = project_key_for_directory(Some(&cwd));
    let session_id = uuid::Uuid::new_v4().to_string();
    let inner = InMemorySessionStore::new();
    inner
        .append(
            SessionKey {
                project_key: project_key.clone(),
                session_id: session_id.clone(),
                subpath: None,
            },
            vec![entry("hi")],
        )
        .await
        .unwrap();
    let found = std::sync::Arc::new(std::sync::Mutex::new(None));
    let store = HangingSubkeyStore {
        inner,
        transcript: std::path::Path::new("projects")
            .join(&project_key)
            .join(format!("{session_id}.jsonl")),
        found: found.clone(),
    };
    let options = ClaudeAgentOptions::builder()
        .cwd(cwd.to_string_lossy().to_string())
        .env_var(
            "CLAUDE_CONFIG_DIR",
            cwd.join("no-such-config").to_string_lossy().to_string(),
        )
        .session_store(store)
        .resume(session_id)
        .build();

    // Dropped while waiting on list_subkeys, as under a caller's timeout.
    let outcome = tokio::time::timeout(
        std::time::Duration::from_millis(200),
        materialize_resume_session(&options),
    )
    .await;
    assert!(outcome.is_err(), "materialize should still be waiting");
    let dir = found
        .lock()
        .unwrap()
        .clone()
        .expect("the resume dir existed while materializing");
    assert!(!dir.exists(), "resume dir leaked: {}", dir.display());
    let _ = tokio::fs::remove_dir_all(cwd).await;
}

#[tokio::test]
async fn materializes_explicit_resume_to_temp_config_dir() {
    let cwd = std::env::temp_dir().join(format!("claude-rust-resume-cwd-{}", uuid::Uuid::new_v4()));
    tokio::fs::create_dir_all(&cwd).await.unwrap();
    let project_key = project_key_for_directory(Some(&cwd));
    let session_id = uuid::Uuid::new_v4().to_string();
    let store = InMemorySessionStore::new();
    store
        .append(
            SessionKey {
                project_key,
                session_id: session_id.clone(),
                subpath: None,
            },
            vec![entry("hello")],
        )
        .await
        .unwrap();
    let options = ClaudeAgentOptions::builder()
        .cwd(cwd.to_string_lossy().to_string())
        .env_var("CLAUDE_CONFIG_DIR", "/caller/config")
        .session_store(store)
        .resume(session_id.clone())
        .build();

    let materialized = materialize_resume_session(&options)
        .await
        .unwrap()
        .expect("materialized");

    let jsonl = tokio::fs::read_to_string(
        materialized
            .config_dir
            .join("projects")
            .join(project_key_for_directory(Some(&cwd)))
            .join(format!("{session_id}.jsonl")),
    )
    .await
    .unwrap();
    assert!(jsonl.contains("hello"));

    let applied = apply_materialized_options(&options, &materialized);
    assert_eq!(applied.resume.as_deref(), Some(session_id.as_str()));
    assert!(!applied.continue_conversation);
    let env = applied.env.as_ref().unwrap();
    assert_eq!(
        env.get("CLAUDE_CONFIG_DIR").map(String::as_str),
        Some(materialized.config_dir.to_string_lossy().as_ref())
    );
    // TS `lft`: the caller's config dir keeps naming the Keychain item.
    assert_eq!(
        env.get("CLAUDE_SECURESTORAGE_CONFIG_DIR")
            .map(String::as_str),
        Some("/caller/config")
    );

    materialized.cleanup().await;
    assert!(!materialized.root.exists());
    let _ = tokio::fs::remove_dir_all(cwd).await;
}

#[tokio::test]
async fn continue_resumes_the_newest_session_even_a_sidechain() {
    // TS `lft` takes the newest listed session as is.
    let cwd =
        std::env::temp_dir().join(format!("claude-rust-continue-cwd-{}", uuid::Uuid::new_v4()));
    tokio::fs::create_dir_all(&cwd).await.unwrap();
    let project_key = project_key_for_directory(Some(&cwd));
    let sidechain_id = uuid::Uuid::new_v4().to_string();
    let main_id = uuid::Uuid::new_v4().to_string();
    let store = InMemorySessionStore::new();
    let mut sidechain = entry("sidechain");
    sidechain.insert("isSidechain".to_string(), serde_json::Value::Bool(true));
    store
        .append(
            SessionKey {
                project_key: project_key.clone(),
                session_id: main_id.clone(),
                subpath: None,
            },
            vec![entry("main")],
        )
        .await
        .unwrap();
    store
        .append(
            SessionKey {
                project_key,
                session_id: sidechain_id.clone(),
                subpath: None,
            },
            vec![sidechain],
        )
        .await
        .unwrap();
    let options = ClaudeAgentOptions::builder()
        .cwd(cwd.to_string_lossy().to_string())
        // Keeps the real ~/.claude and Keychain out of the test.
        .env_var(
            "CLAUDE_CONFIG_DIR",
            cwd.join("no-such-config").to_string_lossy().to_string(),
        )
        .session_store(store)
        .continue_conversation(true)
        .build();

    let materialized = materialize_resume_session(&options)
        .await
        .unwrap()
        .expect("materialized");

    assert_eq!(materialized.resume_session_id, sidechain_id);
    materialized.cleanup().await;
    let _ = tokio::fs::remove_dir_all(cwd).await;
}

#[tokio::test]
async fn materializes_safe_subkeys_and_metadata_sidecars() {
    let cwd = std::env::temp_dir().join(format!("claude-rust-subkey-cwd-{}", uuid::Uuid::new_v4()));
    tokio::fs::create_dir_all(&cwd).await.unwrap();
    let project_key = project_key_for_directory(Some(&cwd));
    let session_id = uuid::Uuid::new_v4().to_string();
    let store = InMemorySessionStore::new();
    store
        .append(
            SessionKey {
                project_key: project_key.clone(),
                session_id: session_id.clone(),
                subpath: None,
            },
            vec![entry("main")],
        )
        .await
        .unwrap();
    store
        .append(
            SessionKey {
                project_key: project_key.clone(),
                session_id: session_id.clone(),
                subpath: Some("subagents/agent-1".to_string()),
            },
            vec![
                entry("subagent"),
                serde_json::json!({"type": "agent_metadata", "name": "reviewer"})
                    .as_object()
                    .unwrap()
                    .clone(),
            ],
        )
        .await
        .unwrap();
    let options = ClaudeAgentOptions::builder()
        .cwd(cwd.to_string_lossy().to_string())
        // Keeps the real ~/.claude and Keychain out of the test.
        .env_var(
            "CLAUDE_CONFIG_DIR",
            cwd.join("no-such-config").to_string_lossy().to_string(),
        )
        .session_store(store)
        .resume(session_id.clone())
        .build();

    let materialized = materialize_resume_session(&options)
        .await
        .unwrap()
        .expect("materialized");
    let session_dir = materialized
        .config_dir
        .join("projects")
        .join(project_key)
        .join(session_id);

    let transcript = tokio::fs::read_to_string(session_dir.join("subagents/agent-1.jsonl"))
        .await
        .unwrap();
    assert!(transcript.contains("subagent"));
    let metadata = tokio::fs::read_to_string(session_dir.join("subagents/agent-1.meta.json"))
        .await
        .unwrap();
    assert!(metadata.contains("reviewer"));
    assert!(!metadata.contains("agent_metadata"));

    materialized.cleanup().await;
    let _ = tokio::fs::remove_dir_all(cwd).await;
}

#[tokio::test]
async fn rejects_invalid_resume_id_without_materializing() {
    let options = ClaudeAgentOptions::builder()
        .session_store(InMemorySessionStore::new())
        .resume("../../etc/passwd")
        .build();

    assert!(materialize_resume_session(&options)
        .await
        .unwrap()
        .is_none());
}

#[test]
fn validates_subpaths() {
    // TS `Zpt`: relative, no `..` segment, and `<subpath>.jsonl` under the
    // session dir; `.` segments, a NUL or a drive prefix pass on POSIX.
    let session_dir =
        std::env::temp_dir().join(format!("claude-rust-subpath-{}", uuid::Uuid::new_v4()));
    for safe in [
        "subagents/agent-1",
        "subagents/workflows/run-1/agent-a.b",
        "subagents/./agent-1",
        ".",
    ] {
        assert!(is_safe_subpath(safe, &session_dir), "{safe}");
    }
    for unsafe_path in [
        "",
        "../escape",
        "subagents\\..\\escape",
        "/absolute",
        "a/..",
    ] {
        assert!(!is_safe_subpath(unsafe_path, &session_dir), "{unsafe_path}");
    }
    #[cfg(unix)]
    for posix_safe in ["\\absolute", "C:\\escape", "C:escape", "sub\0agents"] {
        assert!(is_safe_subpath(posix_safe, &session_dir), "{posix_safe:?}");
    }
}

#[tokio::test]
async fn a_store_call_past_load_timeout_fails_with_the_ts_text() {
    let cwd = std::env::temp_dir().join(format!("claude-rust-timeout-{}", uuid::Uuid::new_v4()));
    tokio::fs::create_dir_all(&cwd).await.unwrap();
    let project_key = project_key_for_directory(Some(&cwd));
    let session_id = uuid::Uuid::new_v4().to_string();
    let inner = InMemorySessionStore::new();
    inner
        .append(
            SessionKey {
                project_key: project_key.clone(),
                session_id: session_id.clone(),
                subpath: None,
            },
            vec![entry("hi")],
        )
        .await
        .unwrap();
    let store = HangingSubkeyStore {
        inner,
        transcript: std::path::PathBuf::from("unused"),
        found: Default::default(),
    };
    let options = ClaudeAgentOptions::builder()
        .cwd(cwd.to_string_lossy().to_string())
        .env_var(
            "CLAUDE_CONFIG_DIR",
            cwd.join("no-such-config").to_string_lossy().to_string(),
        )
        .session_store(store)
        .resume(session_id.clone())
        .load_timeout_ms(50)
        .build();

    // TS `Zpt`'s `_o` label.
    let err = materialize_resume_session(&options)
        .await
        .unwrap_err()
        .to_string();
    assert!(
        err.contains(&format!(
            "SessionStore.listSubkeys() timed out after 50ms for session {session_id}"
        )),
        "{err}"
    );
    let _ = tokio::fs::remove_dir_all(cwd).await;
}
