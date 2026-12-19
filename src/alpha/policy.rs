//! The policy (managed) tier of `resolveSettings`: a port of the CLI's
//! first-wins composition as the TS SDK runs it on a host (`gq` → `Bl` /
//! `zo` in the 0.3.350 bundle).

use super::managed::parse_managed_document;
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
/// Allow-lists a held file's content gives up to the tier that wins (TS
/// `Dp`).
const HELD_LISTS: [&str; 8] = [
    "allowedMcpServers",
    "availableModels",
    "strictKnownMarketplaces",
    "allowedChannelPlugins",
    "allowedProviders",
    "allowedMarketplaces",
    "allowedHttpHookUrls",
    "httpHookAllowedEnvVars",
];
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
#[non_exhaustive]
pub struct RegistryPolicy {
    pub hklm: Option<String>,
    pub hkcu: Option<String>,
}

/// TS `readRegistryPolicy`: called on native Windows in place of `reg.exe`.
/// Return `None` where either value cannot be told; `reg.exe` then runs.
#[derive(Clone)]
#[non_exhaustive]
pub struct ReadRegistryPolicy(pub Arc<dyn Fn() -> Option<RegistryPolicy> + Send + Sync>);

impl ReadRegistryPolicy {
    pub fn new(f: impl Fn() -> Option<RegistryPolicy> + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }
}

impl std::fmt::Debug for ReadRegistryPolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ReadRegistryPolicy(..)")
    }
}

/// A machine policy source that may be present but did not load (an item
/// of TS `machinePolicy.didNotLoad`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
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
    let cowork = asks_organization(std::env::var("CLAUDE_CODE_ENTRYPOINT").ok().as_deref());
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
    /// Only held managed files carry policy content (TS `onlyHeldContent`).
    pub held_only: bool,
    /// The allow-lists only held files set (TS `heldAllowLists`).
    pub held_lists: Vec<&'static str>,
    /// Its only content is substitutes for unreadable locks (TS
    /// `onlySubstitutes`): it binds, but ranks as a document without policy.
    pub only_substitutes: bool,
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
    let entrypoint = std::env::var("CLAUDE_CODE_ENTRYPOINT").ok();
    let held: Held<'_> = asks_organization(entrypoint.as_deref()).then_some(&could_change);
    resolve_policy_with(inputs, roots, held).await
}

