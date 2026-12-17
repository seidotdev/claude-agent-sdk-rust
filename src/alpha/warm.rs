//! `startup` (a warm query) and `prewarm` (a parked spare process).

use crate::client::ClaudeAgentClient;
use crate::error::{CLIConnectionError, ClaudeSDKError, Result};
use crate::internal::transport::Transport;
use crate::types::{ClaudeAgentOptions, PermissionMode, UserMessageInput};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

type JsonMap = serde_json::Map<String, Value>;

/// Settings keys a claim cannot apply (TS `Ydt`).
const HOOK_SETTINGS: [&str; 5] = [
    "hooks",
    "disableAllHooks",
    "allowManagedHooksOnly",
    "allowedHttpHookUrls",
    "httpHookAllowedEnvVars",
];
/// Overlay keys applied after the claim (they follow it in TS).
const FOLLOW_CLAIM: [&str; 6] = [
    "model",
    "agent",
    "fastMode",
    "permissions",
    "availableModels",
    "disableAutoMode",
];
/// Initialize keys the claim answer inherits from the first initialize.
const APPLIED_KEYS: [&str; 8] = [
    "hooks_applied",
    "plugins_applied",
    "managed_settings_applied",
    "settings_applied",
    "disallowed_tools_applied",
    "additional_directories_applied",
    "mcp_servers_applied",
    "code_running_mcp_tools_applied",
];

/// A started, initialized CLI waiting for its first prompt (TS `WarmQuery`).
pub struct WarmQuery {
    client: ClaudeAgentClient,
}

impl WarmQuery {
    /// Send the first prompt and return the connected client, the TS `Query`
    /// (read its messages with `receive_response()` / `receive_messages()`).
    /// Consumes the warm query, so it runs once, as TS.
    pub async fn query(mut self, prompt: impl Into<UserMessageInput>) -> Result<ClaudeAgentClient> {
        if let Err(error) = self.client.query(prompt).await {
            let _ = self.client.disconnect().await;
            return Err(error);
        }
        Ok(self.client)
    }

    /// Close the CLI without sending a prompt.
    pub async fn close(mut self) -> Result<()> {
        self.client.disconnect().await
    }
}

/// Alpha (TS `@alpha`): start the CLI and run the initialize handshake now,
/// so the first prompt does not wait for them (TS `startup`).
///
/// `initialize_timeout_ms` bounds the whole start; `None` uses the client's
/// initialize timeout (60 s, or `CLAUDE_CODE_STREAM_CLOSE_TIMEOUT`).
pub async fn startup(
    options: ClaudeAgentOptions,
    initialize_timeout_ms: Option<u64>,
) -> Result<WarmQuery> {
    warm(ClaudeAgentClient::new(options)?, initialize_timeout_ms).await
}

/// [`startup`] over a caller-supplied transport.
pub async fn startup_with_transport(
    options: ClaudeAgentOptions,
    transport: Box<dyn Transport>,
    initialize_timeout_ms: Option<u64>,
) -> Result<WarmQuery> {
    warm(
        ClaudeAgentClient::with_transport(options, transport)?,
        initialize_timeout_ms,
    )
    .await
}

async fn warm(mut client: ClaudeAgentClient, timeout_ms: Option<u64>) -> Result<WarmQuery> {
    match timeout_ms {
        // `connect` is cancel-safe: a timed-out start is closed in the background.
        Some(ms) => tokio::time::timeout(Duration::from_millis(ms), client.connect())
            .await
            .map_err(|_| {
                CLIConnectionError::new(format!(
                    "startup(): the CLI did not initialize within {ms}ms"
                ))
            })??,
        None => client.connect().await?,
    }
    Ok(WarmQuery { client })
}

