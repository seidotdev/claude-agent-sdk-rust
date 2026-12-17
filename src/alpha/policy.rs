//! The policy (managed) tier of `resolveSettings`: a port of the CLI's
//! first-wins composition as the TS SDK runs it on a host (`gq` → `Bl` /
//! `zo` in the 0.3.350 bundle).

use super::settings::{env_flag, is_missing, merge, read_settings_file, FileRead, JsonMap};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Keys that do not count as policy content (TS `No`).
const NOT_CONTENT: [&str; 2] = ["managedSourcesBehavior", "wslInheritsWindowsSettings"];
/// Allow-lists a host's `managedSettings` may add when no admin sets them
/// (TS `Ur`).
const ALLOW_LISTS: [&str; 4] = [
    "allowedMcpServers",
    "availableModels",
    "strictKnownMarketplaces",
    "allowedProviders",
];
/// Feature switches that only turn something off (TS `_p` / `Ep`).
const OFF_WHEN_TRUE: [&str; 4] = [
    "disableRemoteControl",
    "disableAgentView",
    "disableWorkflows",
    "disableArtifact",
];
const OFF_WHEN_FALSE: [&str; 2] = ["enableWorkflows", "enableArtifact"];
/// Keys only an administrator may set (TS `xl`), dropped from a document
/// the user account can write.
const ADMIN_ONLY: [&str; 4] = [
    "managedMcpServers",
    "isolation",
    "attributionProjectPolicy",
    "lockedEffortLevel",
];
/// `managedSettingsOverride` keys that are never taken (TS `Sm`) and that
/// refuse start-up (TS `Sb`).
const OVERRIDE_IGNORED: [&str; 9] = [
    "cleanupPeriodDays",
    "desktopSessionCleanupPeriodDays",
    "enabledPlugins",
    "prependPlugins",
    "appendPlugins",
    "extraKnownMarketplaces",
    "additionalMarketplaces",
    "syncClaudeAiSkills",
    "syncClaudeAiPlugins",
];
const OVERRIDE_REFUSED: [&str; 2] = ["policyHelper", "policyHelpers"];

/// `readRegistryPolicy`'s answer: the unexpanded text of the `Settings`
/// value under `SOFTWARE\Policies\ClaudeCode` in each hive, `None` where
/// that value is absent.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RegistryPolicy {
    pub hklm: Option<String>,
    pub hkcu: Option<String>,
}

/// TS `readRegistryPolicy`: called on native Windows in place of `reg.exe`.
/// Return `None` where either value cannot be told; `reg.exe` then runs.
#[derive(Clone)]
pub struct ReadRegistryPolicy(pub Arc<dyn Fn() -> Option<RegistryPolicy> + Send + Sync>);

impl std::fmt::Debug for ReadRegistryPolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ReadRegistryPolicy(..)")
    }
}

/// A machine policy source that may be present but did not load (an item
/// of TS `machinePolicy.didNotLoad`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MachinePolicySource {
    /// A macOS MDM profile.
    Profile,
    /// The Windows HKLM policy value.
    Registry,
    /// The managed-settings file or a drop-in.
    File,
}

/// Where the machine's own policy documents live (a test seam: the public
/// entry point always uses [`PolicyRoots::system`]).
#[derive(Debug, Clone)]
pub(crate) struct PolicyRoots {
    pub managed_dir: PathBuf,
    /// macOS managed preference plists, highest first.
    pub plists: Vec<PathBuf>,
    /// Under WSL: where the Windows policy is read.
    pub wsl: Option<WslRoots>,
}

/// TS `Fr` and `co`: Windows' `reg.exe` and managed folder, seen from WSL.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WslRoots {
    pub reg_exe: PathBuf,
    pub windows_dir: PathBuf,
}

impl PolicyRoots {
    pub fn system() -> Self {
        let managed_dir = PathBuf::from(if cfg!(target_os = "macos") {
            "/Library/Application Support/ClaudeCode"
        } else if cfg!(windows) {
            "C:\\Program Files\\ClaudeCode"
        } else {
            "/etc/claude-code"
        });
        let mut plists = Vec::new();
        if cfg!(target_os = "macos") {
            // TS `Qp`: the per-user profile, then the device-level one.
            let user = std::env::var("USER").unwrap_or_default();
            if !["", ".", ".."].contains(&user.as_str())
                && !user.chars().any(|c| c == '/' || c.is_control())
            {
                plists.push(PathBuf::from(format!(
                    "/Library/Managed Preferences/{user}/com.anthropic.claudecode.plist"
                )));
            }
            plists.push(PathBuf::from(
                "/Library/Managed Preferences/com.anthropic.claudecode.plist",
            ));
        }
        let wsl = reads_windows_policy().then(|| WslRoots {
            reg_exe: PathBuf::from("/mnt/c/Windows/System32/reg.exe"),
            windows_dir: PathBuf::from("/mnt/c/Program Files/ClaudeCode"),
        });
        Self {
            managed_dir,
            plists,
            wsl,
        }
    }
}

/// TS `zr`: Linux under WSL, where the Windows policy chain is read. A
/// cloud cowork session (TS `Ou`) does not trust `WSL_DISTRO_NAME`.
fn reads_windows_policy() -> bool {
    if !cfg!(target_os = "linux") {
        return false;
    }
    let cowork = std::env::var("CLAUDE_CODE_ENTRYPOINT")
        .is_ok_and(|entry| COWORK_ENTRYPOINTS.contains(&entry.as_str()));
    if std::env::var_os("WSL_DISTRO_NAME").is_some_and(|v| !v.is_empty()) && !cowork {
        return true;
    }
    std::fs::read_to_string("/proc/version").is_ok_and(|text| {
        let text = text.to_lowercase();
        text.contains("microsoft") || text.contains("wsl")
    })
}

/// TS `ai`: entry points of a cloud cowork session.
pub(crate) const COWORK_ENTRYPOINTS: [&str; 2] = ["remote_cowork", "remote_cowork_trigger"];

/// One policy document as read: `settings` is `None` when absent or not
/// loaded; `failed` marks a document that is there but did not load.
#[derive(Debug, Default, Clone)]
pub(crate) struct PolicyDoc {
    pub settings: Option<JsonMap>,
    pub failed: bool,
}

/// What the policy tier resolved to.
#[derive(Debug, Default)]
pub(crate) struct PolicyResult {
    pub settings: Option<JsonMap>,
    pub origin: Option<&'static str>,
    pub did_not_load: Vec<MachinePolicySource>,
    /// Admin tiers that are not remote, for the `cleanupPeriodDays` floor.
    pub machine_tiers: Vec<JsonMap>,
    pub override_report: Option<(Vec<String>, Vec<String>)>,
}

pub(crate) struct PolicyInputs<'a> {
    pub managed_settings: Option<&'a JsonMap>,
    pub server_managed_settings: Option<&'a JsonMap>,
    pub managed_settings_override: Option<&'a JsonMap>,
    pub read_registry_policy: Option<&'a ReadRegistryPolicy>,
}

/// TS `jr`: a key other than [`NOT_CONTENT`] whose value is not an
/// all-empty object.
pub(crate) fn has_content(settings: &JsonMap) -> bool {
    settings
        .iter()
        .any(|(key, value)| !NOT_CONTENT.contains(&key.as_str()) && !all_empty(value))
}

/// TS `hr`: an object whose values are all such objects.
fn all_empty(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|object| object.values().all(all_empty))
}

