//! `resolveSettings` and `filterEscalatingDefaultMode`.

use super::policy::{
    resolve_policy, restrictive_subset, MachinePolicySource, PolicyInputs, PolicyRoots,
    ReadRegistryPolicy,
};
use crate::error::Result;
use crate::types::SettingSource;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub(crate) type JsonMap = serde_json::Map<String, Value>;

/// Source of an effective setting (TS `ResolvedSettingSource`): the
/// filesystem tiers, `managed` (the policy tier) or `flag`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum ResolvedSettingSource {
    User,
    Project,
    Local,
    Flag,
    Managed,
}

/// Where one source's settings came from (TS `ProvenanceEntry`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct ProvenanceEntry {
    pub source: ResolvedSettingSource,
    /// The settings file, for the filesystem tiers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// TS `PolicySettingsOrigin` (`"file"`, `"remote"`, ...), for `managed`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy_origin: Option<String>,
}

/// One source's raw settings (an item of TS `ResolvedSettings.sources`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct ResolvedSettingsSource {
    #[serde(flatten)]
    pub entry: ProvenanceEntry,
    pub settings: JsonMap,
}

/// What [`resolve_settings`] returns (TS `ResolvedSettings`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct ResolvedSettings {
    /// Merged settings after applying every source in precedence order.
    pub effective: JsonMap,
    /// For each top-level key of `effective`, the source that supplied it.
    pub provenance: std::collections::HashMap<String, ProvenanceEntry>,
    /// Each source's raw settings, low to high precedence.
    pub sources: Vec<ResolvedSettingsSource>,
    /// What became of this machine's own policy sources.
    #[serde(default)]
    pub machine_policy: MachinePolicy,
    /// Set when [`ResolveSettingsOptions::managed_settings_override`] was
    /// given: the keys it may not set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_settings_override: Option<ManagedSettingsOverrideReport>,
}

/// TS `ResolvedSettings.machinePolicy`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct MachinePolicy {
    /// The kinds of policy source that may be there and did not load; empty
    /// is TS `false` (and, as in TS, no proof that none is there).
    #[serde(with = "false_or_list")]
    pub did_not_load: Vec<MachinePolicySource>,
}

/// TS `ResolvedSettings.managedSettingsOverride`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ManagedSettingsOverrideReport {
    /// Keys such settings cannot set.
    pub ignored: Vec<String>,
    /// Keys that stop Claude Code from starting.
    pub refused: Vec<String>,
}

