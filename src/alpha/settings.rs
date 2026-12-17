//! `resolveSettings` and `filterEscalatingDefaultMode`.

use crate::error::Result;
use crate::types::SettingSource;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

type JsonMap = serde_json::Map<String, Value>;

/// Source of an effective setting (TS `ResolvedSettingSource`): the
/// filesystem tiers, `managed` (the policy tier) or `flag`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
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
pub struct ResolvedSettingsSource {
    #[serde(flatten)]
    pub entry: ProvenanceEntry,
    pub settings: JsonMap,
}

/// What [`resolve_settings`] returns (TS `ResolvedSettings`, without the
/// optional `machinePolicy`, which an SDK that predates it leaves out).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResolvedSettings {
    /// Merged settings after applying every source in precedence order.
    pub effective: JsonMap,
    /// For each top-level key of `effective`, the source that supplied it.
    pub provenance: std::collections::HashMap<String, ProvenanceEntry>,
    /// Each source's raw settings, low to high precedence.
    pub sources: Vec<ResolvedSettingsSource>,
}

/// Options for [`resolve_settings`] (TS `ResolveSettingsOptions`).
#[derive(Debug, Clone, Default)]
pub struct ResolveSettingsOptions {
    /// Folder whose project and local settings are read; default: the
    /// current directory.
    pub cwd: Option<String>,
    /// Filesystem sources to read; `None` reads all three. The managed tier
    /// is read either way.
    pub setting_sources: Option<Vec<SettingSource>>,
    /// A server-managed settings payload: it takes the policy tier's place
    /// (origin `remote`), as TS.
    pub server_managed_settings: Option<JsonMap>,
}