pub(crate) async fn resolve_policy(inputs: PolicyInputs<'_>, roots: &PolicyRoots) -> PolicyResult {
    let mut result = PolicyResult::default();
    // TS `ym`: an override replaces this machine's own documents and the
    // server's, and reads as a managed file.
    let (remote, mdm, file, hkcu) = if let Some(over) = inputs.managed_settings_override {
        let (taken, ignored, refused) = split_override(over);
        result.override_report = Some((ignored, refused));
        let file = PolicyDoc {
            settings: Some(taken).filter(|taken| !taken.is_empty()),
            failed: false,
        };
        (None, PolicyDoc::default(), file, None)
    } else {
        let remote = inputs
            .server_managed_settings
            .filter(|settings| !settings.is_empty())
            .cloned();
        let reading = cached_mdm(inputs.read_registry_policy, roots).await;
        let mdm = reading.mdm;
        if mdm.failed {
            result.did_not_load.push(if mdm_origin(roots) == "hklm" {
                MachinePolicySource::Registry
            } else {
                MachinePolicySource::Profile
            });
        }
        let file = match &roots.wsl {
            // TS `hO`: inheriting WSL reads the Windows folder when it or
            // HKLM holds policy, else `/etc/claude-code`; an unreadable
            // opt-in reads neither.
            Some(wsl) if reading.wsl_inherits => {
                let windows = read_managed_files(&wsl.windows_dir);
                if reading.fail_closed {
                    PolicyDoc::default()
                } else if windows.settings.is_some() || windows.failed || mdm.settings.is_some() {
                    windows
                } else {
                    let mut linux = read_managed_files(&roots.managed_dir);
                    linux.failed |= windows.failed;
                    linux
                }
            }
            _ => read_managed_files(&roots.managed_dir),
        };
        if file.failed {
            result.did_not_load.push(MachinePolicySource::File);
        }
        (remote, mdm, file, reading.hkcu)
    };

    // First-wins (TS `zo` / `Hi`): server-managed, then MDM, then the file.
    let rank = |settings: &Option<JsonMap>| match settings {
        None => -1,
        Some(settings) if has_content(settings) => 2,
        Some(_) => 0,
    };
    let remote_counts = remote
        .as_ref()
        .is_some_and(|s| has_content(s) && !only_disables_local_mcp(s));
    let remote_rank = match &remote {
        _ if remote_counts => 2,
        Some(settings) if has_content(settings) => 1,
        other => rank(other),
    };
    let (mdm_rank, file_rank) = (rank(&mdm.settings), rank(&file.settings));
    let remote_wins = remote.is_some() && remote_rank >= mdm_rank.max(file_rank);
    let remote_doc = remote.clone();
    let remote_lost = remote.clone().filter(|_| !remote_wins);
    let remote_tier = remote.filter(|_| remote_wins).map(|mut settings| {
        // Server-managed settings cannot turn Remote Control on.
        let machine_sets = |doc: &PolicyDoc| {
            doc.settings
                .as_ref()
                .and_then(|s| s.get("remoteControlAtStartup"))
                .is_some()
        };
        if settings.get("remoteControlAtStartup") == Some(&Value::Bool(true))
            && !machine_sets(&mdm)
            && !machine_sets(&file)
        {
            settings.remove("remoteControlAtStartup");
        }
        settings
    });
    let mdm_lost = mdm.settings.is_some() && mdm_rank < file_rank && remote_tier.is_none();
    // A losing server or MDM document still binds fail-closed.
    let mut losing: Vec<(&'static str, JsonMap)> = Vec::new();
    let mdm_tier = mdm.settings.clone().filter(|_| !mdm_lost);
    // TS `es`: no admin document with policy content shuts the host out.
    let none_shuts_out = !(remote_tier.is_some() && remote_counts)
        && !mdm_tier.as_ref().is_some_and(has_content)
        && !file.settings.as_ref().is_some_and(has_content);
    let mut tiers: Vec<(&'static str, JsonMap)> = Vec::new();
    if let Some(settings) = remote_tier {
        tiers.push(("remote", settings));
    }
    if let Some(settings) = mdm_tier {
        tiers.push((mdm_origin(roots), settings));
    }
    if let Some(settings) = file.settings.clone() {
        tiers.push(("file", settings));
    }
    if let Some(settings) = remote_lost {
        losing.push(("remote", settings));
    }
    if let Some(settings) = mdm.settings.clone().filter(|_| mdm_lost) {
        losing.push((mdm_origin(roots), settings));
    }
    let losing_docs: Vec<JsonMap> = losing.iter().map(|(_, doc)| doc.clone()).collect();
    tiers.extend(losing);
    result.machine_tiers = tiers
        .iter()
        .filter(|(origin, _)| *origin != "remote")
        .map(|(_, settings)| settings.clone())
        .collect();
    // TS `rn`: the mode of the highest document that sets one or wins.
    let mdm_wins = mdm.settings.is_some() && mdm_rank >= file_rank;
    let mode = [
        (remote_doc.as_ref(), remote_wins),
        (mdm.settings.as_ref(), mdm_wins),
        (file.settings.as_ref(), true),
    ]
    .into_iter()
    .find_map(|(doc, wins)| doc.filter(|doc| wins || doc.contains_key("managedSourcesBehavior")))
    .and_then(|doc| doc.get("managedSourcesBehavior"))
    .and_then(Value::as_str);
    let admin = tiers.first().map(|(_, winner)| {
        let mut admin = winner.clone();
        admin.remove("managedSourcesBehavior");
        if mode == Some("merge") && tiers.len() >= 2 {
            let lower: Vec<JsonMap> = tiers[1..].iter().map(|(_, doc)| doc.clone()).collect();
            admin = merge_tiers(admin, winner, &lower);
        } else if !losing_docs.is_empty() {
            bind_losing_tiers(&mut admin, winner, &losing_docs);
        }
        admin
    });

    // The host's `managedSettings` (TS `zk` / `Nl`): only restrictive keys,
    // and only where no admin shuts it out.
    let parent = inputs.managed_settings.filter(|s| !s.is_empty());
    let parent_behavior = admin
        .as_ref()
        .and_then(|admin| admin.get("parentSettingsBehavior"));
    let parent_included = admin.is_none()
        || none_shuts_out
        || parent_behavior == Some(&json!("merge"))
        || (inputs.managed_settings_override.is_some() && parent_behavior.is_none());
    let parent_slice = parent
        .filter(|_| parent_included)
        .map(|parent| restrictive_subset(parent, &admin_locks(admin.as_ref()), Some(parent)))
        .filter(|slice| !slice.is_empty());

    let hkcu = hkcu.filter(|settings| !settings.is_empty());
    // TS `vp`: a host slice of feature switches only lies over HKCU.
    let feature_overlay = admin.is_none()
        && hkcu.is_some()
        && parent_slice.as_ref().is_some_and(|slice| {
            slice.keys().all(|key| {
                OFF_WHEN_TRUE.contains(&key.as_str()) || OFF_WHEN_FALSE.contains(&key.as_str())
            })
        });
    let (parent_slice, overlay) = if feature_overlay {
        (None, parent_slice)
    } else {
        (parent_slice, None)
    };
    let Some(_) = admin.as_ref().or(parent_slice.as_ref()) else {
        if let Some(mut hkcu) = hkcu {
            hkcu.extend(overlay.unwrap_or_default());
            result.settings = Some(hkcu);
            result.origin = Some("hkcu");
        }
        return result;
    };
    let mut composed = JsonMap::new();
    if let Some(slice) = &parent_slice {
        merge(&mut composed, slice);
    }
    if let Some(admin) = &admin {
        merge(&mut composed, admin);
        // A host's restrictive switches hold under an admin's.
        if let Some(slice) = &parent_slice {
            for key in [
                "allowManagedHooksOnly",
                "disableSkillShellExecution",
                "disableWindowsBashCommandSplit",
            ]
            .into_iter()
            .chain(OFF_WHEN_TRUE)
            {
                if slice.get(key) == Some(&Value::Bool(true)) {
                    composed.insert(key.into(), Value::Bool(true));
                }
            }
            for key in OFF_WHEN_FALSE {
                if slice.get(key) == Some(&Value::Bool(false)) {
                    composed.insert(key.into(), Value::Bool(false));
                }
            }
            if slice.get("availableModelsMatch") == Some(&json!("exact")) {
                composed.insert("availableModelsMatch".into(), json!("exact"));
            }
        }
    }
    if tiers
        .iter()
        .any(|(_, tier)| tier.get("forceRemoteSettingsRefresh") == Some(&Value::Bool(true)))
    {
        composed.insert("forceRemoteSettingsRefresh".into(), Value::Bool(true));
    }
    if tiers.first().is_some_and(|(origin, _)| *origin == "remote") {
        // The machine's own sign-in pins apply ahead of the server's.
        if let Some(machine) = result.machine_tiers.first() {
            if let Some(org) = machine.get("forceLoginOrgUUID") {
                composed.insert("forceLoginOrgUUID".into(), org.clone());
            }
            if let Some(method) = machine
                .get("forceLoginMethod")
                .filter(|m| *m == "claudeai" || *m == "console")
            {
                composed.insert("forceLoginMethod".into(), method.clone());
            }
        }
    }
    if !env_flag("CLAUDE_CODE_DISABLE_ADMIN_ENV_UNION") {
        let env = env_union(&tiers.iter().map(|(_, tier)| tier).collect::<Vec<_>>());
        if env.is_empty() {
            composed.remove("env");
        } else {
            composed.insert("env".into(), Value::Object(env));
        }
    }
    if let Some(Value::Object(env)) = composed.get_mut("env") {
        env.retain(|key, _| key.to_uppercase() != "CLAUDE_CODE_DISABLE_ADMIN_ENV_UNION");
        if env.is_empty() {
            composed.remove("env");
        }
    }
    result.origin = Some(match tiers.first() {
        Some((origin, _)) => origin,
        None => "parent",
    });
    result.settings = Some(composed);
    result
}

/// TS `us`: `plist` on macOS, else `hklm` (Windows, and WSL's view of it).
fn mdm_origin(roots: &PolicyRoots) -> &'static str {
    if cfg!(target_os = "macos") && roots.wsl.is_none() {
        "plist"
    } else {
        "hklm"
    }
}

/// TS `TO`: a server document that only sets `disableLocalMcpServers`.
fn only_disables_local_mcp(settings: &JsonMap) -> bool {
    let mut rest = settings.clone();
    rest.remove("disableLocalMcpServers");
    rest.remove("parentSettingsBehavior");
    settings.get("disableLocalMcpServers") == Some(&Value::Bool(true)) && !has_content(&rest)
}

/// TS `ym`: what an override contributes, and the keys it may not set.
fn split_override(over: &JsonMap) -> (JsonMap, Vec<String>, Vec<String>) {
    let plugins: Vec<(&String, &Value)> = over
        .get("enabledPlugins")
        .and_then(Value::as_object)
        .map(|plugins| plugins.iter().collect())
        .unwrap_or_default();
    let disabled: JsonMap = plugins
        .iter()
        .filter(|(_, enabled)| **enabled == Value::Bool(false))
        .map(|(name, enabled)| ((*name).clone(), (*enabled).clone()))
        .collect();
    let refused: Vec<String> = OVERRIDE_REFUSED
        .iter()
        .filter(|key| over.contains_key(**key))
        .map(|key| key.to_string())
        .collect();
    let mut taken: JsonMap = over
        .iter()
        .filter(|(key, _)| !OVERRIDE_IGNORED.contains(&key.as_str()) && !refused.contains(key))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    let all_disabled = !disabled.is_empty() && disabled.len() == plugins.len();
    if !disabled.is_empty() {
        taken.insert("enabledPlugins".into(), Value::Object(disabled));
    }
    let ignored = OVERRIDE_IGNORED
        .iter()
        .filter(|key| over.contains_key(**key) && !(**key == "enabledPlugins" && all_disabled))
        .map(|key| key.to_string())
        .collect();
    (taken, ignored, refused)
}

/// The admin's locks that decide which of a host's keys pass (TS `Us`).
fn admin_locks(admin: Option<&JsonMap>) -> JsonMap {
    let mut locks = JsonMap::new();
    let Some(admin) = admin else {
        return locks;
    };
    for key in ALLOW_LISTS.into_iter().chain([
        "allowManagedPermissionRulesOnly",
        "forceLoginOrgUUID",
        "hooks",
        "enabledPlugins",
    ]) {
        if let Some(value) = admin.get(key) {
            locks.insert(key.into(), value.clone());
        }
    }
    for (section, key) in [
        ("network", "allowManagedDomainsOnly"),
        ("filesystem", "allowManagedReadPathsOnly"),
    ] {
        if path(admin, &["sandbox", section, key]) == Some(&Value::Bool(true)) {
            set_path(&mut locks, &["sandbox", section, key], Value::Bool(true));
        }
    }
    locks
}

pub(crate) fn path<'a>(map: &'a JsonMap, keys: &[&str]) -> Option<&'a Value> {
    let (first, rest) = keys.split_first()?;
    rest.iter()
        .try_fold(map.get(*first)?, |value, key| value.get(*key))
}