mod false_or_list {
    use super::MachinePolicySource;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(list: &[MachinePolicySource], s: S) -> Result<S::Ok, S::Error> {
        if list.is_empty() {
            s.serialize_bool(false)
        } else {
            list.serialize(s)
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Vec<MachinePolicySource>, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Either {
            #[allow(dead_code)]
            Flag(bool),
            List(Vec<MachinePolicySource>),
        }
        Ok(match Either::deserialize(d)? {
            Either::Flag(_) => Vec::new(),
            Either::List(list) => list,
        })
    }
}

/// Options for [`resolve_settings`] (TS `ResolveSettingsOptions`).
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct ResolveSettingsOptions {
    /// Folder whose project and local settings are read; default: the
    /// current directory.
    pub cwd: Option<String>,
    /// Filesystem sources to read; `None` reads all three. The managed tier
    /// is read either way.
    pub setting_sources: Option<Vec<SettingSource>>,
    /// Restrictive policy-tier settings (TS `managedSettings`, as
    /// `Options.managedSettings` on `query()`): only restrictive keys are
    /// taken, and only where no administrator's managed settings shut them
    /// out (`parentSettingsBehavior`).
    pub managed_settings: Option<JsonMap>,
    /// A server-managed settings payload: the policy tier's `remote`
    /// sub-source, as TS.
    pub server_managed_settings: Option<JsonMap>,
    /// Native Windows only: read the registry policy in place of `reg.exe`
    /// (TS `readRegistryPolicy`). Ignored on other platforms.
    pub read_registry_policy: Option<ReadRegistryPolicy>,
    /// Managed settings an administrator wrote for this host's sessions
    /// (TS `managedSettingsOverride`): they replace this machine's own and
    /// `server_managed_settings`, and read as a managed file.
    pub managed_settings_override: Option<JsonMap>,
}

/// Alpha (TS `@alpha`): resolve the effective Claude Code settings without
/// spawning the CLI (TS `resolveSettings`). Reports the raw cascade, not a
/// security decision; pass the result through
/// [`filter_escalating_default_mode`] before acting on
/// `permissions.defaultMode`.
///
/// Port of the CLI engine as the TS SDK runs it on a host: user, project
/// and local files (managed-only keys dropped), the restrictive part of a
/// remembered checkout root's local settings, and the policy tier
/// (server-managed settings, then the macOS MDM profile or Windows HKLM
/// value, then `managed-settings.json` and its drop-ins, first wins; the
/// host's `managedSettings`; Windows HKCU last). As in TS, the
/// admin-configured `policyHelper` is never executed and the remote-settings
/// cache file is not read (only `server_managed_settings` feeds `remote`).
/// MDM is read once per process and again as TS re-reads it (every 30
/// minutes, sooner after a read that got no answer). Files are checked
/// against the CLI's settings schema (a file that fails does not load);
/// managed documents against its policy-tolerant reading of that schema (a
/// field that fails is dropped, or read as its restrictive value).
///
/// The CLI's per-file warnings are not reported; port them when a caller
/// needs them.
pub async fn resolve_settings(options: ResolveSettingsOptions) -> Result<ResolvedSettings> {
    let roots = Roots {
        config_home: crate::sessions::paths::claude_config_home_dir(),
        home: dirs::home_dir().unwrap_or_else(|| PathBuf::from(".")),
        policy: PolicyRoots::system(),
    };
    resolve_with(options, &roots).await
}

/// Where the settings documents live; tests point these at temp folders.
pub(crate) struct Roots {
    pub config_home: PathBuf,
    /// The OS home folder, where the CLI remembers checkout roots.
    pub home: PathBuf,
    pub policy: PolicyRoots,
}

pub(crate) async fn resolve_with(
    options: ResolveSettingsOptions,
    roots: &Roots,
) -> Result<ResolvedSettings> {
    let cwd = normalize(&std::path::absolute(options.cwd.as_deref().unwrap_or("."))?);
    let allowed = options.setting_sources.clone().unwrap_or_else(|| {
        vec![
            SettingSource::User,
            SettingSource::Project,
            SettingSource::Local,
        ]
    });
    let user_file = if env_flag("CLAUDE_CODE_USE_COWORK_PLUGINS") {
        "cowork_settings.json"
    } else {
        "settings.json"
    };
    let tiers = [
        (
            SettingSource::User,
            ResolvedSettingSource::User,
            roots.config_home.join(user_file),
        ),
        (
            SettingSource::Project,
            ResolvedSettingSource::Project,
            cwd.join(".claude").join("settings.json"),
        ),
        (
            SettingSource::Local,
            ResolvedSettingSource::Local,
            cwd.join(".claude").join("settings.local.json"),
        ),
    ];
    let mut found: Vec<ResolvedSettingsSource> = Vec::new();
    let mut effective = JsonMap::new();
    let mut read_paths: Vec<PathBuf> = Vec::new();
    for (tier, source, path) in tiers {
        if !allowed.contains(&tier) || read_paths.contains(&path) {
            continue;
        }
        read_paths.push(path.clone());
        if let Some(settings) = read_tier_file(&path, source) {
            merge_source(&mut effective, source, &settings);
            found.push(ResolvedSettingsSource {
                entry: ProvenanceEntry {
                    source,
                    path: Some(path.to_string_lossy().into_owned()),
                    policy_origin: None,
                },
                settings,
            });
        }
        if tier == SettingSource::Local {
            for path in remembered_checkout_local_files(&roots.home, &cwd) {
                if let Some(restrictive) = read_tier_file(&path, ResolvedSettingSource::Local)
                    .and_then(|settings| checkout_restrictions(&settings))
                {
                    // TS 0.3.358 `Qp`: the checkout's denies close matching asks.
                    let files = |doc: &JsonMap| {
                        super::policy::path(doc, &["sandbox", "filesystem"])
                            .and_then(Value::as_object)
                            .cloned()
                    };
                    let ask =
                        merged_ask(&[files(&effective).as_ref(), files(&restrictive).as_ref()]);
                    merge_replacing_lists(&mut effective, &restrictive);
                    if let Some(Value::Object(fs)) = effective
                        .get_mut("sandbox")
                        .and_then(|sandbox| sandbox.get_mut("filesystem"))
                    {
                        if truthy_at(fs, "ask") {
                            fs.insert("ask".into(), ask);
                        }
                    }
                }
            }
        }
    }

    let policy = resolve_policy(
        PolicyInputs {
            managed_settings: options.managed_settings.as_ref(),
            server_managed_settings: options.server_managed_settings.as_ref(),
            managed_settings_override: options.managed_settings_override.as_ref(),
            read_registry_policy: options.read_registry_policy.as_ref(),
        },
        &roots.policy,
    )
    .await;
    if let Some(raw) = &policy.settings {
        let settings = move_top_level_default_mode(raw.clone());
        merge_source(&mut effective, ResolvedSettingSource::Managed, &settings);
        if !settings.is_empty() {
            found.push(ResolvedSettingsSource {
                entry: ProvenanceEntry {
                    source: ResolvedSettingSource::Managed,
                    path: None,
                    policy_origin: policy.origin.map(str::to_string),
                },
                settings,
            });
        }
    }
    apply_policy_model_keys(&mut effective, policy.settings.as_ref());
    // A lower machine policy source's longer retention applies (TS `LL`).
    if policy
        .settings
        .as_ref()
        .is_some_and(|p| !p.contains_key("cleanupPeriodDays"))
    {
        let floor = policy
            .machine_tiers
            .iter()
            .find_map(|tier| tier.get("cleanupPeriodDays").and_then(Value::as_f64));
        let unset_without_user =
            !effective.contains_key("cleanupPeriodDays") && !allowed.contains(&SettingSource::User);
        let current = effective
            .get("cleanupPeriodDays")
            .and_then(Value::as_f64)
            .unwrap_or(30.0);
        if let Some(floor) = floor.filter(|_| !unset_without_user) {
            let kept = if current == 0.0 || floor == 0.0 {
                0.0
            } else {
                current.max(floor)
            };
            if kept != current {
                effective.insert("cleanupPeriodDays".into(), json_number(floor));
            }
        }
    }

    let provenance = provenance(&effective, &found);
    Ok(ResolvedSettings {
        effective,
        provenance,
        sources: found,
        machine_policy: MachinePolicy {
            did_not_load: policy.did_not_load,
        },
        managed_settings_override: policy
            .override_report
            .map(|(ignored, refused)| ManagedSettingsOverrideReport { ignored, refused }),
    })
}

fn json_number(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() < 9.0e15 {
        Value::from(n as i64)
    } else {
        Value::from(n)
    }
}

/// A boolean environment flag as the CLI parses one.
pub(crate) fn env_flag(name: &str) -> bool {
    std::env::var(name)
        .is_ok_and(|v| ["1", "true", "yes", "on"].contains(&v.trim().to_lowercase().as_str()))
}

/// TS `path.resolve`'s lexical `..` handling.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// A user, project or local file's settings after the CLI's per-source
/// filtering, or `None` when it adds nothing or does not load.
fn read_tier_file(path: &Path, source: ResolvedSettingSource) -> Option<JsonMap> {
    let FileRead::Loaded(mut settings) = read_settings_file(path) else {
        return None;
    };
    // TS `wR`: keys honored only from managed settings.
    for key in super::schema::refused_at_parse(false) {
        settings.remove(key);
    }
    // TS `Qi`: the CLI's settings schema; a file that fails it does not load.
    if !settings.is_empty() {
        settings = super::schema::parse_settings_document(settings)?;
    }
    if source == ResolvedSettingSource::User {
        settings = move_top_level_default_mode(settings);
    }
    (!settings.is_empty()).then_some(settings)
}

/// TS `xi` / `Ay`: a top-level `defaultMode` of `default` or `manual`
/// becomes `permissions.defaultMode: "default"` (user and policy tiers).
fn move_top_level_default_mode(mut settings: JsonMap) -> JsonMap {
    let has_nested = settings
        .get("permissions")
        .and_then(|p| p.get("defaultMode"))
        .is_some();
    let legacy = matches!(
        settings.get("defaultMode").and_then(Value::as_str),
        Some("default" | "manual")
    );
    if !has_nested && legacy {
        settings.remove("defaultMode");
        let mut permissions = settings
            .get("permissions")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        permissions.insert("defaultMode".into(), Value::from("default"));
        settings.insert("permissions".into(), Value::Object(permissions));
    }
    settings
}

/// TS `Fx`: a key the registry marks `managedStandsAlone` (the model
/// allow-lists and the picker) comes from the policy tier whole, and
/// `deniedModels` only from it.
fn apply_policy_model_keys(effective: &mut JsonMap, policy: Option<&JsonMap>) {
    for (key, value) in policy.into_iter().flatten() {
        if registry(key).is_some_and(|entry| {
            entry.get("from") != Some(&"managed".into())
                && entry.get("managedStandsAlone") == Some(&Value::Bool(true))
        }) {
            effective.insert(key.clone(), value.clone());
        }
    }
    match policy.and_then(|p| p.get("deniedModels")) {
        Some(denied) => {
            effective.insert("deniedModels".into(), denied.clone());
        }
        None => {
            effective.remove("deniedModels");
        }
    }
}

/// The local settings files of the checkout roots the CLI remembered for
/// `cwd` and its parents (TS `sL` / `Aw`): a marker
/// `~/.claude/state/settings-checkout/<sha256(folder)>` holds how many
/// levels up the folder's checkout root is.
fn remembered_checkout_local_files(home: &Path, cwd: &Path) -> Vec<PathBuf> {
    let store = home.join(".claude").join("state").join("settings-checkout");
    let Ok(entries) = std::fs::read_dir(&store) else {
        return Vec::new();
    };
    let names: std::collections::HashSet<String> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    let marker = checkout_marker;
    let has_git = |folder: &Path| std::fs::symlink_metadata(folder.join(".git")).is_ok();
    let walk: Vec<&Path> = cwd.ancestors().collect();
    let Some(last) = walk
        .iter()
        .rposition(|folder| names.contains(&marker(folder)))
    else {
        return Vec::new();
    };
    let mut reachable: Vec<PathBuf> = vec![cwd.to_path_buf()];
    let mut roots: Vec<PathBuf> = Vec::new();
    for folder in &walk[..=last] {
        if !reachable.iter().any(|r| r == folder) {
            continue;
        }
        if names.contains(&marker(folder)) {
            let levels = match std::fs::read_to_string(store.join(marker(folder))) {
                Ok(text) => text.parse::<usize>().ok().filter(|_| {
                    regex::Regex::new(r"^[1-9]\d{0,2}$")
                        .expect("regex")
                        .is_match(&text)
                }),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
                // TS gives up on the whole walk.
                Err(_) => return Vec::new(),
            };
            if let Some(levels) = levels {
                let root = (0..levels).fold(folder.to_path_buf(), |path, _| {
                    path.parent().map(Path::to_path_buf).unwrap_or(path)
                });
                if has_git(&root) {
                    reachable.push(root.clone());
                    roots.push(root);
                }
            }
        }
        if !has_git(folder) {
            if let Some(parent) = folder.parent() {
                reachable.push(parent.to_path_buf());
            }
        }
    }
    let mut files: Vec<PathBuf> = Vec::new();
    for root in roots.into_iter().filter(|root| root != cwd) {
        let file = root.join(".claude").join("settings.local.json");
        if !files.contains(&file) {
            files.push(file);
        }
    }
    files
}

/// TS `Hv`: the deny-side part of a checkout root's local settings.
fn checkout_restrictions(settings: &JsonMap) -> Option<JsonMap> {
    let mut picked: JsonMap = ["permissions", "sandbox"]
        .iter()
        .filter_map(|key| Some((key.to_string(), settings.get(*key)?.clone())))
        .collect();
    let allows_reads = super::policy::path(settings, &["sandbox", "filesystem", "allowRead"])
        .and_then(Value::as_array)
        .is_some_and(|reads| !reads.is_empty());
    if allows_reads {
        if let Some(Value::Object(fs)) = picked
            .get_mut("sandbox")
            .and_then(|s| s.get_mut("filesystem"))
        {
            fs.remove("deny");
            fs.remove("denyRead");
        }
    }
    let locks = serde_json::json!({
        "allowManagedPermissionRulesOnly": true,
        "sandbox": {"network": {"allowManagedDomainsOnly": true},
                    "filesystem": {"allowManagedReadPathsOnly": true}}
    });
    let mut out = restrictive_subset(&picked, locks.as_object().expect("object"), None);
    if super::policy::path(&out, &["sandbox", "enabled"]) == Some(&Value::Bool(true)) {
        super::policy::set_path(
            &mut out,
            &["sandbox", "autoAllowBashIfSandboxed"],
            Value::Bool(false),
        );
    }
    fn hollow(value: &Value) -> bool {
        match value {
            Value::Object(map) => map.values().all(hollow),
            Value::Array(items) => items.iter().all(hollow),
            _ => false,
        }
    }
    (!out.values().all(hollow)).then_some(out)
}

/// TS `op`'s merge: a list drops the items the newer list names, then
/// appends it.
fn merge_replacing_lists(target: &mut JsonMap, source: &JsonMap) {
    for (key, value) in source {
        match (target.get_mut(key), value) {
            (Some(Value::Array(old)), Value::Array(new)) => {
                old.retain(|item| item.is_object() || item.is_array() || !new.contains(item));
                old.extend(new.iter().cloned());
            }
            (Some(Value::Object(old)), Value::Object(new)) => merge_replacing_lists(old, new),
            _ => {
                target.insert(key.clone(), value.clone());
            }
        }
    }
}

/// Alpha (TS `@alpha`): drop an escalating `permissions.defaultMode`
/// (`bypassPermissions`, `auto`, `acceptEdits`) that a repo-committed tier
/// set, as the CLI does before honoring it (TS
/// `filterEscalatingDefaultMode`). `auto` and `bypassPermissions` are also
/// dropped when they come from `local`.
pub fn filter_escalating_default_mode(resolved: &ResolvedSettings) -> JsonMap {
    let mode = resolved
        .effective
        .get("permissions")
        .and_then(|permissions| permissions.get("defaultMode"))
        .and_then(Value::as_str);
    let Some(mode) =
        mode.filter(|mode| ["bypassPermissions", "auto", "acceptEdits"].contains(mode))
    else {
        return resolved.effective.clone();
    };
    let setter = resolved.sources.iter().rev().find(|source| {
        source
            .settings
            .get("permissions")
            .and_then(|permissions| permissions.get("defaultMode"))
            .is_some()
    });
    let untrusted: &[ResolvedSettingSource] = if ["auto", "bypassPermissions"].contains(&mode) {
        &[ResolvedSettingSource::Project, ResolvedSettingSource::Local]
    } else {
        &[ResolvedSettingSource::Project]
    };
    let mut effective = resolved.effective.clone();
    if setter.is_some_and(|source| untrusted.contains(&source.entry.source)) {
        if let Some(Value::Object(permissions)) = effective.get_mut("permissions") {
            permissions.remove("defaultMode");
        }
    }
    effective
}

/// How a settings file read went.
pub(crate) enum FileRead {
    Absent,
    /// There but not a JSON object (TS: the file did not load).
    Failed,
    Loaded(JsonMap),
}

/// TS `ENOENT` / `ENOTDIR`: nothing there to read.
pub(crate) fn is_missing(err: &std::io::Error) -> bool {
    err.kind() == std::io::ErrorKind::NotFound
        || err.raw_os_error() == Some(if cfg!(windows) { 267 } else { 20 })
}

/// Read a settings file: empty text is `{}`; a leading BOM is skipped.
pub(crate) fn read_settings_file(path: &Path) -> FileRead {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if is_missing(&err) => return FileRead::Absent,
        Err(_) => return FileRead::Failed,
    };
    let text = text.trim_start_matches('\u{feff}');
    if text.trim().is_empty() {
        return FileRead::Loaded(JsonMap::new());
    }
    match serde_json::from_str(text) {
        Ok(Value::Object(map)) => FileRead::Loaded(map),
        _ => FileRead::Failed,
    }
}

