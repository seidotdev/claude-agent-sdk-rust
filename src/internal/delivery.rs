//! Which options reach the CLI in the `initialize` request instead of argv
//! (TS `mcpServersDelivery`, `settingsDelivery`, `pluginDelivery`).

use std::collections::BTreeMap;

use crate::error::{CLIConnectionError, Result};
use crate::internal::transport::TransportOptions;
use crate::types::{Delivery, MCPServerConfig, SDKPluginConfig};

/// First CLI that reads `mcpServers` from initialize (sdk.d.ts
/// `mcpServersDelivery`: "Requires Claude Code 2.1.326 or newer").
const MCP_SERVERS_MIN: (u64, u64, u64) = (2, 1, 326);

/// What goes in the initialize request instead of on argv. A field is
/// `Some` only when its delivery is `Initialize` and it has something to send.
#[derive(Debug, Default)]
pub(crate) struct InitDeliveries {
    /// The stdio/SSE/HTTP servers (initialize `mcpServers`).
    pub mcp_servers: Option<serde_json::Map<String, serde_json::Value>>,
    /// In-process server names (initialize `sdkMcpServers`).
    pub sdk_mcp_servers: Option<Vec<String>>,
    /// Inline settings merged with `sandbox` (initialize `settings`).
    pub settings: Option<serde_json::Map<String, serde_json::Value>>,
    pub plugins: Option<Vec<SDKPluginConfig>>,
}

impl InitDeliveries {
    /// The CLI must read initialize at launch (`--await-initialize`).
    pub(crate) fn await_initialize(&self) -> bool {
        self.mcp_servers.is_some() || self.settings.is_some() || self.plugins.is_some()
    }
}

pub(crate) fn init_deliveries(options: &TransportOptions) -> InitDeliveries {
    let mut out = InitDeliveries::default();

    // As TS: in-process server names go in initialize whatever the
    // delivery, and never on `--mcp-config`.
    let mut sdk_names: Vec<String> = options.sdk_mcp_servers.keys().cloned().collect();
    sdk_names.sort();
    out.sdk_mcp_servers = (!sdk_names.is_empty()).then_some(sdk_names);

    // A raw `mcp_servers_config` stays on argv and replaces these.
    if options.mcp_servers_delivery == Delivery::Initialize && options.mcp_servers_config.is_none()
    {
        let external: serde_json::Map<_, _> = external_mcp_servers(options)
            .filter_map(|(name, config)| Some((name.clone(), serde_json::to_value(config).ok()?)))
            .collect();
        out.mcp_servers = (!external.is_empty()).then_some(external);
    }

    if options.settings_delivery == Delivery::Initialize {
        out.settings = inline_settings(options);
    }

    if options.plugin_delivery == Delivery::Initialize && !options.plugins.is_empty() {
        out.plugins = Some(options.plugins.clone());
    }

    out
}

/// The servers the CLI starts itself (every `mcp_servers` entry but the
/// in-process ones), by name.
pub(crate) fn external_mcp_servers(
    options: &TransportOptions,
) -> impl Iterator<Item = (&String, &MCPServerConfig)> {
    let sorted: BTreeMap<_, _> = options.mcp_servers.iter().collect();
    sorted
        .into_iter()
        .filter(|(name, _)| !options.sdk_mcp_servers.contains_key(*name))
}

/// The inline settings object (merged with `sandbox`), or `None` for a
/// settings file path (always argv), nothing to send, or settings that do not
/// parse (argv then reports the error, as TS does).
fn inline_settings(
    options: &TransportOptions,
) -> Option<serde_json::Map<String, serde_json::Value>> {
    if let Some(settings) = options.settings.as_deref().filter(|s| !s.is_empty()) {
        let trimmed = crate::sessions::prompt::js_trim(settings);
        if !(trimmed.starts_with('{') && trimmed.ends_with('}')) {
            return None;
        }
    }
    let value = crate::internal::cli_args::build_settings_value(options).ok()??;
    match crate::sessions::js::json_parse(&value)? {
        serde_json::Value::Object(map) => Some(map),
        _ => None,
    }
}