pub(crate) fn set_path(map: &mut JsonMap, keys: &[&str], value: Value) {
    let (last, parents) = keys.split_last().expect("non-empty path");
    let mut target = map;
    for key in parents {
        let entry = target
            .entry(key.to_string())
            .or_insert_with(|| Value::Object(JsonMap::new()));
        if !entry.is_object() {
            *entry = Value::Object(JsonMap::new());
        }
        target = entry.as_object_mut().expect("object");
    }
    target.insert(last.to_string(), value);
}

fn is_true(map: &JsonMap, keys: &[&str]) -> bool {
    path(map, keys) == Some(&Value::Bool(true))
}

/// A truthy JS value (TS `if (c.x)`).
fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Number(n)) => n.as_f64().is_some_and(|n| n != 0.0),
        Some(_) => true,
    }
}

/// TS `Nl`: the restrictive subset of `settings` a host may add under the
/// admin `locks`. `raw` is the host's document as sent.
pub(crate) fn restrictive_subset(
    settings: &JsonMap,
    locks: &JsonMap,
    raw: Option<&JsonMap>,
) -> JsonMap {
    let mut out = JsonMap::new();
    let disables_hooks = |doc: Option<&JsonMap>| {
        !matches!(
            doc.and_then(|d| d.get("disableAllHooks")),
            None | Some(Value::Null) | Some(Value::Bool(false))
        ) && doc.and_then(|d| d.get("disableAllHooks")) != Some(&json!("false"))
    };
    if is_true(settings, &["allowManagedHooksOnly"])
        || is_true(settings, &["disableAllHooks"])
        || disables_hooks(raw)
    {
        out.insert("allowManagedHooksOnly".into(), Value::Bool(true));
    }
    if is_true(settings, &["disableSkillShellExecution"]) {
        out.insert("disableSkillShellExecution".into(), Value::Bool(true));
    }
    for key in OFF_WHEN_TRUE {
        if is_true(settings, &[key]) {
            out.insert(key.into(), Value::Bool(true));
        }
    }
    for key in OFF_WHEN_FALSE {
        if settings.get(key) == Some(&Value::Bool(false)) {
            out.insert(key.into(), Value::Bool(false));
        }
    }
    let enables_plugins = locks
        .get("enabledPlugins")
        .and_then(Value::as_object)
        .is_some_and(|plugins| plugins.values().any(|v| *v != Value::Bool(false)));
    if locks.get("hooks").is_none() && !enables_plugins {
        for key in ["allowedHttpHookUrls", "httpHookAllowedEnvVars"] {
            if settings
                .get(key)
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty)
            {
                out.insert(key.into(), json!([]));
            }
        }
    }
    for key in [
        "disableCommandPluginSources",
        "disableSideloadFlags",
        "disableWindowsBashCommandSplit",
        "allowManagedMcpServersOnly",
        "disableClaudeAiConnectors",
        "disableLocalMcpServers",
    ] {
        if is_true(settings, &[key]) {
            out.insert(key.into(), Value::Bool(true));
        }
    }
    if let Some(configs) =
        plugin_policy_options(settings).or_else(|| raw.and_then(plugin_policy_options))
    {
        out.insert("pluginConfigs".into(), configs);
    }
    for key in ["syncClaudeAiSkills", "syncClaudeAiPlugins"] {
        if settings.get(key) == Some(&Value::Bool(false)) {
            out.insert(key.into(), Value::Bool(false));
        }
    }
    for key in ["allowUnattendedServing", "allowWithoutSandbox"] {
        if path(settings, &["remoteTools", key]) == Some(&Value::Bool(false)) {
            set_path(&mut out, &["remoteTools", key], Value::Bool(false));
        }
    }
    if is_true(settings, &["allowManagedPermissionRulesOnly"]) {
        out.insert("allowManagedPermissionRulesOnly".into(), Value::Bool(true));
    }
    if settings.get("disableAutoMode") == Some(&json!("disable")) {
        out.insert("disableAutoMode".into(), json!("disable"));
    }
    if let Some(profile) = path(settings, &["remoteControl", "shareHostProfile"])
        .filter(|p| *p == "off" || *p == "basic")
    {
        set_path(
            &mut out,
            &["remoteControl", "shareHostProfile"],
            profile.clone(),
        );
    }
    if commit_trailers_disabled(settings) {
        set_path(
            &mut out,
            &["attribution", "commitTrailers"],
            Value::Bool(false),
        );
    }
    if path(settings, &["attribution", "sessionUrl"]) == Some(&Value::Bool(false)) {
        set_path(&mut out, &["attribution", "sessionUrl"], Value::Bool(false));
    }
    match settings.get("strictPluginOnlyCustomization") {
        Some(Value::Bool(true)) => {
            out.insert("strictPluginOnlyCustomization".into(), Value::Bool(true));
        }
        Some(list @ Value::Array(items)) if !items.is_empty() => {
            out.insert("strictPluginOnlyCustomization".into(), list.clone());
        }
        _ => {}
    }
    if truthy(settings.get("deniedMcpServers")) {
        out.insert(
            "deniedMcpServers".into(),
            settings["deniedMcpServers"].clone(),
        );
    }
    for key in ["blockedMarketplaces", "deniedModels"] {
        if settings
            .get(key)
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty())
        {
            out.insert(key.into(), settings[key].clone());
        }
    }
    if locks.get("forceLoginOrgUUID").is_none() && truthy(settings.get("forceLoginOrgUUID")) {
        out.insert(
            "forceLoginOrgUUID".into(),
            settings["forceLoginOrgUUID"].clone(),
        );
    }
    for key in ALLOW_LISTS {
        if locks.get(key).is_none() && truthy(settings.get(key)) {
            out.insert(key.into(), settings[key].clone());
        }
    }
    if is_true(settings, &["enforceAvailableModels"]) {
        out.insert("enforceAvailableModels".into(), Value::Bool(true));
    }
    if settings.get("availableModelsMatch") == Some(&json!("exact")) {
        out.insert("availableModelsMatch".into(), json!("exact"));
    }
    if let Some(permissions) = settings.get("permissions").and_then(Value::as_object) {
        let mut kept = JsonMap::new();
        // A `Read(!x)` / `Edit(!x)` rule carves an exception, so it is not a
        // restriction (TS `Lo`).
        let exception = regex::Regex::new(r"^(?:Read|Edit)\((?:\./)?!").expect("regex");
        for key in ["deny", "ask"] {
            if let Some(rules) = permissions.get(key) {
                let rules = match rules {
                    Value::Array(items) => Value::Array(
                        items
                            .iter()
                            .filter(|rule| !rule.as_str().is_some_and(|r| exception.is_match(r)))
                            .cloned()
                            .collect(),
                    ),
                    other => other.clone(),
                };
                kept.insert(key.into(), rules);
            }
        }
        for key in ["disableBypassPermissionsMode", "disableAutoMode"] {
            if permissions.get(key) == Some(&json!("disable")) {
                kept.insert(key.into(), json!("disable"));
            }
        }
        for key in [
            "blockReadsOutsideWorkingDirectories",
            "blockWritesOutsideWorkingDirectories",
            "denyInsteadOfPrompting",
        ] {
            if permissions.get(key) == Some(&Value::Bool(true)) {
                kept.insert(key.into(), Value::Bool(true));
            }
        }
        if !is_true(locks, &["allowManagedPermissionRulesOnly"]) {
            if let Some(allow) = permissions.get("allow").filter(|v| truthy(Some(v))) {
                if !is_true(locks, &["sandbox", "network", "allowManagedDomainsOnly"]) {
                    kept.insert("allow".into(), allow.clone());
                }
            }
            if let Some(dirs) = permissions
                .get("additionalDirectories")
                .filter(|v| truthy(Some(v)))
            {
                kept.insert("additionalDirectories".into(), dirs.clone());
            }
        }
        if !kept.is_empty() {
            out.insert("permissions".into(), Value::Object(kept));
        }
    }
    if let Some(sandbox) = settings.get("sandbox").and_then(Value::as_object) {
        let mut kept = JsonMap::new();
        if let Some(network) = sandbox.get("network").and_then(Value::as_object) {
            let mut net = pick(network, &["deniedDomains"]);
            if !is_true(locks, &["sandbox", "network", "allowManagedDomainsOnly"])
                && truthy(network.get("allowedDomains"))
            {
                net.insert("allowedDomains".into(), network["allowedDomains"].clone());
            }
            if !net.is_empty() {
                kept.insert("network".into(), Value::Object(net));
            }
        }
        if let Some(fs) = sandbox.get("filesystem").and_then(Value::as_object) {
            let mut files = pick(fs, &["denyRead", "denyWrite"]);
            if !is_true(
                locks,
                &["sandbox", "filesystem", "allowManagedReadPathsOnly"],
            ) && truthy(fs.get("allowRead"))
            {
                files.insert("allowRead".into(), fs["allowRead"].clone());
            }
            if !files.is_empty() {
                kept.insert("filesystem".into(), Value::Object(files));
            }
        }
        if let Some(credentials) = sandbox.get("credentials").and_then(Value::as_object) {
            let creds = restrictive_credentials(credentials);
            if !creds.is_empty() {
                kept.insert("credentials".into(), Value::Object(creds));
            }
        }
        merge(&mut kept, &restrictive_sandbox_values(settings));
        if !kept.is_empty() {
            out.insert("sandbox".into(), Value::Object(kept));
        }
    }
    out
}