/// TS `Qu`: the marker file name for `folder`, `sha256(path.resolve(folder))`
/// as lowercase hex.
fn checkout_marker(folder: &Path) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(folder.to_string_lossy().as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// For each key of `effective`, the source it came from: TS `BO`, the last
/// source the merge took the key from.
fn provenance(
    effective: &JsonMap,
    found: &[ResolvedSettingsSource],
) -> std::collections::HashMap<String, ProvenanceEntry> {
    effective
        .keys()
        .filter_map(|key| {
            let mut holder: Option<&ResolvedSettingsSource> = None;
            for candidate in found {
                let source = candidate.entry.source;
                let settings = &candidate.settings;
                let Some(value) = settings.get(key) else {
                    continue;
                };
                if may_set(source, key)
                    && (key != "sandbox" || sandbox_from(source, value).is_some())
                    && !holder.is_some_and(|h| loosens(key, &h.settings, source, settings))
                {
                    holder = Some(candidate);
                }
            }
            Some((key.clone(), holder?.entry.clone()))
        })
        .collect()
}

/// TS `_s`: a key's entry in the settings-key registry.
fn registry(key: &str) -> Option<&'static JsonMap> {
    super::schema::schema().doc["registry"]
        .get(key)?
        .as_object()
}

/// TS `bp` with `BL`: whether `source` may set `key`.
fn may_set(source: ResolvedSettingSource, key: &str) -> bool {
    use ResolvedSettingSource::{Flag, Managed, Project, User};
    let Some(from) = registry(key).and_then(|entry| entry.get("from")?.as_str()) else {
        return true;
    };
    match from {
        "project" => true,
        "local" => source != Project,
        "user" => matches!(source, User | Flag | Managed),
        "flag" => source == Flag,
        _ => source == Managed,
    }
}

/// TS `FO`: how strict a top-level key's value is (0 when not restrictive).
fn strictness(key: &str, settings: &JsonMap) -> usize {
    super::policy::restrictive_keys()
        .into_iter()
        .find(|(keys, _)| keys == &[key])
        .and_then(|(_, values)| {
            let value = settings.get(key)?;
            let index = values.iter().position(|v| v == value)?;
            Some(values.len() - index)
        })
        .unwrap_or(0)
}

/// TS `Tp`: `source` would loosen a key that merges to its strictest value.
fn loosens(key: &str, held: &JsonMap, source: ResolvedSettingSource, settings: &JsonMap) -> bool {
    let Some(entry) = registry(key).filter(|e| e.get("from") != Some(&"managed".into())) else {
        return false;
    };
    (entry.get("merge") == Some(&"strictest".into())
        || (entry.get("projectOnlyTightens") == Some(&Value::Bool(true))
            && source == ResolvedSettingSource::Project))
        && strictness(key, held) > strictness(key, settings)
}

