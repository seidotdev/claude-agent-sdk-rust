//! Which options reach the CLI in the `initialize` request instead of argv
//! (TS `mcpServersDelivery`, `settingsDelivery`, `pluginDelivery`,
//! `managedSettingsDelivery`, `disallowedToolsDelivery`,
//! `additionalDirectoriesDelivery`, and plugins `requiredByOrganization`),
//! and the CLI-version gate that picks the mode for [`Delivery::Auto`]
//! (DECISIONS Q7, Q13).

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
/// First CLI that reads `managedSettings` from initialize: 2.1.323 answers
/// `managed_settings_applied: true`, 2.1.322 rejects
/// `--managed-settings-in-initialize` as an unknown option.
pub(crate) const MANAGED_SETTINGS_MIN: Version = (2, 1, 323);
/// First CLI that reads `disallowedTools` from initialize: 2.1.327 answers
/// `disallowed_tools_applied: true`, 2.1.326 rejects `--initialize-fields`.
pub(crate) const DISALLOWED_TOOLS_MIN: Version = (2, 1, 327);
/// First CLI that reads `additionalDirectories` from initialize: 2.1.336
/// answers `additional_directories_applied: true`, 2.1.335 rejects the name
/// in `--initialize-fields`.
pub(crate) const ADDITIONAL_DIRECTORIES_MIN: Version = (2, 1, 336);
/// First CLI whose initialize plugin schema has `requiredByOrganization`
/// (2.1.325's binary has no such key); before it, required plugins go on
/// argv only.
pub(crate) const REQUIRED_PLUGINS_MIN: Version = (2, 1, 326);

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
    /// Initialize `plugins`: all of them with `plugin_delivery` `Initialize`
    /// (TS `Jd`), else those `required_by_organization` (TS `bR`), which
    /// also stay on argv.
    pub plugins: Option<Vec<SDKPluginConfig>>,
    /// TS `Jd`: the plugins go in initialize only, not as `--plugin-dir`.
    pub plugins_via_initialize: bool,
    /// Initialize `managedSettings` (TS `hR`).
    pub managed_settings: Option<serde_json::Value>,
    /// Initialize `disallowedTools` (TS `BU`).
    pub disallowed_tools: Option<Vec<String>>,
    /// Initialize `additionalDirectories` (TS `zU`).
    pub additional_directories: Option<Vec<String>>,
}

impl InitDeliveries {
    /// The CLI must read initialize at launch (`--await-initialize`).
    pub(crate) fn await_initialize(&self) -> bool {
        self.mcp_servers.is_some()
            || self.settings.is_some()
            || self.plugins.is_some()
            || self.managed_settings.is_some()
            || self.disallowed_tools.is_some()
            || self.additional_directories.is_some()
    }

    /// `--initialize-fields`, in TS order.
    pub(crate) fn initialize_fields(&self) -> Vec<&'static str> {
        [
            (self.settings.is_some(), "settings"),
            (self.disallowed_tools.is_some(), "disallowedTools"),
            (
                self.additional_directories.is_some(),
                "additionalDirectories",
            ),
        ]
        .into_iter()
        .filter_map(|(sent, name)| sent.then_some(name))
        .collect()
    }
}

/// TS `Qd`: `extra_args` point the CLI at a remote session (`sdk-url`),
/// which reads no launch fields from initialize.
fn sdk_url(options: &TransportOptions) -> bool {
    options
        .extra_args
        .iter()
        .any(|(flag, _)| flag == "sdk-url" || flag.starts_with("sdk-url="))
}

/// TS `vpt`, the text of `Eie`'s `DeprecationWarning`.
const SETTINGS_ARGV_DEPRECATED: &str = "This app starts its own Claude Code (pathToClaudeCodeExecutable or spawnClaudeCodeProcess) and doesn't set settingsDelivery, so its inline settings or sandbox option go on Claude Code's command line, where other users of the machine can read them. This default is deprecated. A future Claude Agent SDK release will send them over stdin, and a Claude Code older than 2.1.327 can't read them there, so its sessions won't start. Check that this Claude Code is 2.1.327 or newer and set settingsDelivery: 'initialize', or set settingsDelivery: 'argv' to keep them on the command line. Either setting stops this warning.";