fn pick(map: &JsonMap, keys: &[&str]) -> JsonMap {
    keys.iter()
        .filter_map(|key| Some((key.to_string(), map.get(*key)?.clone())))
        .collect()
}

/// TS `Oy(...) === "disabled"`.
fn commit_trailers_disabled(settings: &JsonMap) -> bool {
    let attribution = settings.get("attribution").and_then(Value::as_object);
    if let Some(Value::Bool(enabled)) = attribution.and_then(|a| a.get("commitTrailers")) {
        return !enabled;
    }
    if let Some(a) = attribution.filter(|a| a.contains_key("commit") || a.contains_key("pr")) {
        return a.get("commit") == Some(&json!(""));
    }
    settings.get("includeCoAuthoredBy") == Some(&Value::Bool(false))
}

/// TS `fo`: the policy options of the built-in security plugin.
fn plugin_policy_options(settings: &JsonMap) -> Option<Value> {
    const PLUGIN: &str = "cc-plugin-sec-default@builtin";
    let scalar = |v: &Value| match v {
        Value::Bool(false) => false,
        Value::String(_) | Value::Number(_) | Value::Bool(_) => true,
        Value::Array(items) => items.iter().all(Value::is_string),
        _ => false,
    };
    let mut found = JsonMap::new();
    for plugin in ["sec-default@builtin", PLUGIN] {
        if let Some(options) =
            path(settings, &["pluginConfigs", plugin, "options"]).and_then(Value::as_object)
        {
            for (key, value) in options {
                if *value == Value::Bool(false) || scalar(value) {
                    found.insert(key.clone(), value.clone());
                }
            }
        }
    }
    let kept: JsonMap = ["allowManagedModsOnly", "forceHotReloadPrompt"]
        .iter()
        .filter_map(|key| {
            Some((
                key.to_string(),
                found.get(*key).filter(|v| scalar(v))?.clone(),
            ))
        })
        .collect();
    (!kept.is_empty()).then(|| json!({ PLUGIN: { "options": kept } }))
}

/// The deny-only part of `sandbox.credentials` (from TS `Nl`).
fn restrictive_credentials(credentials: &JsonMap) -> JsonMap {
    let mut out = JsonMap::new();
    let files: Vec<Value> = credentials
        .get("files")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|file| {
            let path = file.get("path").cloned().unwrap_or(Value::Null);
            if file.get("mode") == Some(&json!("deny")) {
                json!({"path": path, "mode": "deny"})
            } else {
                json!({"path": path, "mode": "mask", "injectHosts": []})
            }
        })
        .collect();
    if !files.is_empty() {
        out.insert("files".into(), Value::Array(files));
    }
    let env_vars: Vec<Value> = credentials
        .get("envVars")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|var| var.get("mode") == Some(&json!("deny")))
        .map(|var| json!({"name": var.get("name").cloned().unwrap_or(Value::Null), "mode": "deny"}))
        .collect();
    if !env_vars.is_empty() {
        out.insert("envVars".into(), Value::Array(env_vars));
    }
    if let Some(sigv4) = credentials.get("sigv4").filter(|v| truthy(Some(v))) {
        let denied: JsonMap = ["streaming", "presigned", "sigv4a"]
            .iter()
            .filter(|key| sigv4.get(**key) == Some(&json!("deny")))
            .map(|key| (key.to_string(), json!("deny")))
            .collect();
        out.insert("sigv4".into(), Value::Object(denied));
    }
    // TS `AO`: each AWS variable a pair names gets a suppressor slot.
    let mut names: Vec<&str> = Vec::new();
    for pair in credentials
        .get("awsPairs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        for key in ["accessKeyIdVar", "secretAccessKeyVar", "sessionTokenVar"] {
            if let Some(name) = pair.get(key).and_then(Value::as_str) {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
    }
    let pairs: Vec<Value> = names
        .into_iter()
        .filter(|name| ["AWS_ACCESS_KEY_ID", "AWS_SECRET_ACCESS_KEY", "AWS_SESSION_TOKEN"].contains(name))
        .enumerate()
        .map(|(i, name)| {
            json!({"accessKeyIdVar": name, "secretAccessKeyVar": format!("_PARENT_PAIR_SUPPRESSOR_{}_", i + 1)})
        })
        .collect();
    if !pairs.is_empty() {
        out.insert("awsPairs".into(), Value::Array(pairs));
    }
    out
}

/// TS `Mt`: each restrictive setting and its restrictive values, the
/// strictest first. A boolean lock is restrictive at one value.
fn restrictive_keys() -> Vec<(Vec<&'static str>, Vec<Value>)> {
    let on: &[&str] = &[
        "allowManagedPermissionRulesOnly",
        "allowManagedHooksOnly",
        "allowManagedMcpServersOnly",
        "enforceAvailableModels",
        "disableAllHooks",
        "disableClaudeAiConnectors",
        "disableLocalMcpServers",
        "disableCommandPluginSources",
        "disableSideloadFlags",
        "disableSkillShellExecution",
        "disableWindowsBashCommandSplit",
        "disableRemoteControl",
        "disableAgentView",
        "disableWorkflows",
        "disableArtifact",
        "disableBundledSkills",
        "fastModePerSessionOptIn",
        "isolatePeerMachines",
        "strictPluginOnlyCustomization",
        "permissions.blockReadsOutsideWorkingDirectories",
        "permissions.blockWritesOutsideWorkingDirectories",
        "permissions.denyInsteadOfPrompting",
        "autoMode.classifyAllShell",
        "sandbox.enabled",
        "sandbox.failIfUnavailable",
        "sandbox.allowManagedExcludedCommandsOnly",
        "sandbox.network.allowManagedDomainsOnly",
        "sandbox.network.strictAllowlist",
        "sandbox.filesystem.allowManagedReadPathsOnly",
        "isolation.required",
    ];
    let off: &[&str] = &[
        "enableArtifact",
        "enableWorkflows",
        "syncClaudeAiSkills",
        "syncClaudeAiPlugins",
        "useAutoModeDuringPlan",
        "skipDangerousModePermissionPrompt",
        "skipAutoPermissionPrompt",
        "enableAllProjectMcpServers",
        "channelsEnabled",
        "skipWebFetchPreflight",
        "permissions.webFetchAllowRulesSkipAsk",
        "skipWorkflowUsageWarning",
        "autoUploadSessions",
        "fileCheckpointingEnabled",
        "remoteControlAtStartup",
        "remoteTools.allowUnattendedServing",
        "remoteTools.allowWithoutSandbox",
        "autoContinueAtUsageLimit",
        "responseComparisonEnabled",
        "attribution.sessionUrl",
        "sandbox.autoAllowBashIfSandboxed",
        "sandbox.allowUnsandboxedCommands",
        "sandbox.enableWeakerNestedSandbox",
        "sandbox.enableWeakerNetworkIsolation",
        "sandbox.allowAppleEvents",
        "sandbox.allowNestedUserNamespaces",
        "sandbox.allowNewRepositories",
        "sandbox.network.allowAllUnixSockets",
        "sandbox.network.allowLocalBinding",
        "sandbox.filesystem.disabled",
        "sandbox.credentials.allowPlaintextInject",
        "isolation.persistHome",
    ];
    let named: &[(&str, &[&str])] = &[
        ("disableAutoMode", &["disable"]),
        ("disableDeepLinkRegistration", &["disable"]),
        ("permissions.disableBypassPermissionsMode", &["disable"]),
        ("permissions.disableAutoMode", &["disable"]),
        ("worktree.bgIsolation", &["worktree"]),
        ("remoteMessageReceipts", &["off", "on"]),
        ("crossSessionInbound", &["refuse", "hold"]),
        ("remoteControl.shareHostProfile", &["off", "basic"]),
        ("modelProposedGoals", &["disabled", "alwaysAsk"]),
        ("maxEffortLevel", &["low", "medium", "high", "xhigh", "max"]),
        ("feedbackDrafts", &["off"]),
        ("availableModelsMatch", &["exact"]),
        ("askUserQuestionTimeout", &["never"]),
        ("dialogExpiry", &["never"]),
        ("sandbox.windows.backend", &["sandboxuser"]),
        ("sandbox.credentials.preset", &["standard"]),
        ("sandbox.credentials.sigv4.streaming", &["deny"]),
        ("sandbox.credentials.sigv4.presigned", &["deny"]),
        ("sandbox.credentials.sigv4.sigv4a", &["deny"]),
    ];
    let split = |key: &'static str| key.split('.').collect::<Vec<_>>();
    on.iter()
        .map(|key| (split(key), vec![Value::Bool(true)]))
        .chain(off.iter().map(|key| (split(key), vec![Value::Bool(false)])))
        .chain(
            named
                .iter()
                .map(|(key, values)| (split(key), values.iter().map(|v| json!(v)).collect())),
        )
        .collect()
}