/// TS `Jl` with `HO`: the part of a `sandbox` block `source` may set, or
/// `None` when nothing is left.
fn sandbox_from(source: ResolvedSettingSource, sandbox: &Value) -> Option<Value> {
    // The schema only passes an object here.
    let Value::Object(sandbox) = sandbox else {
        return Some(sandbox.clone());
    };
    let rank = |from: &str| match from {
        "project" => 0,
        "user" => 1,
        "flag" => 2,
        _ => 3,
    };
    let source_rank = match source {
        ResolvedSettingSource::Project | ResolvedSettingSource::Local => 0,
        ResolvedSettingSource::User => 1,
        ResolvedSettingSource::Flag => 2,
        _ => 3,
    };
    let allowed = |path: &str, value: &Value| {
        let Some(entry) = super::schema::schema().doc["sandboxRegistry"].get(path) else {
            return true;
        };
        source_rank >= rank(entry["from"].as_str().unwrap_or("managed"))
            || entry.get("projectMaySet").is_some_and(|v| v == value)
    };
    // lodash `pickBy` skips these keys.
    let unsafe_key = |key: &str| ["__proto__", "constructor", "prototype"].contains(&key);
    let mut out: JsonMap = sandbox
        .iter()
        .filter(|(key, value)| !unsafe_key(key) && allowed(key, value))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    for section in ["network", "filesystem", "credentials"] {
        let Some(Value::Object(members)) = out.get(section) else {
            continue;
        };
        let kept: JsonMap = members
            .iter()
            .filter(|(key, value)| !unsafe_key(key) && allowed(&format!("{section}.{key}"), value))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        if kept.is_empty() {
            out.shift_remove(section);
        } else {
            out.insert(section.into(), Value::Object(kept));
        }
    }
    (!out.is_empty()).then_some(Value::Object(out))
}

/// TS `vp`: merge one source's settings into `effective`, without the keys
/// that source may not set or would loosen; a key merged whole replaces the
/// earlier value.
fn merge_source(effective: &mut JsonMap, source: ResolvedSettingSource, settings: &JsonMap) {
    let mut taken = JsonMap::new();
    for (key, value) in settings {
        if !may_set(source, key)
            || (effective.contains_key(key) && loosens(key, effective, source, settings))
        {
            continue;
        }
        if let Some(entry) = registry(key).filter(|e| e.get("from") != Some(&"managed".into())) {
            if entry.get("merge") == Some(&"whole".into())
                || (entry.get("managedStandsAlone") == Some(&Value::Bool(true))
                    && source == ResolvedSettingSource::Managed)
            {
                effective.shift_remove(key);
            }
        }
        taken.insert(key.clone(), value.clone());
    }
    if let Some(sandbox) = taken.get("sandbox").filter(|v| truthy(v)) {
        match sandbox_from(source, sandbox) {
            Some(sandbox) => taken.insert("sandbox".into(), sandbox),
            None => taken.shift_remove("sandbox"),
        };
    }
    merge(effective, &taken);
}

/// A truthy JS value.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => false,
        Value::String(s) => !s.is_empty(),
        Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.0),
        _ => true,
    }
}

/// Deep merge with the CLI's rule (lodash `mergeWith` plus its customizer):
/// arrays concatenate without repeated scalars (`fallbackModel` is
/// replaced), `modelPicker` is replaced, `extraKnownMarketplaces`,
/// `additionalMarketplaces` and `managedMcpServers` merge one level deep
/// (TS `ur`), other objects merge
/// recursively, anything else is replaced.
pub(crate) fn merge(target: &mut JsonMap, source: &JsonMap) {
    for (key, value) in source {
        let merged = match (target.get_mut(key), value) {
            (Some(_), _) if key == "modelPicker" => value.clone(),
            (Some(Value::Array(old)), Value::Array(new)) if key != "fallbackModel" => {
                let mut items = old.clone();
                for item in new {
                    if item.is_object() || item.is_array() || !items.contains(item) {
                        items.push(item.clone());
                    }
                }
                Value::Array(items)
            }
            (Some(Value::Object(old)), Value::Object(new))
                if [
                    "extraKnownMarketplaces",
                    "additionalMarketplaces",
                    "managedMcpServers",
                ]
                .contains(&key.as_str()) =>
            {
                let mut shallow = old.clone();
                shallow.extend(new.clone());
                Value::Object(shallow)
            }
            (Some(Value::Object(old)), Value::Object(new)) => {
                let ask = asks_to_merge(key, old, new);
                merge(old, new);
                if let Some(ask) = ask {
                    old.insert("ask".into(), ask);
                }
                continue;
            }
            _ => value.clone(),
        };
        target.insert(key.clone(), merged);
    }
}

/// TS 0.3.358 `Ad`: when two `filesystem` blocks merge and either has
/// `ask`, the merged `ask` is [`merged_ask`] of the two.
pub(crate) fn asks_to_merge(key: &str, old: &JsonMap, new: &JsonMap) -> Option<Value> {
    (key == "filesystem" && (truthy_at(old, "ask") || truthy_at(new, "ask")))
        .then(|| merged_ask(&[Some(old), Some(new)]))
}

fn truthy_at(map: &JsonMap, key: &str) -> bool {
    map.get(key).is_some_and(truthy)
}

