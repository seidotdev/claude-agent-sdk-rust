//! The CLI's policy-tolerant parse of a managed settings document (TS
//! `policyTolerantSettingsSchema`, `lu`, as `_k` and `Qi(…, true)` run it on
//! managed files, MDM documents, server-managed settings and a host's
//! `managedSettings`).
//!
//! It reuses the settings schema in `settings_schema.json`, field by field:
//! a field that fails is dropped, or read as its restrictive value when it
//! is a lock, and a list keeps its valid entries, so a managed document
//! always loads. The wrapper is code in the bundle (closures over the
//! document), not schema data, so it is ported here by hand.

use super::schema::{
    depth_cut, field, find, js_regex_source, optional_in, optional_out, parse, sanitize, schema,
};
use super::settings::JsonMap;
use serde_json::{json, Value};
use std::collections::HashSet;

/// Keys that do not count as policy content (TS `qo`).
const NOT_CONTENT: [&str; 2] = ["managedSourcesBehavior", "wslInheritsWindowsSettings"];
/// The AWS credential variables (TS `wr`).
const AWS_NAMES: [&str; 3] = [
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
];
/// Objects whose all-substituted content still counts as authored (TS `hE`).
const NEVER_SYNTHESIZED: [&str; 2] = ["remoteTools", "remoteControl"];

/// A managed document as the CLI reads it.
#[derive(Debug, Default)]
pub(crate) struct ManagedDoc {
    pub settings: JsonMap,
    /// Its only content is values substituted for unreadable locks (TS
    /// `onlySubstitutes`): it binds, but does not count as policy.
    pub only_substitutes: bool,
    /// `permissions.defaultMode` holds a substitute (TS: an error with
    /// `substituted` at that path).
    pub default_mode_substituted: bool,
}

/// TS `_k`: depth cut, the sanitizers in their managed mode, then `lu`.
/// `label` names the document (TS's file name or source label); it seeds
/// the placeholder names of unreadable AWS pairs.
pub(crate) fn parse_managed_document(doc: JsonMap, label: &str) -> ManagedDoc {
    let (mut doc, _) = depth_cut(doc);
    sanitize(&mut doc, true);
    let mut cx = Cx {
        label,
        pairs: 0,
        extra_pairs: Vec::new(),
        default_mode_substituted: false,
    };
    let shape = schema().doc["shape"].as_object().expect("shape");
    let mut settings = JsonMap::new();
    let mut synthesized: HashSet<String> = HashSet::new();
    for (key, node) in shape {
        let Some(value) = doc.get(key) else {
            continue;
        };
        let parsed = cx.top_field(key, node, value.clone());
        if let Some(value) = parsed.value {
            if parsed.synthesized {
                synthesized.insert(key.clone());
            }
            settings.insert(key.clone(), value);
        }
    }
    for (key, value) in doc {
        if !shape.contains_key(&key) && key != "__proto__" {
            settings.insert(key, value);
        }
    }
    let content: Vec<&String> = settings
        .iter()
        .filter(|(key, value)| !NOT_CONTENT.contains(&key.as_str()) && !all_empty(value))
        .map(|(key, _)| key)
        .collect();
    let only_substitutes = !content.is_empty() && content.iter().all(|k| synthesized.contains(*k));
    ManagedDoc {
        settings,
        only_substitutes,
        default_mode_substituted: cx.default_mode_substituted,
    }
}

/// TS `as`: an object whose values are all such objects.
fn all_empty(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|map| map.values().all(all_empty))
}

/// A field's parse: `None` drops it; `synthesized` marks a value made of
/// substitutes only (TS `oe` / `en`).
#[derive(Default)]
struct Field {
    value: Option<Value>,
    synthesized: bool,
}

impl Field {
    fn keep(value: Option<Value>) -> Self {
        Self {
            value,
            synthesized: false,
        }
    }
    fn substituted(value: Value) -> Self {
        Self {
            value: Some(value),
            synthesized: true,
        }
    }
}

/// How an object member parsed (TS `Vc`'s `K`, `Q` and `ne` sets).
#[derive(PartialEq, Clone, Copy)]
enum Member {
    Read,
    Substituted,
    Unreadable,
    Trimmed,
}

/// TS `Mr`: a boolean written as a string reads as one.
fn js_bool(value: Option<Value>) -> Option<Value> {
    match value {
        Some(Value::String(s)) if s == "true" => Some(Value::Bool(true)),
        Some(Value::String(s)) if s == "false" => Some(Value::Bool(false)),
        other => other,
    }
}