/// TS `fL`: sandbox keys already at a restrictive value.
fn restrictive_sandbox_values(settings: &JsonMap) -> JsonMap {
    let mut out = JsonMap::new();
    for (keys, values) in restrictive_keys() {
        if keys[0] != "sandbox" {
            continue;
        }
        if let Some(value) = path(settings, &keys).filter(|v| values.contains(v)) {
            set_path(&mut out, &keys, value.clone());
        }
    }
    out.get("sandbox")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

/// Keys a lower tier never contributes under `managedSourcesBehavior`
/// (TS `yR`): credential and sign-in helpers, `env`, the picker and the
/// composition keys.
const TOP_TIER_ONLY: [&str; 22] = [
    "apiKeyHelper",
    "awsAuthRefresh",
    "awsCredentialExport",
    "gcpAuthRefresh",
    "customHeadersHelper",
    "otelHeadersHelper",
    "proxyAuthHelper",
    "forceLoginOrgUUID",
    "forceLoginMethod",
    "forceLoginGatewayUrl",
    "gatewayInternalNetworks",
    "inferenceIdpOidc",
    "allowNestedModelAccessUnderForceLogin",
    "parentSettingsBehavior",
    "env",
    "modelPicker",
    "policyHelper",
    "policyHelpers",
    "managedSourcesBehavior",
    "wslInheritsWindowsSettings",
    "modelCatalogUrl",
    "modelCatalogPublicKey",
];
/// Nested keys a lower tier never contributes (TS `Wk`).
const TOP_TIER_ONLY_PATHS: [&[&str]; 3] = [
    &["permissions", "defaultMode"],
    &["modelPicker", "replaceBuiltInOptions"],
    &["sandbox", "network", "tlsTerminate", "onlyWhereNeeded"],
];
/// Lists a higher tier replaces whole when merging tiers (TS `QO`, `nv`).
const REPLACED_LISTS: [&str; 7] = [
    "allowedMcpServers",
    "availableModels",
    "strictKnownMarketplaces",
    "allowedChannelPlugins",
    "allowedProviders",
    "awsPairs",
    "ripgrep",
];

/// TS `ea`'s view of a lower tier: a sandbox block scoped to other
/// platforms is dropped (one scoped to this one loses the scope).
fn scope_sandbox(mut doc: JsonMap) -> JsonMap {
    let platform = if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(windows) {
        "windows"
    } else {
        "linux"
    };
    if let Some(platforms) = path(&doc, &["sandbox", "enabledPlatforms"]).cloned() {
        let here = platforms
            .as_array()
            .is_some_and(|list| list.contains(&json!(platform)));
        match doc.get_mut("sandbox").and_then(Value::as_object_mut) {
            Some(sandbox) if here => {
                sandbox.remove("enabledPlatforms");
            }
            _ => {
                doc.remove("sandbox");
            }
        }
    }
    doc
}

/// TS `ea` under `managedSourcesBehavior: "merge"`: every admin tier
/// merges, lowest first, the top one last; lower tiers give no
/// [`TOP_TIER_ONLY`] key and only restrictive values of restrictive keys.
fn merge_tiers(top: JsonMap, winner: &JsonMap, lower: &[JsonMap]) -> JsonMap {
    let lower: Vec<JsonMap> = lower
        .iter()
        .map(|doc| {
            let mut doc: JsonMap = doc
                .iter()
                .filter(|(key, _)| !TOP_TIER_ONLY.contains(&key.as_str()))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            for keys in TOP_TIER_ONLY_PATHS {
                remove_path(&mut doc, keys);
            }
            scope_sandbox(doc)
        })
        .collect();
    let mut merged = JsonMap::new();
    for doc in lower.iter().rev() {
        merge_admin(&mut merged, doc);
    }
    merge_admin(&mut merged, &top);
    bind_tiers(&mut merged, winner, &lower);
    // TS `ev`: `modelOverrides` comes whole from the highest tier that sets
    // it, unless a higher tier sets `availableModels`.
    let docs: Vec<&JsonMap> = std::iter::once(winner).chain(lower.iter()).collect();
    let models = docs.iter().position(|d| d.contains_key("availableModels"));
    let overrides = docs.iter().position(|d| d.contains_key("modelOverrides"));
    match overrides.filter(|o| models.is_none_or(|m| o <= &m)) {
        Some(index) => {
            merged.insert(
                "modelOverrides".into(),
                docs[index]["modelOverrides"].clone(),
            );
        }
        None => {
            merged.remove("modelOverrides");
        }
    }
    merged
}

/// lodash `mergeWith` with TS `mp`: [`REPLACED_LISTS`] are replaced, other
/// lists put the newer items first without repeated scalars
/// (`fallbackModel` is replaced), then as [`merge`].
fn merge_admin(target: &mut JsonMap, source: &JsonMap) {
    for (key, value) in source {
        let replaced = REPLACED_LISTS.contains(&key.as_str());
        match (target.get_mut(key), value) {
            (Some(Value::Array(old)), Value::Array(new)) if !replaced && key != "fallbackModel" => {
                // shortcut: `awsPairs` is replaced, not re-paired as TS `VO`
                // does; port that when a caller merges credential pairs.
                let mut items = new.clone();
                for item in old.iter() {
                    if item.is_object() || item.is_array() || !items.contains(item) {
                        items.push(item.clone());
                    }
                }
                *old = items;
            }
            (Some(Value::Object(old)), Value::Object(new)) if !replaced && key != "modelPicker" => {
                if key == "extraKnownMarketplaces" || key == "managedMcpServers" {
                    old.extend(new.clone());
                } else {
                    merge_admin(old, new);
                }
            }
            _ => {
                target.insert(key.clone(), value.clone());
            }
        }
    }
}

fn remove_path(map: &mut JsonMap, keys: &[&str]) {
    let (last, parents) = keys.split_last().expect("non-empty path");
    let mut target = map;
    for key in parents {
        match target.get_mut(*key).and_then(Value::as_object_mut) {
            Some(next) => target = next,
            None => return,
        }
    }
    target.remove(*last);
}

/// TS `Hi` / `lO` under first-wins: a server-managed or MDM document that
/// lost to a lower source still binds with the strictest value any of them
/// sets for each restrictive key.
fn bind_losing_tiers(admin: &mut JsonMap, winner: &JsonMap, losing: &[JsonMap]) {
    let losing: Vec<JsonMap> = losing.iter().cloned().map(scope_sandbox).collect();
    bind_tiers(admin, winner, &losing);
}

/// TS `LO`: each restrictive key takes the strictest value any tier sets;
/// one no tier sets restrictively keeps only the top tier's value.
fn bind_tiers(admin: &mut JsonMap, winner: &JsonMap, losing: &[JsonMap]) {
    let docs: Vec<&JsonMap> = std::iter::once(winner).chain(losing.iter()).collect();
    for (keys, values) in restrictive_keys() {
        let strictest = docs
            .iter()
            .filter_map(|doc| {
                let value = path(doc, &keys)?;
                values.iter().position(|v| v == value)
            })
            .min();
        if let Some(index) = strictest {
            set_path(admin, &keys, values[index].clone());
        } else if path(winner, &keys).is_none() {
            remove_path(admin, &keys);
        }
    }
    if admin.get("strictPluginOnlyCustomization") != Some(&Value::Bool(true)) {
        let mut union: Vec<Value> = Vec::new();
        for doc in &docs {
            for item in doc
                .get("strictPluginOnlyCustomization")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if !union.contains(item) {
                    union.push(item.clone());
                }
            }
        }
        if !union.is_empty() {
            admin.insert("strictPluginOnlyCustomization".into(), Value::Array(union));
        } else if !winner.contains_key("strictPluginOnlyCustomization") {
            admin.remove("strictPluginOnlyCustomization");
        }
    }
}