/// TS 0.3.358 `Oi`: the `ask` entries of the `filesystem` blocks, one per
/// path, except a path that a block denies (`denyRead`, `denyWrite`)
/// without asking for it there.
pub(crate) fn merged_ask(blocks: &[Option<&JsonMap>]) -> Value {
    // TS `Yd`. Blocks are normalized, so `ask` is a list of paths or objects.
    let per_path = |block: &JsonMap| -> Vec<JsonMap> {
        let Some(Value::Array(items)) = block.get("ask") else {
            return Vec::new();
        };
        items
            .iter()
            .flat_map(|item| match item {
                Value::Object(entry) => match entry.get("path") {
                    Some(Value::Array(paths)) => paths.clone(),
                    path => vec![path.cloned().unwrap_or(Value::Null)],
                }
                .into_iter()
                .map(|path| {
                    let mut one = entry.clone();
                    one.insert("path".into(), path);
                    one
                })
                .collect(),
                path => vec![[("path".to_string(), path.clone())].into_iter().collect()],
            })
            .collect()
    };
    let blocks: Vec<&JsonMap> = blocks.iter().flatten().copied().collect();
    // TS `IC`.
    let denied: Vec<&Value> = blocks
        .iter()
        .flat_map(|block| {
            let asked: Vec<Value> = per_path(block)
                .into_iter()
                .map(|e| e["path"].clone())
                .collect();
            ["denyRead", "denyWrite"]
                .into_iter()
                .filter_map(|key| block.get(key).and_then(Value::as_array))
                .flatten()
                .filter(move |path| !asked.contains(path))
                .collect::<Vec<_>>()
        })
        .collect();
    Value::Array(
        blocks
            .iter()
            .flat_map(|block| per_path(block))
            .filter(|entry| !denied.contains(&&entry["path"]))
            .map(Value::Object)
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn map(value: Value) -> JsonMap {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn merged_filesystem_asks_drop_paths_another_block_denies() {
        // Traced by hand through TS 0.3.358 `Ad`, `Oi` and `IC`.
        let mut target = map(json!({"sandbox": {"filesystem": {
            "ask": [{"path": "/a"}, {"path": "/b", "access": "write"}],
            "denyRead": ["/a", "/x"],
            "denyWrite": ["/a", "/b", "/x"],
        }}}));
        merge(
            &mut target,
            &map(json!({"sandbox": {"filesystem": {
                "ask": [{"path": "/c"}],
                "denyRead": ["/b", "/c"],
                "denyWrite": ["/c"],
            }}})),
        );
        assert_eq!(
            target["sandbox"]["filesystem"]["ask"],
            json!([{"path": "/a"}, {"path": "/c"}])
        );
    }

    #[test]
    fn merge_follows_the_cli_rule() {
        let mut target = map(json!({
            "permissions": {"allow": ["Read", "Bash"], "defaultMode": "plan"},
            "fallbackModel": ["a"],
            "modelPicker": {"options": [1]},
            "model": "x"
        }));
        merge(
            &mut target,
            &map(json!({
                "permissions": {"allow": ["Bash", "Edit"]},
                "fallbackModel": ["b"],
                "modelPicker": {"replace": true},
                "model": "y"
            })),
        );
        assert_eq!(
            Value::Object(target),
            json!({
                "permissions": {"allow": ["Read", "Bash", "Edit"], "defaultMode": "plan"},
                "fallbackModel": ["b"],
                "modelPicker": {"replace": true},
                "model": "y"
            })
        );
    }

    /// A temp HOME, project folder and managed folder.
    struct Fixture {
        dir: PathBuf,
        roots: Roots,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("sei-resolve-{}", uuid::Uuid::new_v4()));
            let home = dir.join("home");
            let roots = Roots {
                config_home: home.join(".claude"),
                home,
                policy: PolicyRoots {
                    managed_dir: dir.join("managed"),
                    plists: Vec::new(),
                    wsl: None,
                },
            };
            Self { dir, roots }
        }

        fn write(&self, relative: &str, text: &str) -> PathBuf {
            let path = self.dir.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
            path
        }

        async fn resolve(&self, options: ResolveSettingsOptions) -> ResolvedSettings {
            let options = ResolveSettingsOptions {
                cwd: options
                    .cwd
                    .or_else(|| Some(self.dir.join("repo").to_string_lossy().into_owned())),
                ..options
            };
            resolve_with(options, &self.roots).await.unwrap()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn checkout_marker_is_the_sha256_hex_of_the_folder() {
        // `printf %s /repo/sub | shasum -a 256`
        assert_eq!(
            checkout_marker(Path::new("/repo/sub")),
            "c29043253e049200f6b0ab8440a10c818ee897ddfbc5fc010ee01cbdaed98937"
        );
    }

    #[tokio::test]
    async fn file_tiers_follow_precedence_and_per_source_filtering() {
        let fx = Fixture::new();
        fx.write(
            "home/.claude/settings.json",
            r#"{"model":"user","env":{"U":"1"},"defaultMode":"manual"}"#,
        );
        fx.write(
            "repo/.claude/settings.json",
            r#"{"model":"project","deniedModels":["x"],"permissions":{"defaultMode":"acceptEdits"}}"#,
        );
        fx.write("repo/.claude/settings.local.json", r#"{"model":"local"}"#);
        let all = fx.resolve(ResolveSettingsOptions::default()).await;
        assert_eq!(all.effective["model"], "local");
        assert_eq!(all.provenance["model"].source, ResolvedSettingSource::Local);
        assert_eq!(all.provenance["env"].source, ResolvedSettingSource::User);
        // Managed-only keys never come from a file tier.
        assert!(!all.effective.contains_key("deniedModels"));
        // A user tier's top-level `manual` mode reads as permissions.defaultMode.
        assert_eq!(
            all.sources[0].settings["permissions"],
            json!({"defaultMode": "default"})
        );
        assert_eq!(all.effective["permissions"]["defaultMode"], "acceptEdits");
        assert_eq!(all.machine_policy.did_not_load, []);
        // acceptEdits from the project tier is dropped by the trust filter.
        let filtered = filter_escalating_default_mode(&all);
        assert_eq!(filtered["permissions"], json!({}));

        let project_only = fx
            .resolve(ResolveSettingsOptions {
                setting_sources: Some(vec![SettingSource::Project]),
                ..Default::default()
            })
            .await;
        assert_eq!(project_only.effective["model"], "project");
        assert_eq!(project_only.sources.len(), 1);
        let none = fx
            .resolve(ResolveSettingsOptions {
                setting_sources: Some(vec![]),
                ..Default::default()
            })
            .await;
        assert!(none.effective.is_empty() && none.sources.is_empty());
    }

    #[tokio::test]
    async fn the_key_registry_decides_which_tier_sets_a_key_and_how() {
        // Expected values from TS 0.3.353 `vp` and `BO` on the same files.
        let fx = Fixture::new();
        fx.write(
            "home/.claude/settings.json",
            r#"{"model":"user","disableArtifact":true,"fallbackModel":["a"],
                "sandbox":{"network":{"strictAllowlist":true},"credentials":{"preset":"standard"}}}"#,
        );
        fx.write(
            "repo/.claude/settings.json",
            r#"{"model":"project","disableArtifact":false,"fallbackModel":["b"],
                "sandbox":{"network":{"strictAllowlist":false,"allowedDomains":["p.com"]},
                           "credentials":{"preset":"none"}}}"#,
        );
        fx.write(
            "repo/.claude/settings.local.json",
            r#"{"disableAllHooks":false,"sandbox":{"credentials":{"preset":"standard"}}}"#,
        );
        let resolved = fx.resolve(ResolveSettingsOptions::default()).await;
        // A strictest key does not loosen, a whole key replaces, and a
        // project may set a user-only sandbox key only to its strict value.
        assert_eq!(
            Value::Object(resolved.effective.clone()),
            json!({
                "model": "project",
                "disableArtifact": true,
                "sandbox": {
                    "network": {"strictAllowlist": true, "allowedDomains": ["p.com"]},
                    "credentials": {"preset": "standard"},
                },
                "fallbackModel": ["b"],
                "disableAllHooks": false,
            })
        );
        let source = |key: &str| resolved.provenance[key].source;
        assert_eq!(source("model"), ResolvedSettingSource::Project);
        assert_eq!(source("disableArtifact"), ResolvedSettingSource::User);
        assert_eq!(source("sandbox"), ResolvedSettingSource::Local);
        assert_eq!(source("fallbackModel"), ResolvedSettingSource::Project);
    }

    #[tokio::test]
    async fn a_file_that_is_not_a_json_object_is_skipped() {
        let fx = Fixture::new();
        fx.write("repo/.claude/settings.json", r#"{"model": "#);
        fx.write("repo/.claude/settings.local.json", "[1]");
        fx.write("home/.claude/settings.json", "\u{feff}{\"model\":\"user\"}");
        let resolved = fx.resolve(ResolveSettingsOptions::default()).await;
        assert_eq!(resolved.effective["model"], "user");
        assert_eq!(resolved.sources.len(), 1);
    }

    #[tokio::test]
    async fn a_file_that_fails_the_settings_schema_does_not_load() {
        let fx = Fixture::new();
        fx.write("home/.claude/settings.json", r#"{"model":"user"}"#);
        fx.write("repo/.claude/settings.json", r#"{"model":5}"#);
        fx.write(
            "repo/.claude/settings.local.json",
            r#"{"effortLevel":"huge","attribution":true,"custom":1}"#,
        );
        let resolved = fx.resolve(ResolveSettingsOptions::default()).await;
        assert_eq!(resolved.effective["model"], "user");
        // A field the schema catches is dropped; transforms apply; unknown
        // keys pass.
        assert_eq!(
            Value::Object(resolved.sources[1].settings.clone()),
            json!({"attribution": {}, "custom": 1})
        );
    }

    #[tokio::test]
    async fn a_remembered_checkout_root_adds_only_its_local_restrictions() {
        let fx = Fixture::new();
        fx.write("repo/.git/HEAD", "ref: refs/heads/main\n");
        fx.write(
            "repo/.claude/settings.local.json",
            r#"{"model":"root","permissions":{"deny":["Bash"],"allow":["Edit"]},
                "sandbox":{"enabled":true,"network":{"allowedDomains":["a.com"]},
                           "filesystem":{"allowRead":["/r"],"deny":["/r",{"path":"/w","access":"write"}]}}}"#,
        );
        fx.write(
            "repo/sub/.claude/settings.local.json",
            r#"{"permissions":{"deny":["Read"]}}"#,
        );
        let sub = normalize(&fx.dir.join("repo/sub"));
        fx.write(
            &format!(
                "home/.claude/state/settings-checkout/{}",
                checkout_marker(&sub)
            ),
            "1",
        );
        let resolved = fx
            .resolve(ResolveSettingsOptions {
                cwd: Some(sub.to_string_lossy().into_owned()),
                ..Default::default()
            })
            .await;
        assert_eq!(
            resolved.effective["permissions"],
            json!({"deny": ["Read", "Bash"]})
        );
        assert_eq!(
            resolved.effective["sandbox"],
            // TS 0.3.353 `Hv`: beside an allowRead, the read denies stay out.
            json!({"filesystem": {"denyWrite": ["/r", "/w"]}, "enabled": true,
                   "autoAllowBashIfSandboxed": false})
        );
        assert!(!resolved.effective.contains_key("model"));
        // The checkout root's file is not a source of its own.
        assert_eq!(resolved.sources.len(), 1);

        // A marker that is not a bare level count is ignored.
        fx.write(
            &format!(
                "home/.claude/state/settings-checkout/{}",
                checkout_marker(&sub)
            ),
            "1\n",
        );
        let resolved = fx
            .resolve(ResolveSettingsOptions {
                cwd: Some(sub.to_string_lossy().into_owned()),
                ..Default::default()
            })
            .await;
        assert_eq!(resolved.effective["permissions"], json!({"deny": ["Read"]}));
    }

    #[tokio::test]
    async fn managed_documents_read_with_the_policy_tolerant_schema() {
        let fx = Fixture::new();
        fx.write(
            "managed/managed-settings.json",
            r#"{"model":5,"allowManagedHooksOnly":"yes","availableModels":["a",3],
                "permissions":{"defaultMode":"plan","deny":[5],"allow":["Bash"]},
                "sandbox":{"credentials":{"awsPairs":[
                    {"accessKeyIdVar":"AWS_ACCESS_KEY_ID","secretAccessKeyVar":"bad-name"}]}}}"#,
        );
        // A substitute does not displace the mode an earlier file set.
        fx.write(
            "managed/managed-settings.d/10-a.json",
            r#"{"permissions":{"defaultMode":"bogus"}}"#,
        );
        let resolved = fx.resolve(ResolveSettingsOptions::default()).await;
        let effective = &resolved.effective;
        // A field that fails is dropped, a lock reads as its restrictive
        // value, and a list keeps its valid entries.
        assert!(!effective.contains_key("model"));
        assert_eq!(effective["allowManagedHooksOnly"], true);
        assert_eq!(effective["availableModels"], json!(["a"]));
        // An unreadable deny list withholds the block's grants.
        assert_eq!(effective["permissions"]["defaultMode"], "plan");
        assert!(effective["permissions"].get("allow").is_none());
        // An unreadable AWS pair keeps its AWS name out of implicit pairing.
        let pair = &effective["sandbox"]["credentials"]["awsPairs"][0];
        assert_eq!(pair["accessKeyIdVar"], "AWS_ACCESS_KEY_ID");
        assert!(pair["secretAccessKeyVar"]
            .as_str()
            .unwrap()
            .starts_with("_INVALID_PAIR_SECRET_ACCESS_KEY_"));
    }

    #[tokio::test]
    async fn a_document_of_substitutes_only_binds_beside_the_next_source() {
        let fx = Fixture::new();
        fx.write("managed/managed-settings.json", r#"{"model":"file"}"#);
        let resolved = fx
            .resolve(ResolveSettingsOptions {
                server_managed_settings: Some(map(json!({"allowManagedHooksOnly": "yes"}))),
                ..Default::default()
            })
            .await;
        assert_eq!(resolved.effective["model"], "file");
        assert_eq!(resolved.effective["allowManagedHooksOnly"], true);
    }

    #[tokio::test]
    async fn managed_files_drop_ins_and_first_wins() {
        let fx = Fixture::new();
        fx.write(
            "repo/.claude/settings.json",
            r#"{"model":"project","cleanupPeriodDays":10}"#,
        );
        fx.write(
            "managed/managed-settings.json",
            r#"{"model":"file","permissions":{"deny":["A"]},"cleanupPeriodDays":60,"deniedModels":["opus"]}"#,
        );
        fx.write(
            "managed/managed-settings.d/20-b.json",
            r#"{"permissions":{"deny":["C"]}}"#,
        );
        fx.write(
            "managed/managed-settings.d/10-a.json",
            r#"{"permissions":{"deny":["B"]}}"#,
        );
        fx.write(
            "managed/managed-settings.d/.hidden.json",
            r#"{"model":"hidden"}"#,
        );
        let file = fx.resolve(ResolveSettingsOptions::default()).await;
        assert_eq!(file.effective["model"], "file");
        assert_eq!(
            file.effective["permissions"]["deny"],
            json!(["A", "B", "C"])
        );
        assert_eq!(file.effective["deniedModels"], json!(["opus"]));
        assert_eq!(
            file.provenance["model"].policy_origin.as_deref(),
            Some("file")
        );
        assert_eq!(file.sources.last().unwrap().entry.path, None);

        // Server-managed settings win whole: the file's keys do not apply,
        // but its longer retention does.
        let remote = fx
            .resolve(ResolveSettingsOptions {
                server_managed_settings: Some(map(json!({"model": "remote", "env": {"R": "1"}}))),
                ..Default::default()
            })
            .await;
        assert_eq!(remote.effective["model"], "remote");
        assert!(!remote.effective.contains_key("permissions"));
        assert!(!remote.effective.contains_key("deniedModels"));
        assert_eq!(remote.effective["cleanupPeriodDays"], 60);
        assert_eq!(
            remote.provenance["model"].policy_origin.as_deref(),
            Some("remote")
        );

        // A server document that loses still binds its restrictive keys.
        let lost = fx
            .resolve(ResolveSettingsOptions {
                server_managed_settings: Some(map(json!({"disableLocalMcpServers": true}))),
                ..Default::default()
            })
            .await;
        assert_eq!(lost.effective["model"], "file");
        assert_eq!(lost.effective["disableLocalMcpServers"], true);
        assert_eq!(
            lost.provenance["disableLocalMcpServers"]
                .policy_origin
                .as_deref(),
            Some("file")
        );

        // A drop-in that is not JSON is skipped and reported.
        fx.write("managed/managed-settings.d/30-bad.json", "{oops");
        let failed = fx.resolve(ResolveSettingsOptions::default()).await;
        assert_eq!(
            failed.effective["permissions"]["deny"],
            json!(["A", "B", "C"])
        );
        assert_eq!(
            failed.machine_policy.did_not_load,
            [MachinePolicySource::File]
        );
        assert_eq!(
            serde_json::to_value(&failed.machine_policy).unwrap(),
            json!({"didNotLoad": ["file"]})
        );
        assert_eq!(
            serde_json::to_value(&file.machine_policy).unwrap(),
            json!({"didNotLoad": false})
        );
    }

    #[tokio::test]
    async fn managed_sources_merge_when_the_top_source_says_so() {
        let fx = Fixture::new();
        fx.write(
            "managed/managed-settings.json",
            r#"{"model":"file","permissions":{"deny":["B"],"defaultMode":"plan"},
                "allowManagedHooksOnly":true,"disableAllHooks":false,
                "apiKeyHelper":"/bin/key","modelOverrides":{"a":"b"},
                "sandbox":{"credentials":{"awsPairs":[{"accessKeyIdVar":"AWS_ACCESS_KEY_ID",
                    "secretAccessKeyVar":"AWS_SECRET_ACCESS_KEY","sessionTokenVar":"AWS_SESSION_TOKEN"}]}}}"#,
        );
        let top = map(json!({
            "managedSourcesBehavior": "merge",
            "model": "remote",
            "permissions": {"deny": ["A"]},
            "sandbox": {"credentials": {"awsPairs": [
                {"accessKeyIdVar": "MY_KEY", "secretAccessKeyVar": "AWS_SECRET_ACCESS_KEY"}
            ]}}
        }));
        let merged = fx
            .resolve(ResolveSettingsOptions {
                server_managed_settings: Some(top.clone()),
                ..Default::default()
            })
            .await;
        assert_eq!(
            Value::Object(merged.effective.clone()),
            json!({
                "model": "remote",
                "permissions": {"deny": ["A", "B"]},
                "allowManagedHooksOnly": true,
                "modelOverrides": {"a": "b"},
                // TS `VO`: the lower tier's AWS names stay suppressed.
                "sandbox": {"credentials": {"awsPairs": [
                    {"accessKeyIdVar": "MY_KEY", "secretAccessKeyVar": "AWS_SECRET_ACCESS_KEY"},
                    {"accessKeyIdVar": "AWS_ACCESS_KEY_ID", "secretAccessKeyVar": "_PARENT_PAIR_SUPPRESSOR_1_"},
                    {"accessKeyIdVar": "AWS_SESSION_TOKEN", "secretAccessKeyVar": "_PARENT_PAIR_SUPPRESSOR_2_"}
                ]}}
            })
        );
        assert_eq!(
            merged.provenance["model"].policy_origin.as_deref(),
            Some("remote")
        );

        // Without the switch the top source wins whole.
        let mut first_wins = top;
        first_wins.remove("managedSourcesBehavior");
        let alone = fx
            .resolve(ResolveSettingsOptions {
                server_managed_settings: Some(first_wins),
                ..Default::default()
            })
            .await;
        assert_eq!(alone.effective["permissions"], json!({"deny": ["A"]}));
        assert!(!alone.effective.contains_key("allowManagedHooksOnly"));
    }

    #[tokio::test]
    async fn host_managed_settings_yield_to_an_admin_unless_it_merges() {
        let fx = Fixture::new();
        let host = map(json!({"model": "host", "permissions": {"deny": ["Bash"]}}));
        let alone = fx
            .resolve(ResolveSettingsOptions {
                managed_settings: Some(host.clone()),
                ..Default::default()
            })
            .await;
        assert_eq!(
            Value::Object(alone.effective.clone()),
            json!({"permissions": {"deny": ["Bash"]}})
        );
        assert_eq!(
            alone.provenance["permissions"].policy_origin.as_deref(),
            Some("parent")
        );

        fx.write(
            "managed/managed-settings.json",
            r#"{"permissions":{"deny":["Edit"]}}"#,
        );
        let shut_out = fx
            .resolve(ResolveSettingsOptions {
                managed_settings: Some(host.clone()),
                ..Default::default()
            })
            .await;
        assert_eq!(shut_out.effective["permissions"], json!({"deny": ["Edit"]}));

        fx.write(
            "managed/managed-settings.json",
            r#"{"parentSettingsBehavior":"merge","permissions":{"deny":["Edit"]}}"#,
        );
        let merged = fx
            .resolve(ResolveSettingsOptions {
                managed_settings: Some(host),
                ..Default::default()
            })
            .await;
        assert_eq!(
            merged.effective["permissions"],
            json!({"deny": ["Bash", "Edit"]})
        );
        assert_eq!(
            merged.provenance["permissions"].policy_origin.as_deref(),
            Some("file")
        );
    }

    #[tokio::test]
    async fn an_override_replaces_the_machine_policy() {
        let fx = Fixture::new();
        fx.write("managed/managed-settings.json", r#"{"model":"machine"}"#);
        fx.write("managed/managed-settings.d/bad.json", "nope");
        let resolved = fx
            .resolve(ResolveSettingsOptions {
                server_managed_settings: Some(map(json!({"model": "remote"}))),
                managed_settings_override: Some(map(json!({
                    "model": "override",
                    "cleanupPeriodDays": 1,
                    "policyHelper": {"path": "/bin/x"}
                }))),
                managed_settings: Some(map(json!({"permissions": {"deny": ["Bash"]}}))),
                ..Default::default()
            })
            .await;
        assert_eq!(resolved.effective["model"], "override");
        assert!(!resolved.effective.contains_key("cleanupPeriodDays"));
        assert!(!resolved.effective.contains_key("policyHelper"));
        // The host's settings combine as under a `merge` file.
        assert_eq!(resolved.effective["permissions"], json!({"deny": ["Bash"]}));
        assert_eq!(
            resolved.provenance["model"].policy_origin.as_deref(),
            Some("file")
        );
        assert_eq!(resolved.machine_policy.did_not_load, []);
        assert_eq!(
            resolved.managed_settings_override,
            Some(ManagedSettingsOverrideReport {
                ignored: vec!["cleanupPeriodDays".into()],
                refused: vec!["policyHelper".into()],
            })
        );
    }

    /// A WSL host whose fake `reg.exe` answers with `hklm` / `hkcu`.
    #[cfg(unix)]
    fn wsl_fixture(hklm: Option<&str>, hkcu: Option<&str>) -> Fixture {
        use std::os::unix::fs::PermissionsExt;
        let mut fx = Fixture::new();
        let answer = |hive: &str, text: Option<&str>| {
            match text {
            Some(text) => format!(
                "{hive}*) printf '\\r\\n{hive}\\\\SOFTWARE\\\\Policies\\\\ClaudeCode\\r\\n    Settings    REG_SZ    %s\\r\\n' '{text}' ;;\n"
            ),
            None => format!("{hive}*) exit 1 ;;\n"),
        }
        };
        let script = format!(
            "#!/bin/sh\ncase \"$2\" in\n{}{}esac\n",
            answer("HKLM", hklm),
            answer("HKCU", hkcu)
        );
        let reg_exe = fx.write("windows/reg.exe", &script);
        std::fs::set_permissions(&reg_exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        fx.roots.policy.wsl = Some(super::super::policy::WslRoots {
            reg_exe,
            windows_dir: fx.dir.join("windows/ClaudeCode"),
        });
        fx
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn wsl_inherits_windows_policy_only_when_an_admin_opts_in() {
        // Not opted in: HKLM and HKCU are ignored, /etc/claude-code applies.
        let fx = wsl_fixture(Some(r#"{"model":"hklm"}"#), Some(r#"{"model":"hkcu"}"#));
        fx.write("managed/managed-settings.json", r#"{"model":"linux"}"#);
        let ignored = fx.resolve(ResolveSettingsOptions::default()).await;
        assert_eq!(ignored.effective["model"], "linux");

        // HKLM opts in: it applies as the registry tier.
        let fx = wsl_fixture(
            Some(r#"{"model":"hklm","wslInheritsWindowsSettings":true}"#),
            None,
        );
        fx.write("managed/managed-settings.json", r#"{"model":"linux"}"#);
        let hklm = fx.resolve(ResolveSettingsOptions::default()).await;
        assert_eq!(hklm.effective["model"], "hklm");
        assert_eq!(
            hklm.provenance["model"].policy_origin.as_deref(),
            Some("hklm")
        );

        // The Windows folder opts in: it replaces /etc/claude-code.
        let fx = wsl_fixture(None, None);
        fx.write("managed/managed-settings.json", r#"{"model":"linux"}"#);
        fx.write(
            "windows/ClaudeCode/managed-settings.json",
            r#"{"model":"windows","wslInheritsWindowsSettings":true}"#,
        );
        let folder = fx.resolve(ResolveSettingsOptions::default()).await;
        assert_eq!(folder.effective["model"], "windows");

        // Opted in with no admin policy: HKCU applies when it opts in too.
        let fx = wsl_fixture(
            Some(r#"{"wslInheritsWindowsSettings":true}"#),
            Some(r#"{"model":"hkcu","wslInheritsWindowsSettings":true}"#),
        );
        let user = fx.resolve(ResolveSettingsOptions::default()).await;
        assert_eq!(user.effective["model"], "hkcu");
        assert_eq!(
            user.provenance["model"].policy_origin.as_deref(),
            Some("hkcu")
        );

        // An opt-in that cannot be read never reads /etc/claude-code (fail
        // closed); the Windows folder's policy still applies.
        let fx = wsl_fixture(Some(r#"{"wslInheritsWindowsSettings":"maybe"}"#), None);
        fx.write("managed/managed-settings.json", r#"{"model":"linux"}"#);
        let closed = fx.resolve(ResolveSettingsOptions::default()).await;
        assert!(!closed.effective.contains_key("model"));
        fx.write(
            "windows/ClaudeCode/managed-settings.json",
            r#"{"model":"windows"}"#,
        );
        let windows = fx.resolve(ResolveSettingsOptions::default()).await;
        assert_eq!(windows.effective["model"], "windows");

        // A broken HKLM value is reported as the registry, and no managed
        // file is read beneath it.
        let fx = wsl_fixture(Some("{oops"), None);
        fx.write("managed/managed-settings.json", r#"{"model":"linux"}"#);
        super::super::policy::expire_mdm_cache(&fx.roots.policy).await;
        let broken = fx.resolve(ResolveSettingsOptions::default()).await;
        assert_eq!(
            broken.machine_policy.did_not_load,
            [MachinePolicySource::Registry]
        );
        assert!(!broken.effective.contains_key("model"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn mdm_documents_are_named_by_the_source_read() {
        // TS `sd` names each MDM document by the registry key or plist it
        // read; `lu` seeds an unreadable AWS pair's placeholder with the
        // name's FNV-1a hash (hashes from node, on TS's own expression).
        let pair = r#""sandbox":{"credentials":{"awsPairs":[{"accessKeyIdVar":"AWS_ACCESS_KEY_ID","secretAccessKeyVar":"bad-name"}]}}"#;
        let secret = |resolved: &ResolvedSettings| {
            resolved.effective["sandbox"]["credentials"]["awsPairs"][0]["secretAccessKeyVar"]
                .as_str()
                .unwrap()
                .to_string()
        };
        let opted = format!(r#"{{"wslInheritsWindowsSettings":true,{pair}}}"#);
        let hklm = wsl_fixture(Some(&opted), None)
            .resolve(ResolveSettingsOptions::default())
            .await;
        // `Registry: HKLM\SOFTWARE\Policies\ClaudeCode\Settings`
        assert_eq!(secret(&hklm), "_INVALID_PAIR_SECRET_ACCESS_KEY_EA933797_1_");
        let hkcu = wsl_fixture(Some(r#"{"wslInheritsWindowsSettings":true}"#), Some(&opted))
            .resolve(ResolveSettingsOptions::default())
            .await;
        // `Registry: HKCU\SOFTWARE\Policies\ClaudeCode\Settings`
        assert_eq!(secret(&hkcu), "_INVALID_PAIR_SECRET_ACCESS_KEY_880AEA90_1_");
        #[cfg(target_os = "macos")]
        for (user_profile, hash) in [(true, "A51038CF"), (false, "5809BB9F")] {
            // `per-user managed preferences`, `device-level managed preferences`
            let mut fx = Fixture::new();
            let plist = |name: &str| {
                fx.write(
                    name,
                    &format!(
                        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>Settings</key><string>{{{}}}</string></dict></plist>"#,
                        pair.replace('"', "&quot;")
                    ),
                )
            };
            let device = plist("prefs/device.plist");
            let user = fx.dir.join("prefs/user.plist");
            if user_profile {
                plist("prefs/user.plist");
            }
            fx.roots.policy.plists = vec![user, device];
            let resolved = fx.resolve(ResolveSettingsOptions::default()).await;
            assert_eq!(
                secret(&resolved),
                format!("_INVALID_PAIR_SECRET_ACCESS_KEY_{hash}_1_")
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_managed_profile_is_read_with_plutil() {
        let mut fx = Fixture::new();
        let plist = fx.write(
            "prefs/com.anthropic.claudecode.plist",
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>model</key><string>mdm</string></dict></plist>"#,
        );
        fx.write("managed/managed-settings.json", r#"{"model":"file"}"#);
        fx.roots.policy.plists = vec![plist.clone()];
        let resolved = fx.resolve(ResolveSettingsOptions::default()).await;
        assert_eq!(resolved.effective["model"], "mdm");
        assert_eq!(
            resolved.provenance["model"].policy_origin.as_deref(),
            Some("plist")
        );

        // TS keeps a reading for 30 minutes, and a later read that fails
        // leaves an answered one as it was.
        std::fs::write(&plist, "not a plist").unwrap();
        let cached = fx.resolve(ResolveSettingsOptions::default()).await;
        assert_eq!(cached.effective["model"], "mdm");
        super::super::policy::expire_mdm_cache(&fx.roots.policy).await;
        let kept = fx.resolve(ResolveSettingsOptions::default()).await;
        assert_eq!(kept.effective["model"], "mdm");
        assert_eq!(kept.machine_policy.did_not_load, []);

        // A profile that never loaded is named.
        let mut fresh = Fixture::new();
        let broken = fresh.write("prefs/com.anthropic.claudecode.plist", "not a plist");
        fresh.write("managed/managed-settings.json", r#"{"model":"file"}"#);
        fresh.roots.policy.plists = vec![broken];
        let broken = fresh.resolve(ResolveSettingsOptions::default()).await;
        assert_eq!(broken.effective["model"], "file");
        assert_eq!(
            broken.machine_policy.did_not_load,
            [MachinePolicySource::Profile]
        );
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_profile_plutil_rejects_ends_the_walk_unless_it_lints() {
        // TS `bl`: a plist `plutil` cannot convert is linted. One that lints
        // (a date value) is unconvertible: no answer, and the walk goes on
        // to the device-level profile. One that does not lint is read as an
        // empty document: it did not load, and the walk ends there.
        let plist = |body: &str| {
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>{body}</dict></plist>"#
            )
        };
        let device = plist("<key>model</key><string>device</string>");
        for (user, model, failed) in [
            (
                plist("<key>d</key><date>2020-01-01T00:00:00Z</date>"),
                "device",
                true,
            ),
            ("not a plist".to_string(), "file", true),
        ] {
            let mut fx = Fixture::new();
            let user = fx.write("prefs/user.plist", &user);
            let device = fx.write("prefs/device.plist", &device);
            fx.write("managed/managed-settings.json", r#"{"model":"file"}"#);
            fx.roots.policy.plists = vec![user, device];
            let resolved = fx.resolve(ResolveSettingsOptions::default()).await;
            assert_eq!(resolved.effective["model"], model);
            assert_eq!(
                resolved.machine_policy.did_not_load == [MachinePolicySource::Profile],
                failed
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_profile_found_gone_is_dropped_once_a_second_read_agrees() {
        let mut fx = Fixture::new();
        let plist = fx.write(
            "prefs/com.anthropic.claudecode.plist",
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>model</key><string>mdm</string></dict></plist>"#,
        );
        fx.roots.policy.plists = vec![plist.clone()];
        let first = fx.resolve(ResolveSettingsOptions::default()).await;
        assert_eq!(first.effective["model"], "mdm");
        std::fs::remove_file(&plist).unwrap();
        super::super::policy::expire_mdm_cache(&fx.roots.policy).await;
        let once = fx.resolve(ResolveSettingsOptions::default()).await;
        assert_eq!(once.effective["model"], "mdm");
        super::super::policy::expire_mdm_cache(&fx.roots.policy).await;
        let twice = fx.resolve(ResolveSettingsOptions::default()).await;
        assert!(!twice.effective.contains_key("model"));
    }
}