/// [`resolve_policy`] with the cloud session's held-file check given.
async fn resolve_policy_with(
    inputs: PolicyInputs<'_>,
    roots: &PolicyRoots,
    held: Held<'_>,
) -> PolicyResult {
    let mut result = PolicyResult::default();
    // TS `Ys`: every managed document is read with the policy-tolerant
    // schema; one that is empty afterwards is none.
    let tolerant = |settings: JsonMap, label: &str| {
        let parsed = parse_managed_document(settings, label);
        PolicyDoc {
            settings: Some(parsed.settings).filter(|s| !s.is_empty()),
            only_substitutes: parsed.only_substitutes,
            ..PolicyDoc::default()
        }
    };
    // TS `ym`: an override replaces this machine's own documents and the
    // server's, and reads as a managed file.
    let (remote, mdm, file, hkcu) = if let Some(over) = inputs.managed_settings_override {
        let (taken, ignored, refused) = split_override(over);
        result.override_report = Some((ignored, refused));
        let file = tolerant(taken, "Claude Desktop's managed settings for this session");
        (PolicyDoc::default(), PolicyDoc::default(), file, None)
    } else {
        let remote = inputs
            .server_managed_settings
            .filter(|settings| !settings.is_empty())
            .map(|settings| tolerant(settings.clone(), "remote managed settings"))
            .unwrap_or_default();
        let reading = cached_mdm(inputs.read_registry_policy, roots).await;
        // TS `sd`: a document is named by the plist or registry key it came
        // from.
        let mdm = match reading.mdm.settings {
            Some(settings) => PolicyDoc {
                failed: reading.mdm.failed,
                ..tolerant(settings, reading.plist.unwrap_or(HKLM_LABEL))
            },
            None => reading.mdm,
        };
        if mdm.failed {
            result.did_not_load.push(if mdm_origin(roots) == "hklm" {
                MachinePolicySource::Registry
            } else {
                MachinePolicySource::Profile
            });
        }
        // TS `hO`. Its cloud condition (`UO`: WSL, and the kernel says so)
        // is `roots.wsl`: `zr` trusts only `/proc/version` in a cloud session.
        // The registry is never held there: `HO` exempts WSL's `reg.exe`, so
        // `sd` gives no `heldDocuments`.
        let file = match &roots.wsl {
            // Inheriting WSL reads the Windows folder when it or the MDM
            // reading holds policy or did not load (an unreadable opt-in
            // counts as policy), else `/etc/claude-code`. A Windows-folder
            // file is never held (TS `HO`).
            Some(wsl) if reading.wsl_inherits => {
                let windows = read_managed_files(&wsl.windows_dir, None);
                if reading.fail_closed
                    || windows.settings.is_some()
                    || windows.failed
                    || mdm.settings.is_some()
                    || mdm.failed
                {
                    windows
                } else {
                    let mut linux = read_managed_files(&roots.managed_dir, held);
                    linux.failed |= windows.failed;
                    linux
                }
            }
            // Not inheriting, an MDM reading that did not load reads no
            // managed file (TS `Zi(null, …)`).
            Some(_) if mdm.failed => PolicyDoc::default(),
            _ => read_managed_files(&roots.managed_dir, held),
        };
        if file.failed {
            result.did_not_load.push(MachinePolicySource::File);
        }
        let hkcu = reading
            .hkcu
            .and_then(|settings| tolerant(settings, HKCU_LABEL).settings);
        (remote, mdm, file, hkcu)
    };
    let remote_only_substitutes = remote.only_substitutes;
    let remote = remote.settings;

    // First-wins (TS `zo` / `Hi`): server-managed, then MDM, then the file.
    // TS `cp` with `sa`: a document of substitutes only does not count.
    let rank = |doc: &PolicyDoc| match &doc.settings {
        None => -1,
        Some(settings) if has_content(settings) && !doc.only_substitutes => 2,
        Some(settings) if has_content(settings) => 1,
        Some(_) => 0,
    };
    let remote_counts = remote
        .as_ref()
        .is_some_and(|s| has_content(s) && !remote_only_substitutes && !only_disables_local_mcp(s));
    let remote_rank = match &remote {
        _ if remote_counts => 2,
        Some(settings) if has_content(settings) => 1,
        Some(_) => 0,
        None => -1,
    };
    // TS `Gn`: a file of held content only ranks as one without policy.
    let file_rank = if file.held_only { 0 } else { rank(&file) };
    let mdm_rank = rank(&mdm);
    let remote_wins = remote.is_some() && remote_rank >= mdm_rank.max(file_rank);
    let remote_doc = remote.clone();
    let remote_lost = remote.clone().filter(|_| !remote_wins);
    let remote_tier = remote.filter(|_| remote_wins).map(|mut settings| {
        // Server-managed settings cannot turn Remote Control on, unless the
        // MDM document, else the managed file, turns it on too (TS `wn`).
        fn machine_sets(doc: &PolicyDoc) -> Option<&Value> {
            doc.settings
                .as_ref()
                .and_then(|s| s.get("remoteControlAtStartup"))
                .filter(|v| !v.is_null())
        }
        if settings.get("remoteControlAtStartup") == Some(&Value::Bool(true))
            && machine_sets(&mdm).or(machine_sets(&file)) != Some(&Value::Bool(true))
        {
            settings.remove("remoteControlAtStartup");
        }
        settings
    });
    let mdm_lost = mdm.settings.is_some() && mdm_rank < file_rank && remote_tier.is_none();
    // A losing server or MDM document still binds fail-closed.
    let mut losing: Vec<(&'static str, JsonMap)> = Vec::new();
    let mdm_tier = mdm.settings.clone().filter(|_| !mdm_lost);
    // TS `Jo` / `Es`: no admin document with policy content shuts the host
    // out; held content only does not.
    let above_file_open = !(remote_tier.is_some() && remote_counts)
        && !(mdm_tier.as_ref().is_some_and(has_content) && !mdm.only_substitutes);
    let file_counts = file.settings.as_ref().is_some_and(has_content) && !file.only_substitutes;
    let none_shuts_out = above_file_open && (!file_counts || file.held_only);
    // TS `kt`: the host takes the held file's place.
    let parent = inputs
        .managed_settings
        .filter(|s| !s.is_empty())
        .and_then(|s| tolerant(s.clone(), "parent managed settings").settings);
    let parent = parent.as_ref();
    let host_in_held_place = none_shuts_out && file_counts && file.held_only;
    let mut tiers: Vec<(&'static str, JsonMap)> = Vec::new();
    if let Some(settings) = remote_tier {
        tiers.push(("remote", settings));
    }
    if let Some(settings) = mdm_tier {
        tiers.push((mdm_origin(roots), settings));
    }
    if let Some(mut settings) = file.settings.clone() {
        if let Some(parent) = parent.filter(|_| host_in_held_place) {
            settings.retain(|key, _| {
                !(ALLOW_LISTS.contains(&key.as_str()) && parent.contains_key(key))
            });
        }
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
    let on = |doc: &JsonMap| doc.get("allowManagedMcpServersOnly") == Some(&Value::Bool(true));
    // TS `Bp`: whether the MCP allow-list binds beside `slot`.
    let mcp_only = |slot: Option<&JsonMap>| {
        slot.is_some_and(on)
            || tiers.iter().any(|(_, tier)| on(tier))
            || (parent.is_some_and(on)
                && slot.and_then(|s| s.get("allowManagedMcpServersOnly"))
                    != Some(&Value::Bool(false)))
    };
    let merged = mode == Some("merge") && tiers.len() >= 2;
    // TS `$p`: an allow-list a held file sets yields to a tier above it.
    let held_yields = |key: &str, slot: Option<&JsonMap>| {
        let elsewhere = || {
            tiers
                .iter()
                .any(|(origin, tier)| *origin != "file" && tier.contains_key(key))
        };
        if merged {
            return elsewhere();
        }
        tiers
            .first()
            .is_some_and(|(origin, top)| *origin != "file" && top.contains_key(key))
            || (key == "allowedMcpServers" && elsewhere() && mcp_only(slot))
    };
    let admin = tiers.first().map(|(_, winner)| {
        let mut admin = winner.clone();
        admin.remove("managedSourcesBehavior");
        if merged {
            let lower: Vec<JsonMap> = tiers[1..].iter().map(|(_, doc)| doc.clone()).collect();
            admin = merge_tiers(admin, winner, &lower);
        } else if !losing_docs.is_empty() {
            // TS `dd` binds every lower tier, not only the losing ones; the
            // rest is at most an MDM document without policy content, which
            // holds no restrictive value, so the result is the same.
            bind_losing_tiers(&mut admin, winner, &losing_docs);
        }
        // TS `dd`: under first-wins, held content below a server or MDM
        // document that does not shut it out still binds.
        let held_file = tiers[1..].iter().find(|(origin, _)| *origin == "file");
        if let Some((_, held)) = held_file.filter(|_| file.held_only && above_file_open && !merged)
        {
            let held: JsonMap = held
                .iter()
                .filter(|(key, _)| {
                    !(HELD_LISTS.contains(&key.as_str()) && held_yields(key, Some(&admin)))
                })
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            admin = merge_tiers(admin.clone(), &admin, &[held]);
        }
        admin
    });

    // The host's `managedSettings` (TS `zk` / `Nl`): only restrictive keys,
    // and only where no admin shuts it out.
    let parent_behavior = admin
        .as_ref()
        .and_then(|admin| admin.get("parentSettingsBehavior"));
    let parent_included = admin.is_none()
        || none_shuts_out
        || parent_behavior == Some(&json!("merge"))
        || (inputs.managed_settings_override.is_some() && parent_behavior.is_none());
    let mut locks = admin_locks(admin.as_ref(), &tiers, mcp_only(admin.as_ref()));
    // TS `Wp` (`heldInTheHostsPlace`): an allow-list only a held file sets
    // gives way to the host's.
    let held_in_hosts_place: Vec<&str> = match (parent, &file.settings) {
        (Some(parent), Some(file_settings)) if parent_included && !host_in_held_place => {
            ALLOW_LISTS
                .into_iter()
                .filter(|key| {
                    parent.contains_key(*key)
                        && file.held_lists.contains(key)
                        && locks.get(*key) == file_settings.get(*key)
                        && !held_yields(key, admin.as_ref())
                })
                .collect()
        }
        _ => Vec::new(),
    };
    for key in &held_in_hosts_place {
        locks.remove(*key);
    }
    let admin = admin.map(|mut admin| {
        admin.retain(|key, _| !held_in_hosts_place.contains(&key.as_str()));
        admin
    });
    let parent_slice = parent
        .filter(|_| parent_included)
        .map(|parent| {
            if !host_in_held_place {
                return restrictive_subset(parent, &locks, Some(parent));
            }
            // In the held file's place, under every lock (TS `wO`, `jl`).
            let mut locks = locks.clone();
            let mut taken = parent.clone();
            for (switch, list) in [
                ("allowManagedMcpServersOnly", "allowedMcpServers"),
                ("enforceAvailableModels", "availableModels"),
            ] {
                if !parent.contains_key(list) && !locks.contains_key(list) {
                    taken.remove(switch);
                }
            }
            locks.insert("allowManagedPermissionRulesOnly".into(), Value::Bool(true));
            for keys in [
                ["sandbox", "network", "allowManagedDomainsOnly"],
                ["sandbox", "filesystem", "allowManagedReadPathsOnly"],
            ] {
                set_path(&mut locks, &keys, Value::Bool(true));
            }
            restrictive_subset(&taken, &locks, Some(parent))
        })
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

/// The locks that decide which of a host's keys pass (TS `ni`): the
/// composed admin's lists and pins, and a lock switch any admin tier turns
/// on. Under `mcp_only` (TS `Bp`) the MCP allow-list falls back to the
/// first tier that sets one (TS `tp`).
fn admin_locks(admin: Option<&JsonMap>, tiers: &[(&str, JsonMap)], mcp_only: bool) -> JsonMap {
    let mut locks = JsonMap::new();
    if tiers
        .iter()
        .any(|(_, tier)| is_true(tier, &["allowManagedPermissionRulesOnly"]))
    {
        locks.insert("allowManagedPermissionRulesOnly".into(), Value::Bool(true));
    }
    for (section, key) in [
        ("network", "allowManagedDomainsOnly"),
        ("filesystem", "allowManagedReadPathsOnly"),
    ] {
        if tiers
            .iter()
            .any(|(_, tier)| is_true(tier, &["sandbox", section, key]))
        {
            set_path(&mut locks, &["sandbox", section, key], Value::Bool(true));
        }
    }
    let Some(admin) = admin else {
        return locks;
    };
    for key in ALLOW_LISTS
        .into_iter()
        .chain(["forceLoginOrgUUID", "hooks", "enabledPlugins"])
    {
        if let Some(value) = admin.get(key) {
            locks.insert(key.into(), value.clone());
        }
    }
    if mcp_only && !admin.contains_key("allowedMcpServers") {
        if let Some(list) = tiers
            .iter()
            .find_map(|(_, tier)| tier.get("allowedMcpServers"))
        {
            locks.insert("allowedMcpServers".into(), list.clone());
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
    let pairs = credentials
        .get("awsPairs")
        .and_then(Value::as_array)
        .map(|pairs| suppressor_pairs(pair_names(pairs)))
        .unwrap_or_default();
    if !pairs.is_empty() {
        out.insert("awsPairs".into(), Value::Array(pairs));
    }
    out
}

/// The AWS credential variables (TS `wr`).
const AWS_NAMES: [&str; 3] = [
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
];

/// TS `IO` over a pair list: each variable a pair names, once, in order.
fn pair_names(pairs: &[Value]) -> Vec<&str> {
    let mut names: Vec<&str> = Vec::new();
    for pair in pairs {
        for slot in ["accessKeyIdVar", "secretAccessKeyVar", "sessionTokenVar"] {
            if let Some(name) = pair.get(slot).and_then(Value::as_str) {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
    }
    names
}

/// A pair that keeps each AWS name in `names` from being paired implicitly
/// (TS `VO` / `AO`).
fn suppressor_pairs<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<Value> {
    names
        .into_iter()
        .filter(|name| AWS_NAMES.contains(name))
        .enumerate()
        .map(|(i, name)| {
            json!({"accessKeyIdVar": name, "secretAccessKeyVar": format!("_PARENT_PAIR_SUPPRESSOR_{}_", i + 1)})
        })
        .collect()
}

/// TS `Ro` (0.3.352): each restrictive setting and its restrictive values,
/// the strictest first. A boolean lock is restrictive at one value.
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
        ("sandbox.default", &["deny"]),
        ("sandbox.network.default", &["deny"]),
        ("sandbox.network.appliesTo", &["everything"]),
        ("sandbox.filesystem.default", &["deny"]),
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
            // TS `eR`: the newer pairs, then a suppressor for each AWS name
            // only the older pairs fill (`VO`).
            (Some(Value::Array(old)), Value::Array(new)) if key == "awsPairs" => {
                let taken = pair_names(new);
                let mut items = new.clone();
                items.extend(suppressor_pairs(
                    pair_names(old)
                        .into_iter()
                        .filter(|name| !taken.contains(name)),
                ));
                *old = items;
            }
            (Some(Value::Array(old)), Value::Array(new)) if !replaced && key != "fallbackModel" => {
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
/// (no dotfiles) in name order; `true` when the drop-in folder is there
/// but cannot be listed.
fn managed_files(dir: &Path) -> (Vec<PathBuf>, bool) {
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
            (files, false)
        }
        Err(err) if is_missing(&err) => (files, false),
        Err(_) => (files, true),
    }
}

/// Decides whether a managed file (the managed folder, the file) is held
/// (TS `isHeld`); `None` outside a cloud session.
pub(crate) type Held<'a> = Option<&'a dyn Fn(&Path, &Path) -> bool>;

/// The managed files, merged (TS `Zi`). In a cloud session (TS `Jl` with
/// `asksOrganization`), a file `held` names gives only its restrictive part
/// (TS `ky`), which binds beside the other files' settings.
pub(crate) fn read_managed_files(dir: &Path, held: Held<'_>) -> PolicyDoc {
    let (files, failed) = managed_files(dir);
    let mut doc = PolicyDoc {
        failed,
        ..PolicyDoc::default()
    };
    let (mut own, mut held_merged, mut composition) =
        (JsonMap::new(), JsonMap::new(), JsonMap::new());
    // TS `pk`: whether a file authored content, and whether the merged
    // `permissions.defaultMode` is a substitute (TS `floors`).
    let (mut own_authored, mut held_authored, mut floor) = (false, false, false);
    for file in files {
        let settings = match read_settings_file(&file) {
            FileRead::Absent => continue,
            FileRead::Failed => {
                doc.failed = true;
                continue;
            }
            FileRead::Loaded(settings) => settings,
        };
        let parsed = parse_managed_document(settings, &file.to_string_lossy());
        if held.is_some_and(|held| held(dir, &file)) {
            let part = held_part(&parsed.settings);
            held_authored |= has_content(&part) && !parsed.only_substitutes;
            merge(&mut held_merged, &part);
            continue;
        }
        let mut settings = parsed.settings;
        let mode = path(&settings, &["permissions", "defaultMode"]).is_some();
        if mode && parsed.default_mode_substituted && !floor {
            // A substitute does not displace an inert mode an earlier file set.
            if path(&own, &["permissions", "defaultMode"])
                .and_then(Value::as_str)
                .is_some_and(|m| ["default", "dontAsk", "plan"].contains(&m))
            {
                if let Some(Value::Object(p)) = settings.get_mut("permissions") {
                    p.remove("defaultMode");
                }
            } else {
                floor = true;
            }
        } else if mode {
            floor = parsed.default_mode_substituted;
        }
        own_authored |= has_content(&settings) && !parsed.only_substitutes;
        composition.extend(pick(&settings, &NOT_CONTENT));
        merge(&mut own, &settings);
    }
    let own = Some(own).filter(has_any_key);
    if !has_any_key(&held_merged) {
        doc.only_substitutes = own
            .as_ref()
            .is_some_and(|own| !own_authored && has_content(own));
        doc.settings = own;
        return doc;
    }
    let own = own.unwrap_or_default();
    // TS `onlyHeldContent` / `heldOnly`.
    doc.held_only = !has_content(&own);
    doc.only_substitutes = if own.is_empty() {
        !held_authored && has_content(&held_merged)
    } else {
        !own_authored && has_content(&own)
    };
    doc.held_lists = HELD_LISTS
        .into_iter()
        .filter(|key| held_merged.contains_key(*key) && !own.contains_key(*key))
        .collect();
    let mut settings = if own.is_empty() {
        held_merged
    } else {
        let mut top = own.clone();
        top.remove("managedSourcesBehavior");
        let mut merged = merge_tiers(top, &own, &[held_merged]);
        merged.remove("parentSettingsBehavior");
        merged
    };
    settings.extend(pick(&own, &["parentSettingsBehavior"]));
    settings.extend(composition);
    doc.settings = Some(settings);
    doc
}

/// TS `tf`, `asksOrganization` in an SDK host: a cloud cowork session takes
/// its managed settings from its organization.
fn asks_organization(entrypoint: Option<&str>) -> bool {
    entrypoint.is_some_and(|entry| COWORK_ENTRYPOINTS.contains(&entry))
}

/// TS `Xl`: whether this account could change the managed document `file`
/// read from the managed folder `dir`. Root always can. Otherwise it is
/// held when the mode bits of the file or its folder let this account write
/// (`xu`), when a link on the way to it cannot be resolved (`ah`), when
/// `access(2)` does not refuse a write (`up`), or when a folder from `/` to
/// it, links followed, is not closed to this account (`uh`).
#[cfg(unix)]
fn could_change(dir: &Path, file: &Path) -> bool {
    // SAFETY: neither call takes arguments or can fail.
    let (euid, uid) = unsafe { (libc::geteuid(), libc::getuid()) };
    if euid == 0 || uid == 0 {
        return true;
    }
    let ids = Ids::current(euid, uid);
    let names: Vec<&std::ffi::OsStr> = file
        .strip_prefix(dir)
        .map(|rest| rest.iter().collect())
        .unwrap_or_default();
    let link = link_of(dir, &names);
    let owner = std::fs::metadata(file).ok().map(|m| Owner::of(&m));
    // TS `yO`: the folder's owner counts only when the walk found it no link.
    let folder = names
        .first()
        .filter(|_| names.len() > 1)
        .map_or_else(|| dir.to_path_buf(), |sub| dir.join(sub));
    let folder_owner = std::fs::symlink_metadata(dir)
        .ok()
        .filter(|m| !m.file_type().is_symlink())
        .and_then(|_| std::fs::symlink_metadata(&folder).ok())
        .filter(|m| !m.file_type().is_symlink())
        .map(|m| Owner::of(&m));
    let folder = if link.is_none() { folder_owner } else { owner };
    if ids.can_write(owner, folder) != Some(false) || link == Some(Link::Unverified) {
        return true;
    }
    if writable_now(file) != Answer::No {
        return true;
    }
    walk_could_change(file, &ids)
}

/// TS `Xl` on Windows: never held.
#[cfg(not(unix))]
fn could_change(_: &Path, _: &Path) -> bool {
    false
}

/// The owner and mode bits of a path (TS `{uid, gid, mode}`).
#[cfg(unix)]
#[derive(Clone, Copy)]
struct Owner {
    uid: u32,
    gid: u32,
    mode: u32,
}

#[cfg(unix)]
impl Owner {
    fn of(meta: &std::fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;
        Self {
            uid: meta.uid(),
            gid: meta.gid(),
            mode: meta.mode(),
        }
    }
}

/// TS `ch`: the user ids to try and this process's groups.
#[cfg(unix)]
struct Ids {
    uids: Vec<u32>,
    groups: Vec<u32>,
}

#[cfg(unix)]
impl Ids {
    fn current(euid: u32, uid: u32) -> Self {
        // SAFETY: a zero-length call only asks for the count; the second
        // call writes at most `groups.len()` ids into the buffer.
        let mut groups = unsafe {
            let count = libc::getgroups(0, std::ptr::null_mut()).max(0);
            let mut groups = vec![0; count as usize];
            let written = libc::getgroups(count, groups.as_mut_ptr());
            groups.truncate(written.max(0) as usize);
            groups
        };
        // SAFETY: neither call takes arguments or can fail.
        groups.extend(unsafe { [libc::getegid(), libc::getgid()] });
        Self {
            uids: if uid == euid {
                vec![euid]
            } else {
                vec![euid, uid]
            },
            groups,
        }
    }

    /// TS `xu`: the first user id whose answer (TS `mo`) is not "no";
    /// `None` is "cannot tell".
    fn can_write(&self, file: Option<Owner>, folder: Option<Owner>) -> Option<bool> {
        let owners: Vec<Owner> = [file, folder].into_iter().flatten().collect();
        for &uid in &self.uids {
            if uid == 0 {
                return Some(true);
            }
            let answer = owners.iter().any(|o| {
                o.uid == uid
                    || o.mode & 0o002 != 0
                    || (o.mode & 0o020 != 0 && self.groups.contains(&o.gid))
            });
            if answer {
                return Some(true);
            }
            if owners.len() < 2 {
                return None;
            }
        }
        Some(false)
    }
}

/// TS `Mu` / `dh`: what `access(2)` says about a write.
#[cfg(unix)]
#[derive(PartialEq)]
enum Answer {
    Yes,
    No,
    Unknown,
}

#[cfg(unix)]
fn writable_now(path: &Path) -> Answer {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return Answer::Unknown;
    };
    // SAFETY: `path` is a NUL-terminated string that outlives the call.
    if unsafe { libc::access(path.as_ptr(), libc::W_OK) } == 0 {
        return Answer::Yes;
    }
    match std::io::Error::last_os_error().raw_os_error() {
        Some(libc::EACCES | libc::EPERM | libc::EROFS) => Answer::No,
        _ => Answer::Unknown,
    }
}

/// TS `ah`'s verdict on a link on the way to a managed document, as `Xl`
/// reads it: none, one it could resolve, or one it could not.
#[cfg(unix)]
#[derive(PartialEq)]
enum Link {
    Resolved,
    Unverified,
}

/// TS `ah`: whether the folder or a name on the way from it to the document
/// is a link, and, when a name is, where the document and the folder really
/// live (TS `wu`, in `netpath`).
#[cfg(unix)]
fn link_of(dir: &Path, names: &[&std::ffi::OsStr]) -> Option<Link> {
    use super::netpath::{join, place, Place};
    let is_link = |path: &Path| std::fs::symlink_metadata(path).map(|m| m.file_type().is_symlink());
    if is_link(dir).ok()? {
        return Some(Link::Resolved);
    }
    let mut path = dir.to_path_buf();
    let mut found = false;
    for name in names {
        path.push(name);
        if is_link(&path).ok()? {
            found = true;
            break;
        }
    }
    if !found {
        return None;
    }
    let folder = dir.to_string_lossy();
    let mut file = vec![folder.as_ref()];
    let names: Vec<_> = names.iter().map(|n| n.to_string_lossy()).collect();
    file.extend(names.iter().map(AsRef::as_ref));
    let (file, folder) = (place(&join(&file)), place(&folder));
    if file == Place::Gone || folder == Place::Gone {
        return None;
    }
    Some(
        if matches!(folder, Place::Unverified | Place::Network(_)) || file == Place::Unverified {
            Link::Unverified
        } else {
            Link::Resolved
        },
    )
}

/// TS `uh`: walk from `/` to the document, links followed (at most 40
/// times), and tell whether a folder on the way is not closed to this
/// account: its mode bits or `access(2)` let it write, a link climbs out
/// with `..` after a name, or (macOS) a name sits on a device other than the
/// first one met and `/`'s. Any failure counts as held.
#[cfg(unix)]
fn walk_could_change(file: &Path, ids: &Ids) -> bool {
    use std::collections::HashMap;
    use std::os::unix::fs::MetadataExt;
    // TS `ke`: a folder closed to this account maps to its device; `None`
    // is a folder that is not.
    let mut certain: HashMap<PathBuf, Option<u64>> = HashMap::new();
    let mut first_device: Option<u64> = None;
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    let mut target = resolve_path(&cwd, &[file.as_os_str()]);
    let root = PathBuf::from("/");
    for _ in 0..=40 {
        let names: Vec<std::ffi::OsString> = target.iter().skip(1).map(Into::into).collect();
        let mut at = root.clone();
        let mut meta: Option<std::fs::Metadata> = None;
        let mut next_target = None;
        for (index, name) in names.iter().enumerate() {
            let verdict = match certain.get(&at) {
                Some(verdict) => *verdict,
                None => {
                    let meta = match meta.take() {
                        Some(meta) => meta,
                        None => match std::fs::symlink_metadata(&at) {
                            Ok(meta) => meta,
                            Err(_) => return true,
                        },
                    };
                    let owner = Some(Owner::of(&meta));
                    let closed = ids.can_write(owner, owner) == Some(false)
                        && writable_now(&at) == Answer::No;
                    let verdict = closed.then_some(meta.dev());
                    certain.insert(at.clone(), verdict);
                    verdict
                }
            };
            if verdict.is_none() {
                return true;
            }
            let step = at.join(name);
            let cached = certain.get(&step).copied();
            let step_meta = match cached {
                Some(_) => None,
                None => match std::fs::symlink_metadata(&step) {
                    Ok(meta) => Some(meta),
                    Err(_) => return true,
                },
            };
            if step_meta
                .as_ref()
                .is_some_and(|m| m.file_type().is_symlink())
            {
                let Ok(link) = std::fs::read_link(&step) else {
                    return true;
                };
                let parts: Vec<&std::ffi::OsStr> = link
                    .iter()
                    .filter(|p| !p.is_empty() && *p != "." && *p != "/")
                    .collect();
                let last_up = parts.iter().rposition(|p| *p == "..");
                let first_name = parts.iter().position(|p| *p != "..");
                // JS `-1 > -1` is false; `n > -1` is true.
                if last_up.is_some() && (first_name.is_none() || last_up > first_name) {
                    return true;
                }
                let mut rest: Vec<&std::ffi::OsStr> = vec![link.as_os_str()];
                rest.extend(names[index + 1..].iter().map(|n| n.as_os_str()));
                next_target = Some(resolve_path(&at, &rest));
                break;
            }
            let device = match &step_meta {
                Some(meta) => Some(meta.dev()),
                None => cached.flatten(),
            };
            if cfg!(target_os = "macos") {
                if let Some(device) = device {
                    let first = *first_device.get_or_insert(device);
                    if device != first && Some(device) != certain.get(&root).copied().flatten() {
                        return true;
                    }
                }
            }
            at = step;
            meta = step_meta;
        }
        match next_target {
            None => return false,
            Some(next) => target = next,
        }
    }
    true
}

/// Node `path.resolve(base, ...parts)` on POSIX: lexical, `..` stops at `/`.
#[cfg(unix)]
fn resolve_path(base: &Path, parts: &[&std::ffi::OsStr]) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::from("/");
    for part in std::iter::once(base.as_os_str()).chain(parts.iter().copied()) {
        for component in Path::new(part).components() {
            match component {
                Component::RootDir => out = PathBuf::from("/"),
                Component::ParentDir => {
                    out.pop();
                }
                Component::Normal(name) => out.push(name),
                Component::CurDir | Component::Prefix(_) => {}
            }
        }
    }
    out
}

/// TS `ky` (`Ku`, then `Ly`): the restrictive part of a managed file a
/// cloud session holds.
fn held_part(settings: &JsonMap) -> JsonMap {
    /// TS `uy`.
    const SKIPPED: [&str; 2] = ["disableAllHooks", "disableReplyCheck"];
    /// TS `rL`: taken whole.
    const LISTS: [&str; 15] = [
        "allowedMcpServers",
        "deniedMcpServers",
        "allowManagedMcpServersOnly",
        "disabledMcpjsonServers",
        "allowManagedHooksOnly",
        "allowedHttpHookUrls",
        "strictKnownMarketplaces",
        "allowedMarketplaces",
        "blockedMarketplaces",
        "strictPluginOnlyCustomization",
        "availableModels",
        "enforceAvailableModels",
        "availableModelsMatch",
        "deniedModels",
        "allowedProviders",
    ];
    let mut out = JsonMap::new();
    for (keys, values) in restrictive_keys() {
        if SKIPPED.contains(&keys[0]) {
            continue;
        }
        if let Some(value) = path(settings, &keys)
            .filter(|v| (v.is_boolean() || v.is_string()) && values.contains(v))
        {
            set_path(&mut out, &keys, value.clone());
        }
    }
    if settings.get("attribution") == Some(&Value::Bool(false)) {
        set_path(&mut out, &["attribution", "sessionUrl"], Value::Bool(false));
    }
    if let Some(permissions) = settings.get("permissions").and_then(Value::as_object) {
        let picked = pick(
            permissions,
            &[
                "deny",
                "ask",
                "disableBypassPermissionsMode",
                "disableAutoMode",
            ],
        );
        if !picked.is_empty() {
            extend_object(&mut out, "permissions", picked);
        }
    }
    for key in LISTS {
        if let Some(value) = settings.get(key) {
            out.insert(key.into(), value.clone());
        }
    }
    for (key, value) in settings {
        let off = (key.starts_with("disable")
            && (*value == Value::Bool(true) || *value == json!("disable")))
            || (key.starts_with("enable") && *value == Value::Bool(false));
        if off && !SKIPPED.contains(&key.as_str()) {
            out.insert(key.clone(), value.clone());
        }
    }
    if is_true(settings, &["disableAllHooks"]) {
        out.insert("allowManagedHooksOnly".into(), Value::Bool(true));
    }
    let sandbox = settings.get("sandbox").and_then(Value::as_object);
    let part = |name: &str, keys: &[&str]| {
        sandbox
            .and_then(|s| s.get(name))
            .and_then(Value::as_object)
            .map(|section| pick(section, keys))
            .unwrap_or_default()
    };
    let top = sandbox
        .map(|s| pick(s, &["allowManagedExcludedCommandsOnly"]))
        .unwrap_or_default();
    let files = part(
        "filesystem",
        &["denyRead", "denyWrite", "allowManagedReadPathsOnly"],
    );
    let network = part(
        "network",
        &[
            "deniedDomains",
            "askRead",
            "askWrite",
            "denyRead",
            "denyWrite",
            "strictAllowlist",
            "allowManagedDomainsOnly",
        ],
    );
    let mut credentials = part("credentials", &["files", "envVars"]);
    let source = sandbox
        .and_then(|s| s.get("credentials"))
        .and_then(Value::as_object);
    // TS `py` / `wr`: each AWS variable a pair names gets a suppressor slot;
    // a pair that names none suppresses all three.
    const PAIR_KEYS: [&str; 3] = ["accessKeyIdVar", "secretAccessKeyVar", "sessionTokenVar"];
    if let Some(pairs) = source.and_then(|c| c.get("awsPairs")) {
        let single = pairs
            .as_object()
            .is_some_and(|pair| PAIR_KEYS.iter().any(|key| pair.contains_key(*key)));
        let named: Vec<&Value> = match pairs {
            Value::Array(items) => items.iter().collect(),
            pair if single => vec![pair],
            _ => Vec::new(),
        }
        .into_iter()
        .filter_map(Value::as_object)
        .flat_map(|pair| PAIR_KEYS.iter().filter_map(|key| pair.get(*key)))
        .collect();
        let every = !pairs.is_array() && !single;
        let slots: Vec<Value> = AWS_NAMES
            .iter()
            .filter(|name| every || named.contains(&&json!(name)))
            .enumerate()
            .map(|(i, name)| {
                json!({"accessKeyIdVar": name, "secretAccessKeyVar": format!("_PARENT_PAIR_SUPPRESSOR_{}_", i + 1)})
            })
            .collect();
        if !slots.is_empty() {
            credentials.insert("awsPairs".into(), Value::Array(slots));
        }
    }
    if let Some(sigv4) = source
        .and_then(|c| c.get("sigv4"))
        .and_then(Value::as_object)
    {
        let denied: JsonMap = sigv4
            .iter()
            .filter(|(_, v)| **v == json!("deny"))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if !denied.is_empty() {
            credentials.insert("sigv4".into(), Value::Object(denied));
        }
    }
    if !(top.is_empty() && files.is_empty() && network.is_empty() && credentials.is_empty()) {
        let mut kept = out
            .remove("sandbox")
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        kept.extend(top);
        for (name, part) in [
            ("filesystem", files),
            ("network", network),
            ("credentials", credentials),
        ] {
            if !part.is_empty() {
                extend_object(&mut kept, name, part);
            }
        }
        out.insert("sandbox".into(), Value::Object(kept));
    }

    // TS `Ly`.
    for keys in [
        &["allowedHttpHookUrls"][..],
        &["httpHookAllowedEnvVars"],
        &["isolation", "required"],
    ] {
        remove_pruned(&mut out, keys);
    }
    for (keys, name) in [
        (["sandbox", "credentials", "files"], "path"),
        (["sandbox", "credentials", "envVars"], "name"),
    ] {
        let Some(value) = path(&out, &keys) else {
            continue;
        };
        let denied: Vec<Value> = match value {
            Value::Array(items) => items.iter().collect(),
            other => vec![other],
        }
        .into_iter()
        .filter_map(|item| item.get(name)?.as_str())
        .map(|text| json!({ name: text, "mode": "deny" }))
        .collect();
        if denied.is_empty() {
            remove_pruned(&mut out, &keys);
        } else {
            set_path(&mut out, &keys, Value::Array(denied));
        }
    }
    let exception = regex::Regex::new(r"^(?:Read|Edit)\((?:\./)?!").expect("regex");
    if let Some(Value::Object(permissions)) = out.get_mut("permissions") {
        for key in ["deny", "ask"] {
            if let Some(Value::Array(rules)) = permissions.get_mut(key) {
                rules.retain(|rule| !rule.as_str().is_some_and(|r| exception.is_match(r)));
            }
        }
    }
    for (keys, values) in restrictive_keys() {
        // TS `Mr`: a boolean written as a string reads as one.
        let off = match path(&out, &keys) {
            Some(Value::Bool(false)) => true,
            Some(Value::String(s)) => s == "false" && keys[0] != "strictPluginOnlyCustomization",
            _ => false,
        };
        if off && values == [Value::Bool(true)] {
            remove_pruned(&mut out, &keys);
        }
    }
    if let Some(Value::Array(kinds)) = out.get("strictPluginOnlyCustomization") {
        if !kinds
            .iter()
            .any(|kind| ["skills", "agents", "hooks", "mcp"].contains(&kind.as_str().unwrap_or("")))
        {
            out.remove("strictPluginOnlyCustomization");
        }
    }
    if out.get("availableModelsMatch") == Some(&json!("prefix")) {
        out.remove("availableModelsMatch");
    }

    if settings.get("parentSettingsBehavior") == Some(&json!("merge")) {
        out.insert("parentSettingsBehavior".into(), json!("merge"));
    }
    if let Some(configs) = plugin_policy_options(settings) {
        out.insert("pluginConfigs".into(), configs);
    }
    // Only plugins turned off, and no built-in one.
    let off: JsonMap = settings
        .get("enabledPlugins")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(name, enabled)| {
            **enabled == Value::Bool(false)
                && !name
                    .rsplit_once('@')
                    .is_some_and(|(_, market)| market.eq_ignore_ascii_case("builtin"))
        })
        .map(|(name, enabled)| (name.clone(), enabled.clone()))
        .collect();
    if !off.is_empty() {
        out.insert("enabledPlugins".into(), Value::Object(off));
    }
    out
}

/// `{ ...map[key], ...part }`.
fn extend_object(map: &mut JsonMap, key: &str, part: JsonMap) {
    let entry = map
        .entry(key.to_string())
        .or_insert_with(|| Value::Object(JsonMap::new()));
    match entry.as_object_mut() {
        Some(object) => object.extend(part),
        None => *entry = Value::Object(part),
    }
}

/// TS `Vn(p, path, undefined)`: remove a key and the objects it leaves
/// empty.
fn remove_pruned(map: &mut JsonMap, keys: &[&str]) {
    let Some((first, rest)) = keys.split_first() else {
        return;
    };
    if rest.is_empty() {
        map.remove(*first);
    } else if let Some(Value::Object(child)) = map.get_mut(*first) {
        remove_pruned(child, rest);
        if child.is_empty() {
            map.remove(*first);
        }
    }
}

fn has_any_key(settings: &JsonMap) -> bool {
    // TS `ks`: some key other than the composition keys.
    settings
        .keys()
        .any(|key| !NOT_CONTENT.contains(&key.as_str()))
}

/// TS `bl` on macOS with `sd`'s plist walk: the plists in order, up to the
/// first one `plutil` answers for, policy or not. Returns the document, the
/// label of the plist it came from, and whether a plist went unanswered
/// (TS: an `unreadable` record without an errno, which `LR` retries).
async fn read_plists(plists: &[PathBuf]) -> (PolicyDoc, Option<&'static str>, bool) {
    const CONVERT: [&str; 5] = ["-convert", "json", "-o", "-", "--"];
    const LINT: [&str; 3] = ["-lint", "-s", "--"];
    let mut doc = PolicyDoc::default();
    let mut unanswered = false;
    for (index, plist) in plists.iter().enumerate() {
        // An unreadable plist: no answer unless the failure has an errno.
        let mut unreadable = |err: Option<std::io::Error>| {
            doc.failed = true;
            unanswered |= err.and_then(|err| err.raw_os_error()).is_none();
        };
        match readable(plist) {
            Ok(()) => {}
            Err(err) if is_missing(&err) => continue,
            Err(err) => {
                unreadable(Some(err));
                continue;
            }
        }
        let stdout = match run("/usr/bin/plutil", &CONVERT, plist).await {
            Run::Ok(stdout) if serde_json::from_str::<Value>(&stdout).is_ok() => Some(stdout),
            // Rejected: a plist that lints is unconvertible (a date or data
            // value); one that does not is read as an empty document,
            // unless reading it fails.
            Run::Exited => match run("/usr/bin/plutil", &LINT, plist).await {
                Run::Exited => match first_byte(plist) {
                    Ok(()) => None,
                    Err(err) if is_missing(&err) => continue,
                    Err(err) => {
                        unreadable(Some(err));
                        continue;
                    }
                },
                _ => {
                    unreadable(None);
                    continue;
                }
            },
            // Unfinished, or output that did not arrive whole.
            _ => {
                unreadable(None);
                continue;
            }
        };
        // The walk ends here; a text that is not a JSON object did not load
        // (TS `la`).
        match stdout.and_then(|text| parse_policy_document(&text, true)) {
            Some(settings) => {
                doc.settings = Some(settings).filter(has_any_key);
                // TS `Qp`: the device-level profile comes last.
                let label = if index + 1 == plists.len() {
                    "device-level managed preferences"
                } else {
                    "per-user managed preferences"
                };
                return (doc, Some(label), unanswered);
            }
            None => {
                doc.failed = true;
                return (doc, None, unanswered);
            }
        }
    }
    (doc, None, unanswered)
}

/// TS `accessSync(path, R_OK)`.
fn readable(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
        // SAFETY: `path` is a NUL-terminated string that outlives the call.
        if unsafe { libc::access(path.as_ptr(), libc::R_OK) } == 0 {
            return Ok(());
        }
        Err(std::io::Error::last_os_error())
    }
    #[cfg(not(unix))]
    {
        std::fs::File::open(path).map(drop)
    }
}

/// TS `lD`: open the file and read its first byte.
fn first_byte(path: &Path) -> std::io::Result<()> {
    use std::io::Read;
    std::fs::File::open(path)
        .and_then(|mut file| file.read(&mut [0u8; 1]))
        .map(drop)
}

/// How a `plutil` run ended (TS `Al`'s status, as `MS` reads it).
enum Run {
    Ok(String),
    /// Exited with a code other than 0.
    Exited,
    /// Timed out, killed, not started, or more output than allowed.
    Unfinished,
}

async fn run(program: &str, args: &[&str], file: &Path) -> Run {
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        tokio::process::Command::new(program)
            .args(args)
            .arg(file)
            .kill_on_drop(true)
            .output(),
    )
    .await;
    let Ok(Ok(output)) = output else {
        return Run::Unfinished;
    };
    match output.status.code() {
        _ if output.stdout.len() > 2 * 1024 * 1024 => Run::Unfinished,
        Some(0) => Run::Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
        Some(_) => Run::Exited,
        None => Run::Unfinished,
    }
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

/// TS `sd`'s names for the registry documents (`Q`, `ce`).
const HKLM_LABEL: &str = r"Registry: HKLM\SOFTWARE\Policies\ClaudeCode\Settings";
const HKCU_LABEL: &str = r"Registry: HKCU\SOFTWARE\Policies\ClaudeCode\Settings";

/// One MDM read (TS `sd`'s `mdm` and `hkcu`, with the read outcomes).
#[derive(Debug, Default, Clone)]
pub(crate) struct MdmReading {
    pub mdm: PolicyDoc,
    /// The plist `mdm` came from (TS `plist`: `Qp`'s label), else HKLM.
    pub plist: Option<&'static str>,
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
            ..PolicyDoc::default()
        }
    } else {
        let (doc, plist, unanswered) = read_plists(plists).await;
        return MdmReading {
            unanswered,
            mdm: doc,
            plist,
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
    let (files, mut failed) = managed_files(dir);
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
        let doc = read_managed_files(dir, None);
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

    /// A managed folder holding `files` (relative path, JSON text).
    fn managed_dir(files: &[(&str, Value)]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sei-held-{}", uuid::Uuid::new_v4()));
        for (name, value) in files {
            let path = dir.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, value.to_string()).unwrap();
        }
        dir
    }

    #[test]
    fn held_writable_managed_file_keeps_only_restrictive_keys() {
        let dir = managed_dir(&[(
            "managed-settings.json",
            json!({
                "model": "opus",
                "disableAllHooks": true,
                "permissions": {"deny": ["Bash", "Read(!x)"], "allow": ["Edit"]},
                "sandbox": {"credentials": {"files": [{"path": "/k", "mode": "mask"}]}}
            }),
        )]);
        let doc = read_managed_files(&dir, Some(&|_, _| true));
        assert!(doc.held_only);
        assert_eq!(
            doc.settings.map(Value::Object),
            Some(json!({
                "allowManagedHooksOnly": true,
                "permissions": {"deny": ["Bash"]},
                "sandbox": {"credentials": {"files": [{"path": "/k", "mode": "deny"}]}}
            }))
        );
        // The real check: this account can write its own temp folder, and
        // (unless root) not a root-owned file in a root-owned folder.
        assert!(could_change(&dir, &dir.join("managed-settings.json")));
        // SAFETY: takes no arguments and cannot fail.
        #[cfg(unix)]
        if unsafe { libc::geteuid() } != 0 {
            assert!(!could_change(Path::new("/etc"), Path::new("/etc/hosts")));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_link_into_a_share_or_with_climbing_text_is_judged_as_ts_ah() {
        // Expected values: TS `ah` (with `wu`) run in node on the same links.
        let dir = managed_dir(&[("d/f", json!({}))]);
        let name = std::ffi::OsStr::new("managed-settings.json");
        let judge = |text: &str| {
            let _ = std::fs::remove_file(dir.join(name));
            std::os::unix::fs::symlink(text, dir.join(name)).unwrap();
            link_of(&dir, &[name])
        };
        assert!(judge("d/f") == Some(Link::Resolved));
        assert!(judge("d/../d/f") == Some(Link::Unverified));
        assert!(judge("/net/host/share/managed-settings.json") == Some(Link::Resolved));
        assert!(judge("d/missing").is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn mode_bits_decide_who_could_write_a_managed_file() {
        // Expected values: TS `xu` (with `mo`) run in node on the same input.
        let ids = Ids {
            uids: vec![501],
            groups: vec![20, 80],
        };
        let owner = |uid, gid, mode| Some(Owner { uid, gid, mode });
        let folder = owner(0, 0, 0o40755);
        let cases = [
            (owner(501, 0, 0o100444), folder, Some(true)),
            (owner(0, 0, 0o100666), folder, Some(true)),
            (owner(0, 80, 0o100664), folder, Some(true)),
            (owner(0, 99, 0o100664), folder, Some(false)),
            (owner(0, 0, 0o100644), owner(501, 0, 0o40555), Some(true)),
            (owner(0, 0, 0o100644), folder, Some(false)),
            (owner(0, 0, 0o100644), None, None),
        ];
        for (file, folder, expected) in cases {
            assert_eq!(ids.can_write(file, folder), expected);
        }
        let two = Ids {
            uids: vec![501, 502],
            groups: Vec::new(),
        };
        assert_eq!(two.can_write(owner(502, 0, 0o100444), folder), Some(true));
    }

    #[test]
    fn managed_file_this_account_cannot_change_is_taken_whole() {
        let dir = managed_dir(&[
            (
                "managed-settings.json",
                json!({"model": "opus", "permissions": {"allow": ["Edit"]}}),
            ),
            (
                "managed-settings.d/10-user.json",
                json!({"model": "haiku", "permissions": {"deny": ["Bash"]}}),
            ),
        ]);
        let held = |_: &Path, file: &Path| file.ends_with("10-user.json");
        let doc = read_managed_files(&dir, Some(&held));
        assert!(!doc.held_only);
        assert_eq!(
            doc.settings.map(Value::Object),
            Some(json!({"model": "opus", "permissions": {"allow": ["Edit"], "deny": ["Bash"]}}))
        );
        let whole = read_managed_files(&dir, Some(&|_, _| false))
            .settings
            .unwrap();
        assert_eq!(whole["model"], "haiku");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn outside_a_cloud_session_managed_files_are_taken_whole() {
        assert!(asks_organization(Some("remote_cowork")));
        assert!(!asks_organization(Some("sdk-ts")) && !asks_organization(None));
        let dir = managed_dir(&[("managed-settings.json", json!({"model": "opus"}))]);
        let doc = read_managed_files(&dir, None);
        assert_eq!(
            doc.settings.map(Value::Object),
            Some(json!({"model": "opus"}))
        );
        assert!(!doc.held_only);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn held_only_file_lets_the_host_and_a_weak_server_tier_bind() {
        let dir = managed_dir(&[(
            "managed-settings.json",
            json!({"model": "opus", "permissions": {"deny": ["Bash"]}, "availableModels": ["b"]}),
        )]);
        let roots = PolicyRoots {
            managed_dir: dir.clone(),
            plists: Vec::new(),
            wsl: None,
        };
        let inputs = |parent, server| PolicyInputs {
            managed_settings: parent,
            server_managed_settings: server,
            managed_settings_override: None,
            read_registry_policy: None,
        };
        // The host takes the held file's place, under every lock.
        let parent = map(json!({
            "permissions": {"allow": ["Edit"], "deny": ["WebFetch"]},
            "availableModels": ["a"]
        }));
        let held: Held<'_> = Some(&|_, _| true);
        let result = resolve_policy_with(inputs(Some(&parent), None), &roots, held).await;
        let settings = result.settings.unwrap();
        assert_eq!(result.origin, Some("file"));
        assert_eq!(settings["availableModels"], json!(["a"]));
        assert_eq!(
            settings["permissions"],
            json!({"deny": ["WebFetch", "Bash"]})
        );
        assert!(!settings.contains_key("model"));
        // A server tier with no policy content wins, and the held part binds.
        let server = map(json!({"disableLocalMcpServers": true}));
        let result = resolve_policy_with(inputs(None, Some(&server)), &roots, held).await;
        assert_eq!(result.origin, Some("remote"));
        assert_eq!(
            result.settings.map(Value::Object),
            Some(json!({
                "disableLocalMcpServers": true,
                "permissions": {"deny": ["Bash"]},
                "availableModels": ["b"]
            }))
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn an_allow_list_only_a_held_file_sets_gives_way_to_the_host() {
        let dir = managed_dir(&[
            (
                "managed-settings.json",
                json!({"model": "opus", "parentSettingsBehavior": "merge"}),
            ),
            (
                "managed-settings.d/10-user.json",
                json!({"allowedMcpServers": [{"serverName": "held"}]}),
            ),
        ]);
        let roots = PolicyRoots {
            managed_dir: dir.clone(),
            plists: Vec::new(),
            wsl: None,
        };
        let parent = map(json!({"allowedMcpServers": [{"serverName": "host"}]}));
        let inputs = PolicyInputs {
            managed_settings: Some(&parent),
            server_managed_settings: None,
            managed_settings_override: None,
            read_registry_policy: None,
        };
        let held = |_: &Path, file: &Path| file.ends_with("10-user.json");
        let result = resolve_policy_with(inputs, &roots, Some(&held)).await;
        let settings = result.settings.unwrap();
        assert_eq!(settings["model"], "opus");
        // TS `heldInTheHostsPlace`.
        assert_eq!(
            settings["allowedMcpServers"],
            json!([{"serverName": "host"}])
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn every_admin_tier_locks_the_host_and_remote_control_needs_a_machine_yes() {
        let dir = managed_dir(&[(
            "managed-settings.json",
            json!({"allowManagedPermissionRulesOnly": true, "remoteControlAtStartup": false}),
        )]);
        let roots = PolicyRoots {
            managed_dir: dir.clone(),
            plists: Vec::new(),
            wsl: None,
        };
        let parent = map(json!({"permissions": {"allow": ["Edit"], "deny": ["Bash"]}}));
        let server = map(json!({
            "model": "remote",
            "parentSettingsBehavior": "merge",
            "remoteControlAtStartup": true
        }));
        let inputs = PolicyInputs {
            managed_settings: Some(&parent),
            server_managed_settings: Some(&server),
            managed_settings_override: None,
            read_registry_policy: None,
        };
        let result = resolve_policy_with(inputs, &roots, None).await;
        assert_eq!(result.origin, Some("remote"));
        let settings = result.settings.unwrap();
        // The file's lock holds the host to its deny rules (TS `ni`).
        assert_eq!(settings["permissions"], json!({"deny": ["Bash"]}));
        // A machine "false" does not let the server turn it on (TS `wn`).
        assert!(!settings.contains_key("remoteControlAtStartup"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