/// Which delivered fields an initialize request carried.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Delivered {
    mcp_servers: bool,
    settings: bool,
    plugins: bool,
}

impl Delivered {
    pub(crate) fn of(fields: &serde_json::Map<String, serde_json::Value>) -> Self {
        Self {
            mcp_servers: fields.contains_key("mcpServers"),
            settings: fields.contains_key("settings"),
            plugins: fields.contains_key("plugins"),
        }
    }

    /// Check the initialize response as TS `ph.initialize` does: unconfirmed
    /// settings or a CLI too old to report `mcp_servers_applied` end the
    /// session; servers it did not load warn on the `first` initialize only,
    /// unconfirmed plugins on every one.
    pub(crate) fn check(&self, response: &serde_json::Value, first: bool) -> Result<()> {
        let applied = |key: &str| response.get(key).and_then(serde_json::Value::as_bool);
        if self.settings && applied("settings_applied") != Some(true) {
            return Err(CLIConnectionError::new(
                "Claude Code did not confirm the settings sent in the initialize request, so the session was ended and no further prompt was sent. For a cloud session, set settingsDelivery to 'argv', because a cloud session does not read them from that request. Otherwise update Claude Code if it is older than this Agent SDK, and check that no wrapper changes the launch flags or the initialize request.",
            )
            .into());
        }
        if self.mcp_servers {
            match applied("mcp_servers_applied") {
                None => {
                    let (a, b, c) = MCP_SERVERS_MIN;
                    let version = response
                        .get("claude_code_version")
                        .and_then(serde_json::Value::as_str)
                        .map(|version| format!(" (version {version})"))
                        .unwrap_or_default();
                    return Err(CLIConnectionError {
                        metadata: crate::error::ErrorMetadata {
                            telemetry_message: Some(
                                "Claude Code too old to read MCP servers from initialize"
                                    .to_string(),
                            ),
                            ..Default::default()
                        }
                        .boxed(),
                        ..CLIConnectionError::new(format!(
                            "This Claude Code{version} is too old to read MCP servers over stdin, which is how this SDK sends them by default, so the session was ended and no further prompt was sent. Update the Claude Code you start through pathToClaudeCodeExecutable or spawnClaudeCodeProcess to {a}.{b}.{c} or newer, stop setting those options to use the bundled one, or set mcpServersDelivery: 'argv', which puts the servers' env and headers on Claude Code's command line, where other users of the machine can read them."
                        ))
                    }
                    .into());
                }
                Some(false) if first => tracing::warn!(
                    "Claude Code reported that it did not load the MCP servers sent in the initialize request, so this session may be running without them. A cloud session never starts them; otherwise check that no wrapper removes --await-initialize from the launch."
                ),
                Some(_) => {}
            }
        }
        if self.plugins && applied("plugins_applied") != Some(true) {
            tracing::warn!(
                "Claude Code did not confirm the plugins sent in the initialize request; the session runs with the plugins it was launched with."
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initialize_response_must_confirm_delivered_fields() {
        let sent = |keys: &[&str]| {
            Delivered::of(
                &keys
                    .iter()
                    .map(|key| (key.to_string(), serde_json::Value::Null))
                    .collect(),
            )
        };
        let response = serde_json::json!({});
        assert!(sent(&[]).check(&response, true).is_ok());
        let err = sent(&["settings"]).check(&response, true).unwrap_err();
        assert!(
            err.to_string().contains("did not confirm the settings"),
            "{err}"
        );
        let err = sent(&["mcpServers"]).check(&response, true).unwrap_err();
        assert!(err.to_string().contains("2.1.326 or newer"), "{err}");
        // Not loaded or unconfirmed plugins only warn.
        let response = serde_json::json!({"mcp_servers_applied": false});
        assert!(sent(&["mcpServers", "plugins"])
            .check(&response, true)
            .is_ok());
        let response = serde_json::json!({"settings_applied": true});
        assert!(sent(&["settings"]).check(&response, true).is_ok());
    }
}