/// TS `Ro`: each restrictive path and its restrictive value (the first
/// when it has several).
fn restrictive() -> impl Iterator<Item = (Vec<&'static str>, &'static Value)> {
    schema().doc["restrictive"]
        .as_array()
        .expect("restrictive")
        .iter()
        .map(|row| {
            let path = row["path"]
                .as_array()
                .expect("path")
                .iter()
                .map(|p| p.as_str().expect("path segment"))
                .collect();
            let value = match &row["restrictive"] {
                Value::Array(values) => &values[0],
                value => value,
            };
            (path, value)
        })
}

/// TS `ks`: the restrictive value of a nested lock, by dotted path.
fn nested_lock(path: &str) -> Option<Value> {
    restrictive()
        .find(|(keys, _)| keys.len() > 1 && keys.join(".") == path)
        .map(|(_, value)| value.clone())
}

/// TS `tu`: a top-level lock read as its restrictive value when invalid.
fn top_lock(key: &str) -> Option<Value> {
    if ["strictPluginOnlyCustomization", "disableAllHooks"].contains(&key)
        || field(key)["t"] == "catch"
        || field(key).is_null()
    {
        return None;
    }
    restrictive()
        .find(|(keys, value)| keys == &[key] && (value.is_boolean() || value.is_string()))
        .map(|(_, value)| value.clone())
}

/// TS `il`: some nested lock lies under `path`.
fn holds_locks(path: &str) -> bool {
    let prefix = format!("{path}.");
    restrictive().any(|(keys, _)| keys.len() > 1 && keys.join(".").starts_with(&prefix))
}

/// TS `iu`: the object under optional, deferred and pipe wrappers.
fn object_of(node: &Value) -> Option<&Value> {
    let mut node = node;
    loop {
        match node["t"].as_str() {
            Some("optional") => node = &node["inner"],
            Some("pipe") => node = &node["out"],
            Some("object") => return Some(node),
            _ => return None,
        }
    }
}

/// Grants a block withholds while one of its restrictions is unreadable
/// (TS `wI`): restrictions, grants, and whether a dropped entry counts.
fn withheld_grants(path: &str) -> Option<(&'static [&'static str], &'static [&'static str], bool)> {
    Some(match path {
        "permissions" => (
            &["deny", "ask"][..],
            &["allow", "additionalDirectories", "defaultMode"][..],
            false,
        ),
        "autoMode" => (
            &["soft_deny", "hard_deny", "deny"][..],
            &["allow", "environment"][..],
            true,
        ),
        "sandbox.network" => (
            &[
                "deniedDomains",
                "askRead",
                "askWrite",
                "denyRead",
                "denyWrite",
            ][..],
            &[
                "allowedDomains",
                "allowLocalPorts",
                "trustGitOverSsh",
                "allowRead",
                "allowWrite",
            ][..],
            true,
        ),
        "sandbox.filesystem" => (
            &["denyWrite", "denyRead"][..],
            &["allowWrite", "allowRead"][..],
            true,
        ),
        _ => return None,
    })
}

struct Cx<'a> {
    label: &'a str,
    /// TS `Te`: unreadable AWS pairs so far.
    pairs: u32,
    /// TS `qe`: suppressor pairs a repaired pair adds.
    extra_pairs: Vec<Value>,
    default_mode_substituted: bool,
}