/// What a claim may set (TS `ClaimOptions`).
#[derive(Debug, Clone, Default)]
pub struct ClaimOptions {
    /// The session's working directory (required). A relative path resolves
    /// against this process; `~/...` is expanded by the CLI.
    pub cwd: String,
    /// Per-session environment additions the CLI accepts at claim time.
    pub env: Option<HashMap<String, String>>,
    /// As `--add-dir`.
    pub additional_directories: Option<Vec<String>>,
    pub model: Option<String>,
    /// Part of the claim itself: a mode the process cannot take refuses it.
    pub permission_mode: Option<PermissionMode>,
    /// `Some(None)` clears the limit (TS `null`).
    pub max_thinking_tokens: Option<Option<u64>>,
    /// Flag-tier settings overlay, as `apply_flag_settings`. Keys that
    /// govern hooks are refused before anything is sent.
    pub settings: Option<JsonMap>,
    pub append_system_prompt: Option<String>,
    pub title: Option<String>,
    /// Agent definitions, as the initialize `agents` object.
    pub agents: Option<JsonMap>,
}

/// The claim's answer (TS `SpareProcess.claimed` value).
#[derive(Debug, Clone, PartialEq)]
pub struct ClaimInfo {
    /// Canonical working directory.
    pub cwd: String,
    pub session_id: String,
    pub parked_ms: Option<u64>,
    pub sdk_mcp_settled: bool,
}

/// A claimed spare: the running session and what the claim did not apply.
pub struct ClaimedSession {
    /// The session, with its first prompt sent (the TS `Query`).
    pub client: ClaudeAgentClient,
    pub claim: ClaimInfo,
    /// `"model: ..."` / `"maxThinkingTokens: ..."` for options the CLI
    /// refused; the session runs without them (TS `option_not_applied`).
    pub options_not_applied: Vec<String>,
}

/// A parked CLI waiting to be bound to a session (TS `SpareProcess`).
pub struct SpareProcess {
    client: Option<ClaudeAgentClient>,
    /// The parking directory `prewarm` created, removed when it is empty.
    park_dir: Option<PathBuf>,
    sdk_mcp_servers: Vec<String>,
}

/// Alpha (TS `@alpha`): start a CLI with `--await-claim` in a parking
/// directory, run its start-up and initialize, and keep it waiting for a
/// session (TS `prewarm`). Claim it with [`SpareProcess::claim`].
///
/// Without `options.cwd` the spare parks in a new
/// `<config home>/spares/spare-XXXXXX` directory (config home from
/// `options.env` `CLAUDE_CONFIG_DIR` / `HOME` when `env` is set, else this
/// process's). `resume`, `continue_conversation` and `fork_session` are
/// refused.
pub async fn prewarm(
    options: ClaudeAgentOptions,
    initialize_timeout_ms: Option<u64>,
) -> Result<SpareProcess> {
    prewarm_inner(options, None, initialize_timeout_ms).await
}

/// [`prewarm`] over a caller-supplied transport (the `--await-claim` flag
/// and the parking `cwd` then only reach the options).
pub async fn prewarm_with_transport(
    options: ClaudeAgentOptions,
    transport: Box<dyn Transport>,
    initialize_timeout_ms: Option<u64>,
) -> Result<SpareProcess> {
    prewarm_inner(options, Some(transport), initialize_timeout_ms).await
}

async fn prewarm_inner(
    mut options: ClaudeAgentOptions,
    transport: Option<Box<dyn Transport>>,
    initialize_timeout_ms: Option<u64>,
) -> Result<SpareProcess> {
    if options.resume.is_some() || options.continue_conversation || options.fork_session {
        return Err(ClaudeSDKError::Other(
            "prewarm(): resume/continue/forkSession describe a session; a spare has none — pass them to query() instead".to_string(),
        ));
    }
    let park_dir = match &options.cwd {
        Some(_) => None,
        None => Some(make_park_dir(&options)?),
    };
    if let Some(dir) = &park_dir {
        options.cwd = Some(dir.to_string_lossy().into_owned());
    }
    options.extra_args.push(("await-claim".to_string(), None));
    let mut sdk_mcp_servers: Vec<String> = options.sdk_mcp_servers.keys().cloned().collect();
    sdk_mcp_servers.sort();
    let client = match transport {
        Some(transport) => ClaudeAgentClient::with_transport(options, transport),
        None => ClaudeAgentClient::new(options),
    };
    let warmed = match client {
        Ok(client) => warm(client, initialize_timeout_ms.or(Some(60_000))).await,
        Err(error) => Err(error),
    };
    match warmed {
        Ok(warm) => Ok(SpareProcess {
            client: Some(warm.client),
            park_dir,
            sdk_mcp_servers,
        }),
        Err(error) => {
            remove_park_dir(park_dir.as_ref());
            Err(error)
        }
    }
}