/// TS `ev`: the admin tiers' `env`, per key (case-insensitive) from the
/// highest tier that sets it. Provider-selection keys come from the
/// highest tier that sets any; a tier with `otelHeadersHelper` gives no
/// OTLP keys below the first; a credential helper's base-URL keys stay
/// with its tier.
fn env_union(tiers: &[&JsonMap]) -> JsonMap {
    const OTEL_FAMILY: [&str; 11] = [
        "OTEL_LOG_RAW_API_BODIES",
        "OTEL_LOG_SYSTEM_PROMPTS",
        "OTEL_LOG_USER_PROMPTS",
        "OTEL_LOG_ASSISTANT_RESPONSES",
        "OTEL_LOG_TOOL_CONTENT",
        "OTEL_LOG_TOOL_DETAILS",
        "OTEL_LOG_MANAGED_SETTINGS",
        "OTEL_LOGS_EXPORTER",
        "ENABLE_BETA_TRACING_DETAILED",
        "BETA_TRACING_ENDPOINT",
        "ANT_OTEL_LOGS_EXPORTER",
    ];
    let telemetry = |key: &str| {
        key.starts_with("OTEL_EXPORTER_OTLP_")
            || key.starts_with("ANT_OTEL_EXPORTER_OTLP_")
            || OTEL_FAMILY.contains(&key)
    };
    let helper_keys = |tier: &JsonMap| -> Vec<&'static str> {
        let aws: &[&str] = &[
            "CLAUDE_CODE_USE_BEDROCK",
            "CLAUDE_CODE_USE_ANTHROPIC_AWS",
            "CLAUDE_CODE_USE_MANTLE",
            "ANTHROPIC_BEDROCK_BASE_URL",
            "ANTHROPIC_AWS_BASE_URL",
            "ANTHROPIC_BEDROCK_MANTLE_BASE_URL",
        ];
        let mut keys = Vec::new();
        for (helper, guarded) in [
            (
                "apiKeyHelper",
                &[
                    "ANTHROPIC_BASE_URL",
                    "_CLAUDE_CODE_ASSUME_FIRST_PARTY_BASE_URL",
                ][..],
            ),
            ("awsAuthRefresh", aws),
            ("awsCredentialExport", aws),
            (
                "gcpAuthRefresh",
                &[
                    "CLAUDE_CODE_USE_VERTEX",
                    "CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD",
                    "ANTHROPIC_VERTEX_BASE_URL",
                    "ANTHROPIC_GOOGLE_CLOUD_BASE_URL",
                ][..],
            ),
        ] {
            if tier
                .get(helper)
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty())
            {
                keys.extend_from_slice(guarded);
            }
        }
        keys
    };
    let mut seen: std::collections::HashMap<String, Value> = Default::default();
    let mut out = JsonMap::new();
    let mut telemetry_owned = false;
    for (index, tier) in tiers.iter().enumerate() {
        let mut own: Vec<String> = Vec::new();
        let otel_helper = tier
            .get("otelHeadersHelper")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty());
        let mut owns = otel_helper;
        let guarded = helper_keys(tier);
        let Some(env) = tier.get("env").and_then(Value::as_object) else {
            if owns {
                telemetry_owned = true;
            }
            continue;
        };
        for (key, value) in env {
            let upper = key.to_uppercase();
            let text = value.as_str().unwrap_or_default();
            if [
                "CLAUDE_CONFIG_DIR",
                "CLAUDE_SECURESTORAGE_CONFIG_DIR",
                "ANTHROPIC_CONFIG_DIR",
            ]
            .contains(&upper.as_str())
                && text.trim().is_empty()
            {
                continue;
            }
            let family = telemetry(&upper);
            if family && (text.trim().is_empty() || telemetry_owned || (index > 0 && otel_helper)) {
                continue;
            }
            if let Some(first) = seen.get(&upper) {
                if own.contains(&upper) {
                    out.insert(key.clone(), value.clone());
                } else if !out.contains_key(key) {
                    out.insert(key.clone(), first.clone());
                }
                continue;
            }
            if index > 0 && guarded.contains(&upper.as_str()) {
                continue;
            }
            out.insert(key.clone(), value.clone());
            own.push(upper.clone());
            seen.insert(upper, value.clone());
            if family {
                owns = true;
            }
        }
        if owns {
            telemetry_owned = true;
        }
    }
    out
}

/// `managed-settings.json`, then each `managed-settings.d/*.json` drop-in
/// (no dotfiles) in name order, merged (TS `Mi`).
pub(crate) fn read_managed_files(dir: &Path) -> PolicyDoc {
    let mut doc = PolicyDoc::default();
    let mut merged = JsonMap::new();
    let mut found = false;
    let mut take = |read: FileRead, doc: &mut PolicyDoc| match read {
        FileRead::Absent => {}
        FileRead::Failed => doc.failed = true,
        FileRead::Loaded(settings) => {
            found = true;
            merge(&mut merged, &settings);
        }
    };
    take(
        read_settings_file(&dir.join("managed-settings.json")),
        &mut doc,
    );
    let drop_in_dir = dir.join("managed-settings.d");
    match std::fs::read_dir(&drop_in_dir) {
        Ok(entries) => {
            let mut names: Vec<String> = entries
                .flatten()
                .filter(|entry| {
                    entry
                        .file_type()
                        .is_ok_and(|kind| kind.is_file() || kind.is_symlink())
                })
                .filter_map(|entry| entry.file_name().into_string().ok())
                .filter(|name| name.ends_with(".json") && !name.starts_with('.'))
                .collect();
            names.sort();
            for name in names {
                take(read_settings_file(&drop_in_dir.join(name)), &mut doc);
            }
        }
        Err(err) if is_missing(&err) => {}
        Err(_) => doc.failed = true,
    }
    doc.settings = Some(merged).filter(|merged| found && has_any_key(merged));
    doc
}

fn has_any_key(settings: &JsonMap) -> bool {
    // TS `ks`: some key other than the composition keys.
    settings
        .keys()
        .any(|key| !NOT_CONTENT.contains(&key.as_str()))
}

/// TS `Wa` / `Gl` on macOS: the first managed preference plist that holds
/// policy, converted with `plutil`.
async fn read_plists(plists: &[PathBuf]) -> PolicyDoc {
    let mut doc = PolicyDoc::default();
    for plist in plists {
        match std::fs::metadata(plist) {
            Err(err) if is_missing(&err) => continue,
            Err(_) => {
                doc.failed = true;
                continue;
            }
            Ok(_) => {}
        }
        let Some(stdout) = run(
            "/usr/bin/plutil",
            &["-convert", "json", "-o", "-", "--"],
            plist,
        )
        .await
        else {
            doc.failed = true;
            continue;
        };
        // The first plist that converts ends the walk, policy or not.
        match parse_policy_document(&stdout, true) {
            Some(settings) => {
                doc.settings = Some(settings).filter(has_any_key);
                return doc;
            }
            None => doc.failed = true,
        }
    }
    doc
}