impl Cx<'_> {
    /// One top-level field (TS `lu`'s `xn`).
    fn top_field(&mut self, key: &str, node: &Value, value: Value) -> Field {
        let array_items = |key: &str| &find(field(key), "array")["items"];
        match key {
            "sandbox" => {
                let object = object_of(node).expect("sandbox object");
                let opts = Opts {
                    skeleton_exclude: &["sandbox.enabled", "sandbox.failIfUnavailable"],
                    never_substitute: &["sandbox.failIfUnavailable"],
                };
                self.lock_object("sandbox", object, Some(value), &opts, node)
            }
            _ if key != "threads" && holds_locks(key) && !key.starts_with("sandbox") => {
                match object_of(node) {
                    Some(object) => {
                        let opts = Opts::default();
                        self.lock_object(key, object, Some(value), &opts, node)
                    }
                    None => Field::keep(parse(node, Some(value)).ok().flatten()),
                }
            }
            "policyHelpers" => Field::keep(policy_helpers(node, value)),
            "allowedProviders" => Field::keep(Some(allow_list(value, |v| {
                v.as_str()
                    .is_some_and(|s| {
                        [
                            "anthropic",
                            "customEndpoint",
                            "bedrock",
                            "vertex",
                            "foundry",
                            "anthropicAws",
                            "mantle",
                            "gateway",
                        ]
                        .contains(&s)
                            || regex::Regex::new("^anthropic[A-Z][A-Za-z0-9]*$")
                                .expect("regex")
                                .is_match(s)
                    })
                    .then(|| v.clone())
            }))),
            "forceLoginOrgUUID" => Field::keep(Some(
                parse(node, Some(value))
                    .ok()
                    .flatten()
                    .unwrap_or_else(|| json!([])),
            )),
            "gatewayInternalNetworks" => Field::keep(Some(match &value {
                Value::Array(items) if items.iter().all(Value::is_string) => value,
                _ => json!(["(unreadable)"]),
            })),
            "allowedChannelPlugins" => {
                let entry = array_items(key);
                Field::keep(Some(allow_list(value, |v| {
                    // TS `tI`: "plugin@marketplace" reads as the object form.
                    let v = match v.as_str().filter(|s| plugin_id(s)) {
                        Some(id) => {
                            let at = id.find('@').expect("@");
                            json!({"marketplace": &id[at + 1..], "plugin": &id[..at]})
                        }
                        None => v.clone(),
                    };
                    parse(entry, Some(v)).ok().flatten()
                })))
            }
            "allowedHttpHookUrls" | "httpHookAllowedEnvVars" => {
                Field::keep(Some(allow_list(value, |v| {
                    v.is_string().then(|| v.clone())
                })))
            }
            "availableModels" | "deniedModels" => Field::keep(match value {
                Value::Array(items) => Some(Value::Array(
                    items.into_iter().filter(Value::is_string).collect(),
                )),
                _ if key == "availableModels" => Some(json!([])),
                _ => None,
            }),
            "enabledPlugins" => Field::keep(match value {
                Value::Object(plugins) => {
                    let total = plugins.len();
                    let kept: JsonMap = plugins
                        .into_iter()
                        .filter(|(_, v)| {
                            v.is_boolean()
                                || v.as_array().is_some_and(|a| a.iter().all(Value::is_string))
                        })
                        .collect();
                    (kept.len() == total || !kept.is_empty()).then_some(Value::Object(kept))
                }
                _ => None,
            }),
            "strictPluginOnlyCustomization" => {
                const SURFACES: [&str; 4] = ["skills", "agents", "hooks", "mcp"];
                match value {
                    Value::Null => Field::default(),
                    Value::Bool(_) => Field::keep(Some(value)),
                    Value::Array(items) => Field::keep(Some(Value::Array(
                        items
                            .into_iter()
                            .filter(|v| v.as_str().is_some_and(|s| SURFACES.contains(&s)))
                            .collect(),
                    ))),
                    _ => Field::substituted(Value::Bool(true)),
                }
            }
            "managedMcpServers" => Field::keep(match value {
                Value::Object(servers) => {
                    let record = find(node, "record");
                    Some(Value::Object(
                        servers
                            .into_iter()
                            .filter(|(name, server)| {
                                parse(&record["key"], Some(json!(name))).is_ok()
                                    && parse(&record["value"], Some(server.clone())).is_ok()
                            })
                            .filter_map(|(name, server)| {
                                let server = parse(&record["value"], Some(server)).ok()??;
                                Some((name, server))
                            })
                            .collect(),
                    ))
                }
                _ => None,
            }),
            "allowedMcpServers" | "deniedMcpServers" => Field::keep(match value {
                Value::Array(items) => {
                    let entry = array_items(key);
                    Some(Value::Array(
                        items
                            .into_iter()
                            .filter_map(|item| parse(entry, Some(item)).ok().flatten())
                            .collect(),
                    ))
                }
                _ if key == "allowedMcpServers" => Some(json!([])),
                _ => None,
            }),
            "strictKnownMarketplaces" | "blockedMarketplaces" => {
                let blocked = key == "blockedMarketplaces";
                Field::keep(match value {
                    Value::Null => None,
                    Value::Array(items) => {
                        let entry = array_items(key);
                        Some(Value::Array(
                            items
                                .into_iter()
                                .filter_map(|item| parse(entry, Some(item)).ok().flatten())
                                .filter(|entry| blocked || enforceable(entry))
                                .collect(),
                        ))
                    }
                    _ if blocked => None,
                    _ => Some(json!([])),
                })
            }
            "wslInheritsWindowsSettings" => Field::keep(match value {
                Value::Null => None,
                other => parse(node, js_bool(Some(other))).ok().flatten(),
            }),
            "prependPlugins" | "appendPlugins" => Field::keep(match &value {
                Value::Array(items) if items.iter().all(Value::is_string) => Some(value),
                _ => None,
            }),
            _ => match top_lock(key) {
                Some(lock) => {
                    if value.is_null() {
                        return Field::default();
                    }
                    match parse(node, read_lock(&lock, Some(value))) {
                        Ok(value) => Field::keep(value),
                        Err(()) => Field::substituted(lock),
                    }
                }
                None => Field::keep(parse(node, Some(value)).ok().flatten()),
            },
        }
    }

    /// TS `Vc`: an object holding locks. Each member parses on its own
    /// (TS `LI`); an object that cannot be read reads as its locks'
    /// restrictive values.
    fn lock_object(
        &mut self,
        path: &str,
        object: &Value,
        input: Option<Value>,
        opts: &Opts,
        strict_field: &Value,
    ) -> Field {
        let input = match input {
            None => return Field::default(),
            Some(Value::Null) => return Field::default(),
            Some(value) => value,
        };
        let input = if input.is_object() {
            input
        } else {
            match parse(strict_field, Some(input.clone())) {
                Ok(Some(parsed)) if parsed.is_object() => parsed,
                _ => input,
            }
        };
        let shape = object["shape"].as_object().expect("shape");
        let parsed = input.as_object().and_then(|map| {
            let cleaned: JsonMap = map
                .iter()
                .filter(|(_, v)| !v.is_null())
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            self.lock_members(path, object, &cleaned, opts)
        });
        let Some((mut out, mut members, synthesized_members)) = parsed else {
            let mut exclude: Vec<&str> = opts.skeleton_exclude.to_vec();
            exclude.extend(opts.never_substitute);
            let skeleton = lock_skeleton(path, object, &exclude);
            if skeleton.is_empty() {
                return Field::default();
            }
            return Field {
                value: Some(Value::Object(skeleton)),
                synthesized: !NEVER_SYNTHESIZED.contains(&path),
            };
        };
        // TS `su`: an unreadable restriction withholds the block's grants.
        if let Some((restrictions, grants, entry_drop)) = withheld_grants(path) {
            let blocked = restrictions.iter().any(|r| {
                members.iter().any(|(k, m)| {
                    k == r && (*m == Member::Unreadable || (entry_drop && *m == Member::Trimmed))
                })
            });
            if blocked {
                for grant in grants {
                    if path == "permissions" && *grant == "defaultMode" {
                        let inert = out.get("defaultMode").is_none_or(|m| {
                            ["default", "dontAsk", "plan"].contains(&m.as_str().unwrap_or(""))
                        });
                        if !inert {
                            out.insert("defaultMode".into(), json!("default"));
                            members.push(("defaultMode".into(), Member::Substituted));
                        }
                    } else {
                        out.remove(*grant);
                    }
                }
            }
        }
        if path == "permissions" {
            self.default_mode_substituted = members
                .iter()
                .any(|(k, m)| k == "defaultMode" && *m == Member::Substituted);
        }
        if out.is_empty() {
            let named = input
                .as_object()
                .is_some_and(|map| map.keys().any(|k| shape.contains_key(k)));
            return Field::keep((!named).then(|| Value::Object(out)));
        }
        let synthesized = !NEVER_SYNTHESIZED.contains(&path)
            && out.iter().all(|(key, value)| {
                members
                    .iter()
                    .any(|(k, m)| k == key && *m == Member::Substituted)
                    || synthesized_members.contains(key)
                    || all_empty(value)
            });
        Field {
            value: Some(Value::Object(out)),
            synthesized,
        }
    }

    /// The members of a lock object; `None` when the object itself fails
    /// (an unknown key where zod is strict).
    #[allow(clippy::type_complexity)]
    fn lock_members(
        &mut self,
        path: &str,
        object: &Value,
        input: &JsonMap,
        opts: &Opts,
    ) -> Option<(JsonMap, Vec<(String, Member)>, HashSet<String>)> {
        let shape = object["shape"].as_object().expect("shape");
        let mut out = JsonMap::new();
        let mut members = Vec::new();
        let mut synthesized = HashSet::new();
        for (key, node) in shape {
            let sub = format!("{path}.{key}");
            let value = input.get(key).cloned();
            if value.is_none() && optional_in(node) && optional_out(node) {
                continue;
            }
            if sub == "sandbox.credentials" {
                let parsed = self.credentials(value, node);
                if parsed.synthesized {
                    synthesized.insert(key.clone());
                }
                if let Some(v) = parsed.value {
                    out.insert(key.clone(), v);
                }
                continue;
            }
            if let Some(inner) = object_of(node).filter(|_| holds_locks(&sub)) {
                let parsed = self.lock_object(&sub, inner, value, opts, node);
                if parsed.synthesized {
                    synthesized.insert(key.clone());
                }
                if let Some(v) = parsed.value {
                    out.insert(key.clone(), v);
                }
                continue;
            }
            let never = opts.never_substitute.contains(&sub.as_str());
            let (value, member) = lock_member(&sub, node, value, never);
            members.push((key.clone(), member));
            if let Some(v) = value {
                out.insert(key.clone(), v);
            }
        }
        let unknown: Vec<(&String, &Value)> = input
            .iter()
            .filter(|(k, _)| !shape.contains_key(*k))
            .collect();
        match object["mode"].as_str() {
            Some("passthrough") => {
                for (k, v) in unknown {
                    out.insert(k.clone(), v.clone());
                }
            }
            Some("strict") if !unknown.is_empty() => return None,
            _ => {}
        }
        Some((out, members, synthesized))
    }

    /// TS `lu`'s `sandbox.credentials`: each list keeps what it can, and a
    /// broken entry or switch reads as its most restrictive form.
    fn credentials(&mut self, value: Option<Value>, node: &Value) -> Field {
        let shape = &find(node, "object")["shape"];
        let item = |key: &str| &find(&shape[key], "array")["items"];
        let Some(value) = value else {
            return Field::default();
        };
        let Value::Object(input) = value else {
            let pairs: Vec<Value> = AWS_NAMES
                .iter()
                .filter_map(|name| self.repair_pair(&json!({"accessKeyIdVar": name}), false))
                .collect();
            self.extra_pairs.clear();
            return Field::substituted(json!({
                "preset": "standard",
                "allowPlaintextInject": false,
                "awsPairs": pairs,
                "sigv4": {"streaming": "deny", "presigned": "deny", "sigv4a": "deny"}
            }));
        };
        let mut out = JsonMap::new();
        let mut substituted: HashSet<&str> = HashSet::new();
        for (key, name_key) in [("files", "path"), ("envVars", "name")] {
            let Some(list) = input.get(key).cloned() else {
                continue;
            };
            let entry = item(key);
            // A mask entry that cannot be read is denied instead.
            let salvage = |v: &Value| {
                let mode = v.get("mode")?.as_str()?;
                if mode != "mask" && mode != "deny" {
                    return None;
                }
                let name = v.get(name_key)?.as_str()?;
                parse(entry, Some(json!({name_key: name, "mode": "deny"})))
                    .ok()
                    .flatten()
            };
            let parsed = match list {
                Value::Array(items) => {
                    let total = items.len();
                    let kept: Vec<Value> = items
                        .iter()
                        .filter_map(|v| {
                            parse(entry, Some(v.clone()))
                                .ok()
                                .flatten()
                                .or_else(|| salvage(v))
                        })
                        .collect();
                    if total > 0 && kept.is_empty() {
                        substituted.insert(key);
                    }
                    kept
                }
                Value::Object(_) => {
                    match parse(entry, Some(list.clone()))
                        .ok()
                        .flatten()
                        .or_else(|| salvage(&list))
                    {
                        Some(v) => vec![v],
                        None => {
                            substituted.insert(key);
                            Vec::new()
                        }
                    }
                }
                _ => {
                    substituted.insert(key);
                    Vec::new()
                }
            };
            out.insert(key.into(), Value::Array(parsed));
        }
        if let Some(preset) = input.get("preset") {
            let ok = preset
                .as_str()
                .is_some_and(|s| ["standard", "none"].contains(&s));
            if !ok {
                substituted.insert("preset");
            }
            out.insert(
                "preset".into(),
                if ok {
                    preset.clone()
                } else {
                    json!("standard")
                },
            );
        }
        if let Some(inject) = input.get("allowPlaintextInject") {
            let inject = js_bool(Some(inject.clone())).expect("present");
            if !inject.is_boolean() {
                substituted.insert("allowPlaintextInject");
            }
            out.insert(
                "allowPlaintextInject".into(),
                if inject.is_boolean() {
                    inject
                } else {
                    json!(false)
                },
            );
        }
        if let Some(pairs) = input.get("awsPairs").cloned() {
            let entry = item("awsPairs");
            let parsed = match pairs {
                Value::Array(items) => {
                    let total = items.len();
                    let mut kept = Vec::new();
                    for item in items {
                        if let Some(v) = parse(entry, Some(item.clone())).ok().flatten() {
                            kept.push(v);
                        } else if let Some(v) = self.repair_pair(&item, true) {
                            kept.push(v);
                        }
                    }
                    kept.append(&mut self.extra_pairs);
                    if total > 0 && kept.is_empty() {
                        substituted.insert("awsPairs");
                    }
                    kept
                }
                other => {
                    let repaired = if other.is_object() {
                        self.repair_pair(&other, false)
                    } else {
                        None
                    };
                    let names_slot = other.as_object().is_some_and(|o| {
                        ["accessKeyIdVar", "secretAccessKeyVar", "sessionTokenVar"]
                            .iter()
                            .any(|k| o.contains_key(*k))
                    });
                    if repaired.is_none() && names_slot {
                        self.extra_pairs.clear();
                        substituted.insert("awsPairs");
                        Vec::new()
                    } else {
                        let mut list = match repaired {
                            Some(pair) => vec![pair],
                            None => {
                                substituted.insert("awsPairs");
                                AWS_NAMES
                                    .iter()
                                    .filter_map(|n| {
                                        self.repair_pair(&json!({"accessKeyIdVar": n}), false)
                                    })
                                    .collect()
                            }
                        };
                        list.append(&mut self.extra_pairs);
                        list
                    }
                }
            };
            out.insert("awsPairs".into(), Value::Array(parsed));
        }
        if let Some(sigv4) = input.get("sigv4") {
            match sigv4 {
                Value::Object(modes) => {
                    let mut kept = JsonMap::new();
                    let mut all_substituted = true;
                    for key in ["streaming", "presigned", "sigv4a"] {
                        let Some(mode) = modes.get(key) else {
                            continue;
                        };
                        let ok = mode
                            .as_str()
                            .is_some_and(|s| ["deny", "passthrough"].contains(&s));
                        all_substituted &= !ok;
                        kept.insert(key.into(), if ok { mode.clone() } else { json!("deny") });
                    }
                    if !kept.is_empty() && all_substituted {
                        substituted.insert("sigv4");
                    }
                    out.insert("sigv4".into(), Value::Object(kept));
                }
                _ => {
                    substituted.insert("sigv4");
                    out.insert(
                        "sigv4".into(),
                        json!({"streaming": "deny", "presigned": "deny", "sigv4a": "deny"}),
                    );
                }
            }
        }
        let synthesized = !out.is_empty() && out.keys().all(|k| substituted.contains(k.as_str()));
        Field {
            value: Some(Value::Object(out)),
            synthesized,
        }
    }

    /// TS `Pn`: an AWS pair that cannot be read keeps the AWS names it
    /// claims out of implicit pairing; its other slots get placeholder
    /// names. `in_list`: the pair came from a list, where a missing or
    /// non-string slot is an empty name.
    fn repair_pair(&mut self, pair: &Value, in_list: bool) -> Option<Value> {
        let pair = pair.as_object()?;
        let slot = |key: &str| match pair.get(key) {
            Some(Value::String(s)) => Some(s.clone()),
            Some(_) if in_list => Some(String::new()),
            None if in_list && key != "sessionTokenVar" => Some(String::new()),
            _ => None,
        };
        let (access, secret, session) = (
            slot("accessKeyIdVar"),
            slot("secretAccessKeyVar"),
            slot("sessionTokenVar"),
        );
        if ![&access, &secret, &session]
            .iter()
            .any(|n| n.as_deref().is_some_and(|n| AWS_NAMES.contains(&n)))
        {
            return None;
        }
        let valid = |n: &Option<String>| {
            n.as_deref().is_some_and(|n| {
                let mut chars = n.chars();
                chars
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                    && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
            })
        };
        self.pairs += 1;
        let placeholder = |slot: &str| {
            format!(
                "_INVALID_PAIR_{slot}_{}{}_",
                label_hash(self.label),
                self.pairs
            )
        };
        let key = if valid(&access) {
            access.clone().expect("valid")
        } else {
            placeholder("ACCESS_KEY_ID")
        };
        let mut secret_name = if valid(&secret) && secret.as_deref() != Some(&key) {
            secret.clone().expect("valid")
        } else {
            placeholder("SECRET_ACCESS_KEY")
        };
        let token = session.as_ref().map(|_| {
            if valid(&session)
                && session.as_deref() != Some(&key)
                && session.as_deref() != Some(&secret_name)
            {
                session.clone().expect("valid")
            } else {
                placeholder("SESSION_TOKEN")
            }
        });
        let invalid = |n: &str| n.starts_with("_INVALID_PAIR_");
        if !invalid(&key) && !invalid(&secret_name) {
            let moved = AWS_NAMES
                .contains(&secret_name.as_str())
                .then(|| secret_name.clone());
            secret_name = placeholder("SECRET_ACCESS_KEY");
            if let Some(name) = moved {
                if let Some(extra) = self.repair_pair(&json!({"accessKeyIdVar": name}), false) {
                    self.extra_pairs.push(extra);
                }
            }
        }
        let mut repaired = json!({"accessKeyIdVar": key, "secretAccessKeyVar": secret_name});
        if let Some(token) = token {
            repaired["sessionTokenVar"] = json!(token);
        }
        let shape = &find(field("sandbox"), "object")["shape"]["credentials"];
        let entry = &find(&find(shape, "object")["shape"]["awsPairs"], "array")["items"];
        parse(entry, Some(repaired)).ok().flatten()
    }
}