fn make_park_dir(options: &ClaudeAgentOptions) -> Result<PathBuf> {
    let home = match &options.env {
        None => crate::sessions::paths::claude_config_home_dir(),
        Some(env) => {
            let nonempty = |key: &str| env.get(key).map(|v| v.trim()).filter(|v| !v.is_empty());
            match nonempty("CLAUDE_CONFIG_DIR") {
                Some(dir) => PathBuf::from(dir),
                None => nonempty("HOME")
                    .map(PathBuf::from)
                    .or_else(dirs::home_dir)
                    .unwrap_or_default()
                    .join(".claude"),
            }
        }
    };
    let home = if home.is_absolute() {
        home
    } else {
        dirs::home_dir().unwrap_or_default().join(".claude")
    };
    if !home.is_absolute() {
        return Err(ClaudeSDKError::Other("prewarm(): no absolute config home to park the spare under (neither CLAUDE_CONFIG_DIR nor HOME gives an absolute path); set one of them to an absolute path or pass options.cwd".to_string()));
    }
    let spares = home.join("spares");
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(&spares)?;
    let suffix: String = uuid::Uuid::new_v4().simple().to_string()[..6].to_string();
    let dir = spares.join(format!("spare-{suffix}"));
    builder.recursive(false).create(&dir)?;
    Ok(dir)
}

/// `rmdir`, as TS: only an empty parking directory goes.
fn remove_park_dir(dir: Option<&PathBuf>) {
    if let Some(dir) = dir {
        let _ = std::fs::remove_dir(dir);
    }
}