/// Alpha (TS `@alpha`): resolve the effective Claude Code settings without
/// spawning the CLI (TS `resolveSettings`). Reports the raw cascade, not a
/// security decision; pass the result through
/// [`filter_escalating_default_mode`] before acting on
/// `permissions.defaultMode`.
///
/// shortcut: reads the files and merges them with the CLI's merge rule, but
/// not MDM (plist, registry), the remote-settings cache, `policyHelper`,
/// the `managedSettings` / `managedSettingsOverride` options, settings
/// validation, git-root local settings or per-source key filtering; port the
/// CLI engine when a caller needs those.
pub async fn resolve_settings(options: ResolveSettingsOptions) -> Result<ResolvedSettings> {
    let cwd = std::path::absolute(options.cwd.as_deref().unwrap_or("."))?;
    let sources = options.setting_sources.unwrap_or_else(|| {
        vec![
            SettingSource::User,
            SettingSource::Project,
            SettingSource::Local,
        ]
    });
    let mut found: Vec<ResolvedSettingsSource> = Vec::new();
    let tiers = [
        (
            SettingSource::User,
            ResolvedSettingSource::User,
            crate::sessions::paths::claude_config_home_dir().join("settings.json"),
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
    for (tier, source, path) in tiers {
        if !sources.contains(&tier) {
            continue;
        }
        if let Some(settings) = read_settings(&path) {
            found.push(ResolvedSettingsSource {
                entry: ProvenanceEntry {
                    source,
                    path: Some(path.to_string_lossy().into_owned()),
                    policy_origin: None,
                },
                settings,
            });
        }
    }
    let policy = match options.server_managed_settings {
        Some(settings) if !settings.is_empty() => Some((settings, "remote")),
        _ => managed_file_settings(&managed_dir()).map(|settings| (settings, "file")),
    };
    if let Some((settings, origin)) = policy {
        found.push(ResolvedSettingsSource {
            entry: ProvenanceEntry {
                source: ResolvedSettingSource::Managed,
                path: None,
                policy_origin: Some(origin.to_string()),
            },
            settings,
        });
    }

    let mut effective = JsonMap::new();
    for source in &found {
        merge(&mut effective, &source.settings);
    }
    let provenance = effective
        .keys()
        .filter_map(|key| {
            let source = found.iter().rev().find(|s| s.settings.contains_key(key))?;
            Some((key.clone(), source.entry.clone()))
        })
        .collect();
    Ok(ResolvedSettings {
        effective,
        provenance,
        sources: found,
    })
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

/// A settings file's object, or `None` when it is missing, unreadable, not
/// JSON or empty (the CLI skips such a file too).
fn read_settings(path: &Path) -> Option<JsonMap> {
    let text = std::fs::read_to_string(path).ok()?;
    match serde_json::from_str(&text).ok()? {
        Value::Object(map) if !map.is_empty() => Some(map),
        _ => None,
    }
}

fn managed_dir() -> PathBuf {
    PathBuf::from(if cfg!(target_os = "macos") {
        "/Library/Application Support/ClaudeCode"
    } else if cfg!(windows) {
        "C:\\Program Files\\ClaudeCode"
    } else {
        "/etc/claude-code"
    })
}

/// `managed-settings.json`, then each `managed-settings.d/*.json` drop-in in
/// name order, merged.
fn managed_file_settings(dir: &Path) -> Option<JsonMap> {
    let mut files = vec![dir.join("managed-settings.json")];
    if let Ok(entries) = std::fs::read_dir(dir.join("managed-settings.d")) {
        let mut drop_ins: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
            .collect();
        drop_ins.sort();
        files.extend(drop_ins);
    }
    let mut merged = JsonMap::new();
    for settings in files.iter().filter_map(|path| read_settings(path)) {
        merge(&mut merged, &settings);
    }
    (!merged.is_empty()).then_some(merged)
}

/// Deep merge with the CLI's rule (lodash `mergeWith` plus its customizer):
/// arrays concatenate without repeated scalars (`fallbackModel` is
/// replaced), `modelPicker` is replaced, `extraKnownMarketplaces` and
/// `managedMcpServers` merge one level deep, other objects merge
/// recursively, anything else is replaced.
fn merge(target: &mut JsonMap, source: &JsonMap) {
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
                if key == "extraKnownMarketplaces" || key == "managedMcpServers" =>
            {
                let mut shallow = old.clone();
                shallow.extend(new.clone());
                Value::Object(shallow)
            }
            (Some(Value::Object(old)), Value::Object(new)) => {
                merge(old, new);
                continue;
            }
            _ => value.clone(),
        };
        target.insert(key.clone(), merged);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn map(value: Value) -> JsonMap {
        value.as_object().unwrap().clone()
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

    #[tokio::test]
    async fn resolves_project_and_local_with_provenance() {
        let dir = std::env::temp_dir().join(format!("sei-resolve-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join(".claude")).unwrap();
        std::fs::write(
            dir.join(".claude/settings.json"),
            r#"{"model":"a","permissions":{"defaultMode":"acceptEdits"}}"#,
        )
        .unwrap();
        std::fs::write(dir.join(".claude/settings.local.json"), r#"{"model":"b"}"#).unwrap();
        let resolved = resolve_settings(ResolveSettingsOptions {
            cwd: Some(dir.to_string_lossy().into_owned()),
            setting_sources: Some(vec![SettingSource::Project, SettingSource::Local]),
            server_managed_settings: Some(map(json!({"cleanupPeriodDays": 7}))),
        })
        .await
        .unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(resolved.effective["model"], "b");
        assert_eq!(
            resolved.provenance["model"].source,
            ResolvedSettingSource::Local
        );
        assert_eq!(
            resolved.provenance["cleanupPeriodDays"]
                .policy_origin
                .as_deref(),
            Some("remote")
        );
        assert_eq!(resolved.sources.len(), 3);
        // acceptEdits from the project tier is dropped; the rest stays.
        let filtered = filter_escalating_default_mode(&resolved);
        assert_eq!(filtered["permissions"], json!({}));
        assert_eq!(filtered["model"], "b");
    }
}