/// TS `On`: the FNV-1a hash of the document label, `XXXXXXXX_`.
fn label_hash(label: &str) -> String {
    // JS takes the first UTF-16 unit of each code point.
    let hash = label.chars().fold(2_166_136_261u32, |hash, c| {
        let mut units = [0u16; 2];
        let unit = c.encode_utf16(&mut units)[0];
        (hash ^ u32::from(unit)).wrapping_mul(16_777_619)
    });
    format!("{hash:08X}_")
}

#[derive(Default)]
struct Opts {
    skeleton_exclude: &'static [&'static str],
    never_substitute: &'static [&'static str],
}

/// TS `LI`: one member of a lock object. The field's own catch is set
/// aside: an invalid lock reads as its restrictive value, an invalid
/// `defaultMode` as `default`, a list keeps its valid entries; anything
/// else is unreadable and dropped.
fn lock_member(
    path: &str,
    node: &Value,
    input: Option<Value>,
    never: bool,
) -> (Option<Value>, Member) {
    let inner = if node["t"] == "catch" {
        &node["inner"]
    } else {
        node
    };
    let lock = nested_lock(path);
    let input = match &lock {
        Some(lock) => read_lock(lock, input),
        None => input,
    };
    if let Ok(value) = parse(inner, input.clone()) {
        return (value, Member::Read);
    }
    if let Some(lock) = lock.filter(|_| !never) {
        return (Some(lock), Member::Substituted);
    }
    if path == "permissions.defaultMode" {
        return (Some(json!("default")), Member::Substituted);
    }
    if let (Ok(_), Some(Value::Array(items))) = (parse(inner, Some(json!([]))), &input) {
        let entry = &find(inner, "array")["items"];
        let kept: Vec<Value> = items
            .iter()
            .filter(|item| parse(entry, Some((*item).clone())).is_ok())
            .cloned()
            .collect();
        if !kept.is_empty() && kept.len() < items.len() {
            if let Ok(value) = parse(inner, Some(Value::Array(kept))) {
                return (value, Member::Trimmed);
            }
        }
    }
    (None, Member::Unreadable)
}

