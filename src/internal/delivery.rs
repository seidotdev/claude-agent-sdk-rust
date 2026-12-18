//! Which options reach the CLI in the `initialize` request instead of argv
//! (TS `mcpServersDelivery`, `settingsDelivery`, `pluginDelivery`), and the
//! CLI-version gate that picks the mode for [`Delivery::Auto`]
//! (DECISIONS Q7).

use std::collections::BTreeMap;

use crate::error::{CLIConnectionError, Result};
use crate::internal::cli_discovery::{find_cli_path, version_check_skipped};
use crate::internal::transport::{probe_cli_version, TransportOptions};
use crate::types::{ClaudeAgentOptions, Delivery, MCPServerConfig, SDKPluginConfig};

/// A `MAJOR.MINOR.PATCH` Claude Code version.
pub(crate) type Version = (u64, u64, u64);

/// First CLI that reads `mcpServers` from initialize (sdk.d.ts
/// `mcpServersDelivery`: "Requires Claude Code 2.1.326 or newer").
pub(crate) const MCP_SERVERS_MIN: Version = (2, 1, 326);
/// First CLI that reads `settings` from initialize (sdk.d.ts
/// `settingsDelivery`: "Needs Claude Code 2.1.327 or newer").
pub(crate) const SETTINGS_MIN: Version = (2, 1, 327);
/// First CLI that reads `plugins` from initialize (sdk.d.ts
/// `pluginDelivery`: "Requires Claude Code 2.1.261 or newer").
pub(crate) const PLUGINS_MIN: Version = (2, 1, 261);

/// First CLI that accepts a `can_use_tool` allow without `updatedInput` and
/// then runs the tool with the original input. 2.1.206 rejects it (its answer
/// schema requires the key) and treats the tool as denied.
pub(crate) const ALLOW_WITHOUT_UPDATED_INPUT_MIN: Version = (2, 1, 207);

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
                    return Err(CLIConnectionError::new(format!(
                        "This Claude Code{version} is too old to read MCP servers over stdin, which is how this SDK sends them by default, so the session was ended and no further prompt was sent. Update the Claude Code you start through pathToClaudeCodeExecutable or spawnClaudeCodeProcess to {a}.{b}.{c} or newer, stop setting those options to use the bundled one, or set mcpServersDelivery: 'argv', which puts the servers' env and headers on Claude Code's command line, where other users of the machine can read them."
                    ))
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

/// Pick the mode for one option. `needed`: it has something to send.
pub(crate) fn gate(
    option: &str,
    mode: Delivery,
    needed: bool,
    version: Option<Version>,
    min: Version,
    cli_path: &str,
) -> Result<Delivery> {
    if !needed {
        return Ok(mode);
    }
    let supported = version.map(|v| v >= min);
    match (mode, supported) {
        (Delivery::Argv, _) => Ok(Delivery::Argv),
        (Delivery::Auto, Some(true)) => Ok(Delivery::Initialize),
        (Delivery::Auto, _) => Ok(Delivery::Argv),
        (Delivery::Initialize, Some(false)) => {
            let (a, b, c) = min;
            let (x, y, z) = version.unwrap_or_default();
            Err(CLIConnectionError::new(format!(
                "{option} = Delivery::Initialize needs Claude Code {a}.{b}.{c} or newer, but {cli_path} is {x}.{y}.{z}. Update Claude Code, or use Delivery::Argv (the value then goes on the command line, where other users of the machine can read it)."
            ))
            .into())
        }
        // Unknown version: the caller asked for it explicitly.
        (Delivery::Initialize, _) => Ok(Delivery::Initialize),
    }
}

/// Replace `Auto` (and check `Initialize`) for each delivery option that has
/// something to send, probing `claude --version` only when one needs it or
/// `can_use_tool` is set (for [`ALLOW_WITHOUT_UPDATED_INPUT_MIN`]). Returns
/// the probed version. For the subprocess transport, before spawn.
pub(crate) async fn resolve_deliveries(
    options: &mut ClaudeAgentOptions,
) -> Result<Option<Version>> {
    let mut all_initialize = TransportOptions::from(&*options);
    all_initialize.mcp_servers_delivery = Delivery::Initialize;
    all_initialize.settings_delivery = Delivery::Initialize;
    all_initialize.plugin_delivery = Delivery::Initialize;
    let wanted = init_deliveries(&all_initialize);
    let needs = [
        wanted.mcp_servers.is_some(),
        wanted.settings.is_some(),
        wanted.plugins.is_some(),
    ];
    let modes = [
        options.mcp_servers_delivery,
        options.settings_delivery,
        options.plugin_delivery,
    ];
    if options.can_use_tool.is_none()
        && !needs
            .iter()
            .zip(modes)
            .any(|(needed, mode)| *needed && mode != Delivery::Argv)
    {
        return Ok(None);
    }

    let cli_path = find_cli_path(options.cli_path.as_deref())?;
    let version = if version_check_skipped() {
        None
    } else {
        probe_cli_version(&cli_path, &all_initialize).await
    };
    options.mcp_servers_delivery = gate(
        "mcp_servers_delivery",
        modes[0],
        needs[0],
        version,
        MCP_SERVERS_MIN,
        &cli_path,
    )?;
    options.settings_delivery = gate(
        "settings_delivery",
        modes[1],
        needs[1],
        version,
        SETTINGS_MIN,
        &cli_path,
    )?;
    options.plugin_delivery = gate(
        "plugin_delivery",
        modes[2],
        needs[2],
        version,
        PLUGINS_MIN,
        &cli_path,
    )?;
    Ok(version)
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

    #[test]
    fn gate_cutoffs_and_unknown_versions() {
        let gate = |mode, version| gate("x", mode, true, version, (2, 1, 326), "/c");
        assert_eq!(
            gate(Delivery::Auto, Some((2, 1, 326))).unwrap(),
            Delivery::Initialize
        );
        assert_eq!(
            gate(Delivery::Auto, Some((3, 0, 0))).unwrap(),
            Delivery::Initialize
        );
        assert_eq!(
            gate(Delivery::Auto, Some((2, 1, 325))).unwrap(),
            Delivery::Argv
        );
        assert_eq!(gate(Delivery::Auto, None).unwrap(), Delivery::Argv);
        assert_eq!(
            gate(Delivery::Argv, Some((9, 9, 9))).unwrap(),
            Delivery::Argv
        );
        assert_eq!(
            gate(Delivery::Initialize, None).unwrap(),
            Delivery::Initialize
        );
        let err = gate(Delivery::Initialize, Some((2, 1, 300))).unwrap_err();
        assert!(
            err.to_string().contains(
                "x = Delivery::Initialize needs Claude Code 2.1.326 or newer, but /c is 2.1.300"
            ),
            "{err}"
        );
        // Nothing to send: the mode is left alone, even when unsupported.
        assert_eq!(
            super::gate(
                "x",
                Delivery::Initialize,
                false,
                Some((1, 0, 0)),
                (2, 1, 326),
                "/c"
            )
            .unwrap(),
            Delivery::Initialize
        );
    }
}