impl SpareProcess {
    /// Bind the spare to a session and send its first message (TS
    /// `SpareProcess.claim` plus `claimed`).
    ///
    /// Writes, in TS order, the overlay keys that do not follow the claim,
    /// `claim_session`, `set_model`, `set_max_thinking_tokens` and the
    /// following overlay keys, then waits for their answers and sends
    /// `prompt`. A refused claim (`not_a_spare`, `cwd_not_found`, ...) or a
    /// refused overlay (`settings_not_applied: ...`) is an error and the
    /// process is let go; the prompt was not sent, so start the session with
    /// `query()`. Refused `model` / `max_thinking_tokens` are reported in
    /// [`ClaimedSession::options_not_applied`] and the session runs.
    ///
    /// Deviation: TS writes the prompt before the claim's answer (a refused
    /// claim then ends its Query with a `not_claimed` result); here it is
    /// written after, one round trip later.
    ///
    /// Fails without sending anything, leaving the spare claimable, when
    /// `settings` has a key that governs hooks; a second call fails too.
    pub async fn claim(
        &mut self,
        prompt: impl Into<UserMessageInput>,
        options: ClaimOptions,
    ) -> Result<ClaimedSession> {
        let hook_keys: Vec<&str> = HOOK_SETTINGS
            .into_iter()
            .filter(|key| {
                options
                    .settings
                    .as_ref()
                    .is_some_and(|s| s.contains_key(*key))
            })
            .collect();
        if !hook_keys.is_empty() {
            return Err(ClaudeSDKError::Other(format!(
                "SpareProcess.claim(): hook settings ({}) cannot be applied at claim; pass them to prewarm() in Options.settings, where they are in force before any hook, as on a cold start. Nothing was sent: this spare can still be claimed without them.",
                hook_keys.join(", ")
            )));
        }
        let mut client = self.client.take().ok_or_else(|| {
            ClaudeSDKError::Other(
                "SpareProcess.claim() can only be called once, and not after close()".to_string(),
            )
        })?;
        let cwd = resolve_claim_cwd(&options.cwd);

        let (before, after): (JsonMap, JsonMap) = options
            .settings
            .clone()
            .unwrap_or_default()
            .into_iter()
            .partition(|(key, _)| !FOLLOW_CLAIM.contains(&key.as_str()));
        let mut claim = json!({
            "subtype": "claim_session",
            "cwd": cwd,
            "sdk_mcp_servers": self.sdk_mcp_servers,
            "include_initialize": true,
        });
        let fields = [
            (
                "permission_mode",
                options.permission_mode.map(|m| json!(m.as_str())),
            ),
            ("env", options.env.as_ref().map(|env| json!(env))),
            (
                "additional_directories",
                options.additional_directories.as_ref().map(|d| json!(d)),
            ),
            (
                "append_system_prompt",
                options.append_system_prompt.as_ref().map(|p| json!(p)),
            ),
            ("title", options.title.as_ref().map(|t| json!(t))),
            ("agents", options.agents.clone().map(Value::Object)),
        ];
        for (key, value) in fields {
            if let Some(value) = value {
                claim[key] = value;
            }
        }

        // Each request is written on its first poll; `join!` polls in order.
        let flag =
            |settings: JsonMap| json!({"subtype": "apply_flag_settings", "settings": settings});
        let (overlay_before, claimed, model, thinking, overlay_after) = futures::join!(
            optional(
                &client,
                options.settings.is_some() && !before.is_empty(),
                flag(before)
            ),
            client.control(claim),
            optional(
                &client,
                options.model.is_some(),
                json!({"subtype": "set_model", "model": options.model}),
            ),
            optional(
                &client,
                options.max_thinking_tokens.is_some(),
                json!({"subtype": "set_max_thinking_tokens", "max_thinking_tokens": options.max_thinking_tokens.flatten()}),
            ),
            optional(&client, !after.is_empty(), flag(after)),
        );

        let response = match claimed {
            Ok(response) => response,
            Err(error) => {
                let _ = client.disconnect().await;
                remove_park_dir(self.park_dir.as_ref());
                return Err(error);
            }
        };
        remove_park_dir(self.park_dir.as_ref());
        let info = ClaimInfo {
            cwd: response
                .get("cwd")
                .and_then(Value::as_str)
                .unwrap_or(&cwd)
                .to_string(),
            session_id: response
                .get("session_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            parked_ms: response.get("parked_ms").and_then(Value::as_u64),
            sdk_mcp_settled: response
                .get("sdk_mcp_settled")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        };
        if let Some(Value::Object(mut claimed_init)) = response.get("initialize").cloned() {
            let stored = client.initialization_map();
            for key in APPLIED_KEYS {
                if claimed_init.get(key).is_none_or(Value::is_null) {
                    if let Some(value) = stored.as_ref().and_then(|init| init.get(key)) {
                        claimed_init.insert(key.to_string(), value.clone());
                    }
                }
            }
            *stored = Some(claimed_init);
        }
        if let Err(error) = overlay_before.and(overlay_after) {
            let _ = client.disconnect().await;
            return Err(ClaudeSDKError::Other(format!(
                "settings_not_applied: {error} — the prompt was not sent and the process was closed; start the session with query() (claimed session {})",
                info.session_id
            )));
        }
        let options_not_applied = [("model", model), ("maxThinkingTokens", thinking)]
            .into_iter()
            .filter_map(|(name, result)| result.err().map(|error| format!("{name}: {error}")))
            .collect();
        if let Err(error) = client.query(prompt).await {
            let _ = client.disconnect().await;
            return Err(error);
        }
        Ok(ClaimedSession {
            client,
            claim: info,
            options_not_applied,
        })
    }

    /// Terminate the spare without claiming it (TS `close()` before a claim).
    pub async fn close(mut self) -> Result<()> {
        let result = match self.client.take() {
            Some(mut client) => client.disconnect().await,
            None => Ok(()),
        };
        remove_park_dir(self.park_dir.as_ref());
        result
    }
}

async fn optional(client: &ClaudeAgentClient, send: bool, request: Value) -> Result<()> {
    if send {
        client.control(request).await?;
    }
    Ok(())
}

/// A relative `cwd` resolves against this process; `~` forms and absolute
/// paths go to the CLI as given.
fn resolve_claim_cwd(cwd: &str) -> String {
    let path = std::path::Path::new(cwd);
    if cwd.trim().is_empty() || path.is_absolute() || cwd == "~" || cwd.starts_with("~/") {
        return cwd.to_string();
    }
    std::path::absolute(path)
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| cwd.to_string())
}