/// TS `Kc`: a boolean lock reads `"true"` / `"false"` as booleans; a
/// `"disable"` lock reads `false` as unset.
fn read_lock(lock: &Value, input: Option<Value>) -> Option<Value> {
    match lock {
        Value::Bool(_) => js_bool(input),
        Value::String(s) if s == "disable" => match input {
            Some(Value::Bool(false)) => None,
            Some(Value::String(s)) if s == "false" => None,
            other => other,
        },
        _ => input,
    }
}

/// TS `UE`: an unreadable lock object reads as its locks' restrictive
/// values.
fn lock_skeleton(path: &str, object: &Value, exclude: &[&str]) -> JsonMap {
    let mut out = JsonMap::new();
    for (key, node) in object["shape"].as_object().expect("shape") {
        let sub = format!("{path}.{key}");
        if exclude.contains(&sub.as_str()) {
            continue;
        }
        if let Some(lock) = nested_lock(&sub) {
            out.insert(key.clone(), lock);
        } else if let Some(inner) = object_of(node).filter(|_| holds_locks(&sub)) {
            out.insert(
                key.clone(),
                Value::Object(lock_skeleton(&sub, inner, exclude)),
            );
        }
    }
    out
}

/// TS `ol`: an allow-list keeps its valid entries; one that is not a list
/// allows nothing.
fn allow_list(value: Value, entry: impl Fn(&Value) -> Option<Value>) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().filter_map(entry).collect()),
        _ => json!([]),
    }
}