async fn run(program: &str, args: &[&str], file: &Path) -> Option<String> {
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        tokio::process::Command::new(program)
            .args(args)
            .arg(file)
            .kill_on_drop(true)
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    if !output.status.success() || output.stdout.len() > 2 * 1024 * 1024 {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

/// TS `Ki`: a policy document's text. A plist may carry the whole policy as
/// JSON text in its `Settings` key, under its other keys.
pub(crate) fn parse_policy_document(text: &str, is_plist: bool) -> Option<JsonMap> {
    let text = text.trim_start_matches('\u{feff}');
    if text.trim().is_empty() {
        return Some(JsonMap::new());
    }
    let Value::Object(mut map) = serde_json::from_str(text).ok()? else {
        return None;
    };
    if is_plist {
        let inner = match map.remove("Settings") {
            Some(Value::String(s)) => serde_json::from_str(&s).ok(),
            Some(other) => Some(other),
            None => None,
        };
        match inner {
            Some(Value::Object(mut inner)) => {
                inner.extend(map);
                map = inner;
            }
            Some(other) => {
                map.insert("Settings".into(), other);
            }
            None => {}
        }
    }
    Some(map)
}

/// What the Windows registry policy read gave.
#[derive(Debug, Default)]
struct RegistryRead {
    machine: Option<JsonMap>,
    machine_failed: bool,
    user: Option<JsonMap>,
    /// A `reg.exe` query got no answer (TS: not `answered`).
    unanswered: bool,
    /// Both `reg.exe` queries exited with code 1 (TS `PR`).
    both_absent: bool,
}

/// One MDM read (TS `sd`'s `mdm` and `hkcu`, with the read outcomes).
#[derive(Debug, Default, Clone)]
pub(crate) struct MdmReading {
    pub mdm: PolicyDoc,
    pub hkcu: Option<JsonMap>,
    pub unanswered: bool,
    pub both_absent: bool,
    /// WSL inherits the Windows policy (TS `wslInherits`).
    pub wsl_inherits: bool,
    /// WSL's opt-in could not be read: no managed file applies.
    pub fail_closed: bool,
}

async fn read_mdm(read: Option<&ReadRegistryPolicy>, roots: &PolicyRoots) -> MdmReading {
    if let Some(wsl) = &roots.wsl {
        return read_wsl(wsl, &roots.managed_dir).await;
    }
    let plists = &roots.plists;
    let registry = read_registry(read).await;
    let mdm = if registry.machine.is_some() || registry.machine_failed {
        PolicyDoc {
            settings: registry.machine.clone(),
            failed: registry.machine_failed,
        }
    } else {
        let doc = read_plists(plists).await;
        // shortcut: a plist that `plutil` rejects counts as unanswered (TS
        // tells a parse failure from no answer); upgrade if the retry
        // timing of a broken profile matters.
        return MdmReading {
            unanswered: doc.failed,
            mdm: doc,
            hkcu: registry.user,
            ..Default::default()
        };
    };
    MdmReading {
        mdm,
        hkcu: registry.user,
        unanswered: registry.unanswered,
        both_absent: registry.both_absent,
        ..Default::default()
    }
}

/// TS `ou`: a document's `wslInheritsWindowsSettings` opt-in.
#[derive(Debug, Clone, Copy, PartialEq)]
enum WslFlag {
    Armed,
    Disarmed,
    Unreadable,
}

fn wsl_flag(settings: &JsonMap) -> WslFlag {
    match settings.get("wslInheritsWindowsSettings") {
        None | Some(Value::Null) => WslFlag::Disarmed,
        Some(Value::Bool(true)) => WslFlag::Armed,
        Some(Value::Bool(false)) => WslFlag::Disarmed,
        // TS `Mr`: a boolean written as a string reads as one.
        Some(Value::String(text)) => match text.trim().to_lowercase().as_str() {
            "true" => WslFlag::Armed,
            "false" => WslFlag::Disarmed,
            _ => WslFlag::Unreadable,
        },
        Some(_) => WslFlag::Unreadable,
    }
}

/// TS `gM`: the opt-in of the Windows folder's managed files, the first
/// armed one winning; `failed` when one is there but did not load.
fn windows_folder_flag(dir: &Path) -> (WslFlag, bool) {
    let mut flag = WslFlag::Disarmed;
    let mut failed = false;
    let mut files = vec![dir.join("managed-settings.json")];
    let drop_ins = dir.join("managed-settings.d");
    match std::fs::read_dir(&drop_ins) {
        Ok(entries) => {
            let mut names: Vec<String> = entries
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|k| k.is_file() || k.is_symlink()))
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|name| name.ends_with(".json") && !name.starts_with('.'))
                .collect();
            names.sort();
            files.extend(names.into_iter().map(|name| drop_ins.join(name)));
        }
        Err(err) if is_missing(&err) => {}
        Err(_) => failed = true,
    }
    for (index, file) in files.iter().enumerate() {
        match read_settings_file(file) {
            FileRead::Absent => {}
            FileRead::Failed => failed = true,
            FileRead::Loaded(settings) => match wsl_flag(&settings) {
                WslFlag::Armed => return (WslFlag::Armed, failed),
                WslFlag::Unreadable if index == 0 || flag == WslFlag::Disarmed => {
                    flag = WslFlag::Unreadable;
                }
                _ => {}
            },
        }
    }
    (flag, failed)
}

/// TS `sd` under WSL: the Windows HKLM policy applies only while an
/// administrator source (HKLM or the Windows folder's managed files) opts
/// in with `wslInheritsWindowsSettings`; HKCU then applies only when it
/// opts in too and no managed file holds policy.
async fn read_wsl(wsl: &WslRoots, linux_dir: &Path) -> MdmReading {
    let reg = wsl.reg_exe.to_string_lossy().into_owned();
    let (hklm, hkcu) = tokio::join!(reg_query(&reg, "HKLM"), reg_query(&reg, "HKCU"));
    let mut reading = MdmReading {
        unanswered: hklm.is_err() || hkcu.is_err(),
        ..Default::default()
    };
    let text = |answer: &Result<Option<String>, ()>| {
        answer
            .as_ref()
            .ok()
            .and_then(|stdout| stdout.as_deref())
            .and_then(reg_query_value)
    };
    let mut machine = None;
    let mut flag = WslFlag::Disarmed;
    if hklm.is_err() {
        reading.mdm.failed = true;
    } else if let Some(text) = text(&hklm) {
        match parse_policy_document(&text, false) {
            Some(settings) => {
                flag = wsl_flag(&settings);
                machine = Some(settings).filter(has_any_key);
            }
            None => reading.mdm.failed = true,
        }
    }
    if flag != WslFlag::Armed {
        let (folder, folder_failed) = windows_folder_flag(&wsl.windows_dir);
        if folder == WslFlag::Armed || flag == WslFlag::Disarmed {
            flag = folder;
        }
        if flag == WslFlag::Disarmed {
            reading.mdm.failed |= folder_failed;
        }
    }
    reading.wsl_inherits = flag != WslFlag::Disarmed;
    if !reading.wsl_inherits {
        return reading;
    }
    if machine.is_some() {
        reading.mdm.settings = machine;
        return reading;
    }
    if flag == WslFlag::Unreadable {
        reading.fail_closed = true;
        return reading;
    }
    // TS `fM`: a managed file with policy (or that fails) shuts HKCU out.
    let holds = |dir: &Path| {
        let doc = read_managed_files(dir);
        doc.settings.is_some() || doc.failed
    };
    if holds(&wsl.windows_dir) || holds(linux_dir) {
        return reading;
    }
    if let Some(mut settings) = text(&hkcu).and_then(|text| parse_policy_document(&text, false)) {
        if settings.get("wslInheritsWindowsSettings") == Some(&Value::Bool(true)) {
            strip_user_registry_document(&mut settings);
            reading.hkcu = Some(settings);
        }
    }
    reading
}

/// `reg query <hive>\SOFTWARE\Policies\ClaudeCode /v Settings`: the output,
/// `None` when the value is absent (exit code 1), `Err` with no answer.
async fn reg_query(reg: &str, hive: &str) -> Result<Option<String>, ()> {
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        tokio::process::Command::new(reg)
            .args([
                "query",
                &format!("{hive}\\SOFTWARE\\Policies\\ClaudeCode"),
                "/v",
                "Settings",
            ])
            .kill_on_drop(true)
            .output(),
    )
    .await;
    match output {
        Ok(Ok(out)) if out.status.success() => {
            Ok(Some(String::from_utf8_lossy(&out.stdout).into_owned()))
        }
        // Exit code 1: no such key or value.
        Ok(Ok(out)) if out.status.code() == Some(1) => Ok(None),
        _ => Err(()),
    }
}

/// The process-wide MDM reading (TS `wR` / `LR`), per set of plist paths.
struct MdmCache {
    plists: Vec<PathBuf>,
    reading: MdmReading,
    /// `None` makes the next call re-read (a test seam).
    read_at: Option<std::time::Instant>,
    unanswered_in_a_row: u32,
    last_both_absent: bool,
    loss_seen: bool,
}

static MDM_CACHE: tokio::sync::Mutex<Vec<MdmCache>> = tokio::sync::Mutex::const_new(Vec::new());

/// TS `LR`: the first call reads; later calls re-read once the last read
/// is 30 minutes old (6 hours on native Windows while `reg.exe` found
/// neither value twice running), at once after one unanswered read and
/// every minute after up to four, and 30 seconds after a re-read that found
/// all policy gone, which is taken only once a second read agrees. A
/// re-read that fails while a reading is held leaves it as it was. From the
/// second unanswered read in a row on, the call keeps the reading in force
/// (TS re-reads in the background).
pub(crate) async fn cached_mdm(
    read: Option<&ReadRegistryPolicy>,
    roots: &PolicyRoots,
) -> MdmReading {
    use std::time::Duration;
    let plists = cache_key(roots);
    let mut cache = MDM_CACHE.lock().await;
    let Some(entry) = cache.iter_mut().find(|entry| entry.plists == plists) else {
        let reading = read_mdm(read, roots).await;
        cache.push(MdmCache {
            plists,
            unanswered_in_a_row: u32::from(reading.unanswered),
            last_both_absent: reading.both_absent,
            reading: reading.clone(),
            read_at: Some(std::time::Instant::now()),
            loss_seen: false,
        });
        return reading;
    };
    let in_a_row = entry.unanswered_in_a_row;
    let retrying = (1..=4).contains(&in_a_row);
    let due = if entry.loss_seen {
        Duration::from_secs(30)
    } else if !retrying {
        let quiet = entry.last_both_absent && entry.reading.both_absent;
        Duration::from_secs(if quiet { 6 * 3600 } else { 1800 })
    } else if in_a_row == 1 {
        Duration::ZERO
    } else {
        Duration::from_secs(60)
    };
    if entry.read_at.is_some_and(|at| at.elapsed() < due) {
        return entry.reading.clone();
    }
    let before = entry.reading.clone();
    let fresh = read_mdm(read, roots).await;
    entry.last_both_absent = fresh.both_absent;
    let held = |r: &MdmReading| r.mdm.settings.is_some() || r.hkcu.is_some();
    // TS `eM`: take a read that answered and loaded, or any read while
    // nothing is held.
    let takeable =
        (!fresh.unanswered && !fresh.mdm.failed) || (!held(&before) && !before.mdm.failed);
    // TS `nM`: all policy gone.
    let loss = held(&before) && !held(&fresh) && !fresh.mdm.failed;
    let loss_seen = std::mem::take(&mut entry.loss_seen);
    entry.read_at = Some(std::time::Instant::now());
    if takeable && (!loss || loss_seen) {
        entry.unanswered_in_a_row = if fresh.unanswered { in_a_row + 1 } else { 0 };
        entry.reading = fresh;
    } else if takeable && !retrying {
        entry.loss_seen = true;
    } else {
        entry.unanswered_in_a_row += 1;
    }
    if in_a_row <= 1 {
        entry.reading.clone()
    } else {
        before
    }
}