/// TS `vU`'s condition for `Eie`: `settings_delivery` unset, inline
/// settings (or a sandbox) to send, no `sdk-url`, and a Claude Code the app
/// starts itself: a non-empty `cli_path` (TS `pathToClaudeCodeExecutable`,
/// which TS tests for truthiness) or a custom transport (TS
/// `spawnClaudeCodeProcess`). `host_spawn` is TS `hostSpawn`, which TS does
/// not test. The default `PATH` discovery plays TS's bundled binary.
fn settings_argv_deprecated(options: &TransportOptions, custom_transport: bool) -> bool {
    options.settings_delivery.is_none()
        && (custom_transport || options.cli_path.as_deref().is_some_and(|p| !p.is_empty()))
        && !sdk_url(options)
        && inline_settings(options).is_some()
}

/// TS `Eie`: the deprecation warning, once per process.
pub(crate) fn warn_if_settings_on_argv(
    options: &crate::types::ClaudeAgentOptions,
    custom_transport: bool,
) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static WARNED: AtomicBool = AtomicBool::new(false);
    if !WARNED.load(Ordering::SeqCst)
        && settings_argv_deprecated(&TransportOptions::from(options), custom_transport)
        && !WARNED.swap(true, Ordering::SeqCst)
    {
        tracing::warn!(
            target: "claude_agent_sdk::DeprecationWarning",
            code = "CLAUDE_SDK_SETTINGS_ARGV_DEPRECATED",
            "{SETTINGS_ARGV_DEPRECATED}"
        );
    }
}