/// TS `Fa`: `plugin@marketplace`.
fn plugin_id(text: &str) -> bool {
    let part = |p: &str| {
        let mut chars = p.chars();
        chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
            && chars.all(|c| c.is_ascii_alphanumeric() || "-._".contains(c))
    };
    text.split_once('@')
        .is_some_and(|(plugin, market)| part(plugin) && part(market))
}

/// TS `ru`: a marketplace entry that can be enforced. shortcut: a git URL's
/// wildcard (TS `E_`) is checked for GitHub hosts by the URL's host name
/// alone; port TS's URL normalizing if a non-canonical GitHub URL matters.
fn enforceable(entry: &Value) -> bool {
    let source = entry["source"].as_str().unwrap_or("");
    let pattern = match source {
        "hostPattern" => entry["hostPattern"].as_str(),
        "pathPattern" => entry["pathPattern"].as_str(),
        _ => None,
    };
    if let Some(pattern) = pattern {
        if fancy_regex::Regex::new(&js_regex_source(pattern, "")).is_err() {
            return false;
        }
    }
    if source == "github" {
        let repo = entry["repo"].as_str().unwrap_or("");
        if repo.contains('*') {
            let owner_ok = repo.strip_suffix("/*").is_some_and(|owner| {
                !owner.is_empty()
                    && owner
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
                    && !owner.starts_with('-')
                    && owner != "."
                    && owner != ".."
            });
            if !owner_ok {
                return false;
            }
        }
    }
    if source == "git" {
        let url = entry["url"].as_str().unwrap_or("");
        let host = match url.split_once("://") {
            Some((_, rest)) => rest.split(['/', '?', '#']).next().unwrap_or(""),
            None => url
                .split_once('@')
                .map_or(url, |(_, h)| h)
                .split(':')
                .next()
                .unwrap_or(""),
        };
        let host = host
            .rsplit('@')
            .next()
            .unwrap_or("")
            .split(':')
            .next()
            .unwrap_or("");
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        if url.contains('*') && (host == "github.com" || host == "ssh.github.com") {
            return false;
        }
    }
    !((source == "github" || source == "git")
        && entry["ref"].as_str().is_some_and(|r| r.contains('*')))
}