/// The cache key: every place the MDM reading comes from.
fn cache_key(roots: &PolicyRoots) -> Vec<PathBuf> {
    let mut key = roots.plists.clone();
    if let Some(wsl) = &roots.wsl {
        key.extend([wsl.reg_exe.clone(), wsl.windows_dir.clone()]);
    }
    key
}

/// Test seam: make the next call re-read the MDM for `roots`.
#[cfg(test)]
pub(crate) async fn expire_mdm_cache(roots: &PolicyRoots) {
    let key = cache_key(roots);
    for entry in MDM_CACHE.lock().await.iter_mut() {
        if entry.plists == key {
            entry.read_at = None;
        }
    }
}

#[allow(unused_variables)]
async fn read_registry(read: Option<&ReadRegistryPolicy>) -> RegistryRead {
    #[cfg(windows)]
    {
        windows_registry(read).await
    }
    #[cfg(not(windows))]
    {
        RegistryRead::default()
    }
}

/// Turn the two `Settings` texts into the HKLM tier and the per-user
/// (HKCU) document, which loses the keys only an admin may set.
#[cfg_attr(not(windows), allow(dead_code))]
fn registry_documents(hklm: Option<&str>, hkcu: Option<&str>) -> RegistryRead {
    let mut read = RegistryRead::default();
    if let Some(text) = hklm {
        match parse_policy_document(text, false) {
            Some(settings) => read.machine = Some(settings).filter(has_any_key),
            None => read.machine_failed = true,
        }
    }
    if read.machine.is_none() {
        if let Some(mut settings) = hkcu.and_then(|text| parse_policy_document(text, false)) {
            strip_user_registry_document(&mut settings);
            read.user = Some(settings);
        }
    }
    read
}

/// The per-user (HKCU) document loses the keys only an admin may set.
fn strip_user_registry_document(settings: &mut JsonMap) {
    for key in ADMIN_ONLY
        .iter()
        .chain(["prependPlugins", "appendPlugins"].iter())
    {
        settings.remove(*key);
    }
    if let Some(Value::Object(plugins)) = settings.get_mut("enabledPlugins") {
        plugins
            .retain(|name, enabled| !name.ends_with("@builtin") && *enabled == Value::Bool(false));
        if plugins.is_empty() {
            settings.remove("enabledPlugins");
        }
    }
    settings.remove("wslInheritsWindowsSettings");
    settings.remove("managedSourcesBehavior");
}

/// TS `$l`: the `Settings` value's text in `reg query` output.
fn reg_query_value(stdout: &str) -> Option<String> {
    let re = regex::Regex::new(r"(?im)^[ \t]+Settings[ \t]+REG_(?:EXPAND_)?SZ[ \t]+([\s\S]*)")
        .expect("regex");
    let value = re.captures(stdout)?.get(1)?.as_str().trim_end().to_string();
    (!value.is_empty()).then_some(value)
}

#[cfg(windows)]
async fn windows_registry(read: Option<&ReadRegistryPolicy>) -> RegistryRead {
    let given = read.and_then(|read| (read.0)()).filter(|policy| {
        [&policy.hklm, &policy.hkcu]
            .iter()
            .all(|value| value.as_deref().is_none_or(|text| !text.is_empty()))
    });
    if let Some(policy) = given {
        return registry_documents(policy.hklm.as_deref(), policy.hkcu.as_deref());
    }
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    let reg = format!("{root}\\System32\\reg.exe");
    let (hklm, hkcu) = tokio::join!(reg_query(&reg, "HKLM"), reg_query(&reg, "HKCU"));
    let text = |answer: &Result<Option<String>, ()>| {
        answer
            .as_ref()
            .ok()
            .and_then(|stdout| stdout.as_deref())
            .and_then(reg_query_value)
    };
    let mut read = registry_documents(text(&hklm).as_deref(), text(&hkcu).as_deref());
    if hklm.is_err() {
        read.machine_failed = true;
    }
    read.unanswered = hklm.is_err() || hkcu.is_err();
    read.both_absent = matches!((&hklm, &hkcu), (Ok(None), Ok(None)));
    read
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(value: Value) -> JsonMap {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn host_managed_settings_keep_only_restrictive_keys() {
        let parent = map(json!({
            "model": "opus",
            "env": {"A": "1"},
            "cleanupPeriodDays": 3,
            "disableAllHooks": true,
            "permissions": {"deny": ["Bash", "Read(!x)"], "allow": ["Edit"], "defaultMode": "plan"},
            "sandbox": {"enabled": true, "network": {"deniedDomains": ["a.com"], "allowedDomains": ["b.com"]}}
        }));
        let open = restrictive_subset(&parent, &JsonMap::new(), Some(&parent));
        assert_eq!(
            Value::Object(open),
            json!({
                "allowManagedHooksOnly": true,
                "permissions": {"deny": ["Bash"], "allow": ["Edit"]},
                "sandbox": {"network": {"deniedDomains": ["a.com"], "allowedDomains": ["b.com"]}, "enabled": true}
            })
        );
        let locked = restrictive_subset(
            &parent,
            &map(json!({"allowManagedPermissionRulesOnly": true,
                "sandbox": {"network": {"allowManagedDomainsOnly": true}}})),
            Some(&parent),
        );
        assert_eq!(locked["permissions"], json!({"deny": ["Bash"]}));
        assert_eq!(
            locked["sandbox"]["network"],
            json!({"deniedDomains": ["a.com"]})
        );
    }

    #[test]
    fn override_drops_ignored_and_refused_keys() {
        let (taken, ignored, refused) = split_override(&map(json!({
            "model": "x",
            "cleanupPeriodDays": 1,
            "policyHelper": {"path": "/x"},
            "enabledPlugins": {"a@m": false, "b@m": true}
        })));
        assert_eq!(
            Value::Object(taken),
            json!({"model": "x", "enabledPlugins": {"a@m": false}})
        );
        assert_eq!(ignored, ["cleanupPeriodDays", "enabledPlugins"]);
        assert_eq!(refused, ["policyHelper"]);
        let (_, ignored, _) = split_override(&map(json!({"enabledPlugins": {"a@m": false}})));
        assert!(ignored.is_empty());
    }

    #[test]
    fn env_union_takes_each_key_from_the_highest_tier() {
        let high = map(json!({"env": {"A": "high", "OTEL_EXPORTER_OTLP_ENDPOINT": "h"}}));
        let low = map(json!({"env": {"a": "low", "B": "low", "OTEL_EXPORTER_OTLP_HEADERS": "l"}}));
        let env = env_union(&[&high, &low]);
        assert_eq!(
            Value::Object(env),
            json!({"A": "high", "OTEL_EXPORTER_OTLP_ENDPOINT": "h", "a": "high", "B": "low"})
        );
    }

    #[test]
    fn registry_text_and_per_user_documents() {
        let stdout = "\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\Policies\\ClaudeCode\r\n    Settings    REG_SZ    {\"model\":\"x\"}\r\n\r\n";
        assert_eq!(
            reg_query_value(stdout).as_deref(),
            Some("{\"model\":\"x\"}")
        );
        let read = registry_documents(
            None,
            Some(r#"{"model":"y","isolation":{},"enabledPlugins":{"a@m":true,"b@m":false}}"#),
        );
        assert_eq!(
            read.user.map(Value::Object),
            Some(json!({"model": "y", "enabledPlugins": {"b@m": false}}))
        );
        let read = registry_documents(Some("not json"), None);
        assert!(read.machine_failed && read.machine.is_none());
    }

    #[test]
    fn plist_settings_key_holds_the_policy() {
        let doc =
            parse_policy_document(r#"{"Settings":"{\"model\":\"a\"}","env":{"X":"1"}}"#, true)
                .unwrap();
        assert_eq!(Value::Object(doc), json!({"model": "a", "env": {"X": "1"}}));
    }
}