pub(crate) fn init_deliveries(options: &TransportOptions) -> InitDeliveries {
    let mut out = InitDeliveries::default();
    let sdk_url = sdk_url(options);

    // As TS: in-process server names go in initialize whatever the
    // delivery, and never on `--mcp-config`.
    let mut sdk_names: Vec<String> = options.sdk_mcp_servers.keys().cloned().collect();
    sdk_names.sort();
    out.sdk_mcp_servers = (!sdk_names.is_empty()).then_some(sdk_names);

    // A raw `mcp_servers_config` stays on argv and replaces these.
    if options.mcp_servers_delivery == Delivery::Initialize
        && options.mcp_servers_config.is_none()
        && !sdk_url
    {
        let external: serde_json::Map<_, _> = external_mcp_servers(options)
            .filter_map(|(name, config)| Some((name.clone(), serde_json::to_value(config).ok()?)))
            .collect();
        out.mcp_servers = (!external.is_empty()).then_some(external);
    }

    if options.settings_delivery == Some(Delivery::Initialize) && !sdk_url {
        out.settings = inline_settings(options);
    }

    out.plugins_via_initialize =
        options.plugin_delivery == Delivery::Initialize && !options.plugins.is_empty();
    let required: Vec<SDKPluginConfig> = options
        .plugins
        .iter()
        .filter(|plugin| !sdk_url && plugin.required_by_organization == Some(true))
        .cloned()
        .collect();
    if out.plugins_via_initialize {
        out.plugins = Some(options.plugins.clone());
    } else if !required.is_empty() {
        out.plugins = Some(required);
    }

    if options.managed_settings_delivery == Delivery::Initialize {
        out.managed_settings = options
            .managed_settings
            .clone()
            .filter(|settings| crate::sessions::js::truthy(Some(settings)));
    }
    if options.disallowed_tools_delivery == Delivery::Initialize
        && !options.disallowed_tools.is_empty()
    {
        out.disallowed_tools = Some(options.disallowed_tools.clone());
    }
    if options.additional_directories_delivery == Delivery::Initialize
        && !options.add_dirs.is_empty()
    {
        out.additional_directories = Some(options.add_dirs.clone());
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
    /// How many plugins it named.
    plugins: usize,
    managed_settings: bool,
    disallowed_tools: bool,
    additional_directories: bool,
}

impl Delivered {
    pub(crate) fn of(fields: &serde_json::Map<String, serde_json::Value>) -> Self {
        Self {
            mcp_servers: fields.contains_key("mcpServers"),
            settings: fields.contains_key("settings"),
            plugins: fields
                .get("plugins")
                .and_then(serde_json::Value::as_array)
                .map_or(0, Vec::len),
            managed_settings: fields.contains_key("managedSettings"),
            disallowed_tools: fields.contains_key("disallowedTools"),
            additional_directories: fields.contains_key("additionalDirectories"),
        }
    }

    /// Whether the prompt waits for the initialize answer (TS
    /// `sendsLaunchFields`).
    pub(crate) fn launch_fields(&self) -> bool {
        self.managed_settings
            || self.settings
            || self.disallowed_tools
            || self.additional_directories
            || self.mcp_servers
    }

    /// Check the initialize response as TS `ph.initialize` does: unconfirmed
    /// managed settings, settings, disallowed tools or additional
    /// directories, or a CLI too old to report `mcp_servers_applied`, end
    /// the session; servers it did not load warn on the `first` initialize
    /// only, unconfirmed plugins on every one.
    pub(crate) fn check(&self, response: &serde_json::Value, first: bool) -> Result<()> {
        let applied = |key: &str| response.get(key).and_then(serde_json::Value::as_bool);
        if self.managed_settings && applied("managed_settings_applied") != Some(true) {
            return Err(CLIConnectionError::new(
                "Claude Code did not confirm the managed settings sent with managedSettingsDelivery 'initialize', so the session was ended and no further prompt was sent. For a cloud session, use 'argv', because it does not read this delivery. Otherwise check that no wrapper changes the launch flags or the initialize request.",
            )
            .into());
        }
        let unconfirmed: Vec<&str> = [
            (self.settings, "settings_applied", "settings"),
            (
                self.disallowed_tools,
                "disallowed_tools_applied",
                "disallowedTools",
            ),
            (
                self.additional_directories,
                "additional_directories_applied",
                "additionalDirectories",
            ),
        ]
        .into_iter()
        .filter(|(sent, key, _)| *sent && applied(key) != Some(true))
        .map(|(_, _, name)| name)
        .collect();
        if !unconfirmed.is_empty() {
            let deliveries: Vec<String> = unconfirmed
                .iter()
                .map(|name| format!("{name}Delivery"))
                .collect();
            return Err(CLIConnectionError::new(format!(
                "Claude Code did not confirm the {} sent in the initialize request, so the session was ended and no further prompt was sent. For a cloud session, set {} to 'argv', because a cloud session does not read them from that request. Otherwise update Claude Code if it is older than this Agent SDK, and check that no wrapper changes the launch flags or the initialize request.",
                unconfirmed.join(" and "),
                deliveries.join(" and ")
            ))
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
        if self.plugins > 0 && applied("plugins_applied") != Some(true) {
            tracing::warn!(
                "[Query.initialize] Claude Code reported plugins_applied={} for {} plugins sent in the initialize request; the process is running with the plugins it was launched with.",
                crate::sessions::js::to_string(response.get("plugins_applied")),
                self.plugins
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
/// something to send, and keep `required_by_organization` plugins out of
/// initialize on a CLI not known to read them. Probes `claude --version`
/// only when one of these needs it or `can_use_tool` is set (for
/// [`ALLOW_WITHOUT_UPDATED_INPUT_MIN`]); a custom transport is never probed,
/// so its version is unknown. Returns the probed version.
pub(crate) async fn resolve_deliveries(
    options: &mut ClaudeAgentOptions,
    custom_transport: bool,
) -> Result<Option<Version>> {
    let mut all_initialize = TransportOptions::from(&*options);
    all_initialize.mcp_servers_delivery = Delivery::Initialize;
    all_initialize.settings_delivery = Some(Delivery::Initialize);
    all_initialize.plugin_delivery = Delivery::Initialize;
    all_initialize.managed_settings_delivery = Delivery::Initialize;
    all_initialize.disallowed_tools_delivery = Delivery::Initialize;
    all_initialize.additional_directories_delivery = Delivery::Initialize;
    let wanted = init_deliveries(&all_initialize);
    let required_plugins = !sdk_url(&all_initialize)
        && options
            .plugins
            .iter()
            .any(|plugin| plugin.required_by_organization == Some(true));
    // An unset `settings_delivery` is argv (TS `mo === undefined`).
    let settings_mode = options.settings_delivery.unwrap_or(Delivery::Argv);
    let gated = [
        (options.mcp_servers_delivery, wanted.mcp_servers.is_some()),
        (settings_mode, wanted.settings.is_some()),
        (options.plugin_delivery, wanted.plugins_via_initialize),
        (
            options.managed_settings_delivery,
            wanted.managed_settings.is_some(),
        ),
        (
            options.disallowed_tools_delivery,
            wanted.disallowed_tools.is_some(),
        ),
        (
            options.additional_directories_delivery,
            wanted.additional_directories.is_some(),
        ),
    ];
    let probe = !custom_transport
        && (options.can_use_tool.is_some()
            || required_plugins
            || gated
                .iter()
                .any(|(mode, needed)| *needed && *mode != Delivery::Argv));
    let (version, cli_path) = if probe {
        let cli_path = find_cli_path(options.cli_path.as_deref())?;
        let version = if version_check_skipped() {
            None
        } else {
            probe_cli_version(&cli_path, &all_initialize).await
        };
        (version, cli_path)
    } else {
        (None, String::new())
    };
    let gate = |option, (mode, needed), min| gate(option, mode, needed, version, min, &cli_path);
    options.mcp_servers_delivery = gate("mcp_servers_delivery", gated[0], MCP_SERVERS_MIN)?;
    if options.settings_delivery.is_some() {
        options.settings_delivery = Some(gate("settings_delivery", gated[1], SETTINGS_MIN)?);
    }
    options.plugin_delivery = gate("plugin_delivery", gated[2], PLUGINS_MIN)?;
    options.managed_settings_delivery =
        gate("managed_settings_delivery", gated[3], MANAGED_SETTINGS_MIN)?;
    options.disallowed_tools_delivery =
        gate("disallowed_tools_delivery", gated[4], DISALLOWED_TOOLS_MIN)?;
    options.additional_directories_delivery = gate(
        "additional_directories_delivery",
        gated[5],
        ADDITIONAL_DIRECTORIES_MIN,
    )?;
    // TS `bR` sends them in initialize (with `--await-initialize`) whatever
    // `pluginDelivery` is; an older or unknown CLI gets them on argv only.
    if required_plugins
        && options.plugin_delivery != Delivery::Initialize
        && !version.is_some_and(|v| v >= REQUIRED_PLUGINS_MIN)
    {
        for plugin in &mut options.plugins {
            plugin.required_by_organization = None;
        }
    }
    Ok(version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_argv_deprecation_follows_ts_vu() {
        use crate::types::{ClaudeAgentOptions, SandboxSettings};
        let base = || {
            ClaudeAgentOptions::builder()
                .settings(r#"{"a":1}"#)
                .cli_path("/usr/local/bin/claude")
        };
        let fires = |builder: crate::options::ClaudeAgentOptionsBuilder, custom: bool| {
            settings_argv_deprecated(&TransportOptions::from(&builder.build()), custom)
        };
        assert!(fires(base(), false));
        // An explicit delivery, either one, silences it.
        assert!(!fires(base().settings_delivery(Delivery::Argv), false));
        assert!(!fires(
            base().settings_delivery(Delivery::Initialize),
            false
        ));
        // TS's bundled binary (Rust: `PATH` discovery) does not warn; a custom
        // transport (TS `spawnClaudeCodeProcess`) does; `""` is falsy in TS.
        let no_path = || ClaudeAgentOptions::builder().settings(r#"{"a":1}"#);
        assert!(!fires(no_path(), false));
        assert!(fires(no_path(), true));
        assert!(!fires(no_path().cli_path(""), false));
        assert!(!fires(
            base().extra_arg("sdk-url", Some("wss://h".into())),
            false
        ));
        // Only inline settings count: a sandbox alone does, a path or bad JSON not.
        let sandbox: SandboxSettings = serde_json::from_value(serde_json::json!({})).unwrap();
        let path_only = || ClaudeAgentOptions::builder().cli_path("claude");
        assert!(fires(path_only().sandbox(sandbox), false));
        assert!(!fires(path_only().settings("/etc/settings.json"), false));
        assert!(!fires(path_only().settings("{oops}"), false));
        assert!(!fires(path_only(), false));
    }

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

        // TS `ph.initialize`: managed settings first, then every other
        // unconfirmed field in one message (`true` only confirms).
        let response = serde_json::json!({"disallowed_tools_applied": true, "additional_directories_applied": 1});
        let all = [
            "managedSettings",
            "settings",
            "disallowedTools",
            "additionalDirectories",
        ];
        let err = sent(&all).check(&response, true).unwrap_err().to_string();
        assert!(
            err.contains("managed settings sent with managedSettingsDelivery 'initialize'"),
            "{err}"
        );
        let err = sent(&all[1..])
            .check(&response, false)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("did not confirm the settings and additionalDirectories sent in the initialize request")
                && err.contains("set settingsDelivery and additionalDirectoriesDelivery to 'argv'"),
            "{err}"
        );
        let response =
            serde_json::json!({"managed_settings_applied": true, "disallowed_tools_applied": true});
        assert!(sent(&["managedSettings", "disallowedTools"])
            .check(&response, true)
            .is_ok());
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