/// TS `lu`'s `policyHelpers`: an entry that cannot be read is dropped, or
/// kept as its static payload when that reads; a map that is not an object
/// is empty.
fn policy_helpers(node: &Value, value: Value) -> Option<Value> {
    let Value::Object(map) = value else {
        return (!value.is_null()).then(|| json!({}));
    };
    let shape = find(node, "object")["shape"].as_object().expect("shape");
    let mut out = JsonMap::new();
    for (os, slot) in shape {
        let Some(entry) = map.get(os).cloned() else {
            continue;
        };
        let entry_object = object_of_slot(slot);
        let payload = entry_object.map(|o| &o["shape"]["defaultSettings"]);
        // TS `IE`'s `cr().optional().catch(…)`: a bad payload is set aside.
        let mut entry = entry;
        let mut payload_failed = false;
        if let (Some(payload), Some(fields)) = (payload, entry.as_object_mut()) {
            if let Some(settings) = fields.get("defaultSettings") {
                if parse(payload, Some(settings.clone())).is_err() {
                    fields.remove("defaultSettings");
                    payload_failed = true;
                }
            }
        }
        match parse(slot, Some(entry.clone())) {
            Ok(Some(parsed)) => {
                out.insert(os.clone(), parsed);
            }
            Ok(None) => {}
            Err(()) if os == "default" || payload_failed => {}
            Err(()) => {
                let Some(fields) = entry.as_object() else {
                    continue;
                };
                let Some(payload) = payload else {
                    continue;
                };
                let Some(settings) = fields
                    .get("defaultSettings")
                    .filter(|v| !v.is_null())
                    .and_then(|s| parse(payload, Some(s.clone())).ok().flatten())
                else {
                    continue;
                };
                let mut kept = json!({"defaultSettings": settings});
                match fields.get("outputBehavior").filter(|v| !v.is_null()) {
                    None => {}
                    Some(Value::String(b)) if b == "replace" || b == "merge" => {
                        kept["outputBehavior"] = json!(b);
                    }
                    Some(_) => continue,
                }
                out.insert(os.clone(), kept);
            }
        }
    }
    Some(Value::Object(out))
}

/// The entry object of a `policyHelpers` slot, under its wrappers.
fn object_of_slot(slot: &Value) -> Option<&Value> {
    let mut node = slot;
    loop {
        match node["t"].as_str() {
            Some("optional" | "check" | "catch" | "nullable") => node = &node["inner"],
            Some("pipe") => node = &node["out"],
            Some("object") => return Some(node),
            _ => return None,
        }
    }
}
