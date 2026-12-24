//! The CLI argv, as TS `nU.initialize` (`ProcessTransport`) builds it from
//! the options `vU` hands the transport.

use serde_json::{Map, Value};

use crate::error::{ClaudeSDKError, Result};
use crate::sessions::js::{
    json_parse_keeping, json_stringify, json_stringify_keeping, keeping_from, number_to_string,
    prop, truthy, Key,
};
use crate::sessions::prompt::{js_trim, js_trim_start};
use crate::types::{SettingSource, SkillsConfig, ThinkingConfigType};

use super::transport::TransportOptions;

fn serialize_cli_value<T: serde::Serialize>(value: &T) -> Result<String> {
    let value = serde_json::to_value(value)?;
    match value {
        Value::String(s) => Ok(s),
        other => Ok(other.to_string()),
    }
}

fn serialize_setting_sources(sources: &[SettingSource]) -> Result<String> {
    sources
        .iter()
        .map(serialize_cli_value)
        .collect::<Result<Vec<_>>>()
        .map(|sources| sources.join(","))
}

/// TS `_t`: one `--flag=value` token.
fn eq(flag: &str, value: impl std::fmt::Display) -> String {
    format!("{flag}={value}")
}

/// TS `tR`: `flag value`, or one `--flag=value` token for a value of two or
/// more characters that starts with `-` (the CLI would read it as a flag).
fn flag_value(flag: &str, value: String) -> Vec<String> {
    if value.chars().nth(1).is_some() && value.starts_with('-') {
        vec![eq(flag, value)]
    } else {
        vec![flag.to_string(), value]
    }
}

/// A plain `Error`, or TS `Ee` with its `telemetryMessage`.
fn skill_error(message: String, telemetry: Option<&str>) -> Result<()> {
    Err(match telemetry {
        Some(telemetry) => ClaudeSDKError::telemetry_safe(message, telemetry),
        None => ClaudeSDKError::Other(message),
    })
}

/// TS `ydt`: reject skill names that cannot ride safely in a `Skill(name)`
/// rule. (Its unpaired-surrogate check cannot fail on a Rust string.)
pub(crate) fn validate_skill_name(name: &str) -> Result<()> {
    let repr = json_stringify(&Value::from(name));
    if js_trim(name).is_empty() {
        return skill_error("Skill names must be non-empty strings.".to_string(), None);
    }
    if name != js_trim(name) {
        return skill_error(
            format!("Invalid skill name {repr}: leading or trailing whitespace is not allowed \u{2014} the Skill tool trims the invoked name, so a padded rule can never match. Remove the padding."),
            Some("skill name with surrounding whitespace rejected"),
        );
    }
    // TS `Edt`: /[(),\u0000-\u001f\u007f-\u009f]/
    if name
        .chars()
        .any(|c| matches!(c, '(' | ')' | ',' | '\0'..='\u{1f}' | '\u{7f}'..='\u{9f}'))
    {
        return skill_error(
            format!("Invalid skill name {repr}: parentheses, commas, and control characters are not allowed in skill names. Skill names match the skill's directory name (or 'plugin:skill' for plugin-qualified skills); rename the skill if its directory name contains these characters."),
            Some("invalid skill name rejected"),
        );
    }
    if name == "*" {
        return skill_error(
            "Invalid skill name '*': use skills: 'all' to enable every skill.".to_string(),
            None,
        );
    }
    if name.ends_with(":*") || name.ends_with(" *") || name.ends_with("__*") {
        return skill_error(
            format!("Invalid skill name {repr}: wildcard-suffix names are not allowed; list each skill by its exact name."),
            Some("wildcard-suffix skill name rejected"),
        );
    }
    if name.starts_with('/') {
        return skill_error(
            format!("Invalid skill name {repr}: skill names may not start with '/'. Skills are invoked as slash commands, but the skills option takes the skill's canonical name \u{2014} the directory name, or 'plugin:skill'."),
            Some("skill name with leading slash rejected"),
        );
    }
    if name.contains("\\\\") {
        return skill_error(
            format!("Invalid skill name {repr}: consecutive backslashes are not allowed \u{2014} the permission-rule parser collapses escaped backslashes, so the rule would name a different skill. Rename the skill."),
            Some("skill name with consecutive backslashes rejected"),
        );
    }
    if name.ends_with('\\') {
        return skill_error(
            format!("Invalid skill name {repr}: names may not end with an unpaired backslash."),
            Some("skill name with unpaired trailing backslash rejected"),
        );
    }
    Ok(())
}

/// `allowedTools` plus the skills' rules (TS `nU.initialize`): each rule not
/// already in the caller's list is appended, so a skill named twice appears
/// twice, as in TS.
fn effective_allowed_tools(options: &TransportOptions) -> Result<Vec<String>> {
    let mut allowed_tools = options.allowed_tools.clone();
    let rules = match &options.skills {
        None => return Ok(allowed_tools),
        Some(SkillsConfig::All) => vec!["Skill".to_string()],
        Some(SkillsConfig::Names(names)) => names
            .iter()
            .map(|name| validate_skill_name(name).map(|()| format!("Skill({name})")))
            .collect::<Result<_>>()?,
    };
    let given: std::collections::HashSet<String> = allowed_tools.iter().cloned().collect();
    allowed_tools.extend(rules.into_iter().filter(|rule| !given.contains(rule)));
    Ok(allowed_tools)
}

/// TS `hft`: sandbox lists appended (deduplicated) to the settings' own.
const SANDBOX_CONCAT_PATHS: [&str; 9] = [
    "filesystem.ask",
    "filesystem.deny",
    "filesystem.denyRead",
    "filesystem.denyWrite",
    "network.deniedDomains",
    "network.ask",
    "network.deny",
    "credentials.files",
    "credentials.envVars",
];
/// TS `Eft`: per section, keys of which one set by the option drops all of
/// them from the settings' own section, so the option's list replaces them.
const SANDBOX_REPLACED_TOGETHER: [(&str, [&str; 2]); 2] = [
    ("network", ["allow", "allowedDomains"]),
    ("filesystem", ["allow", "allowWrite"]),
];
/// TS `adt`: sandbox objects that replace the settings' own whole.
const SANDBOX_REPLACED_PATHS: [&str; 2] = ["ripgrep", "network.tlsTerminate"];

/// TS `ese`: the settings' `sandbox` (`base`) overlaid with the option's.
fn overlay_sandbox(
    base: Option<&Value>,
    sandbox: &Map<String, Value>,
    prefix: &str,
) -> Map<String, Value> {
    let mut out = match base {
        Some(Value::Object(base)) => base.clone(),
        _ => Map::new(),
    };
    for (key, value) in sandbox {
        if matches!(key.as_str(), "__proto__" | "constructor" | "prototype") {
            continue;
        }
        let path = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        let merged = match (out.get(key), value) {
            (Some(Value::Array(own)), Value::Array(added))
                if SANDBOX_CONCAT_PATHS.contains(&path.as_str()) =>
            {
                // TS `He`: `[...new Set(list)]`; objects are never equal.
                let mut seen = std::collections::HashSet::new();
                Value::Array(
                    own.iter()
                        .chain(added)
                        .filter(|item| Key::of(Some(item)).is_none_or(|key| seen.insert(key)))
                        .cloned()
                        .collect(),
                )
            }
            (Some(own @ Value::Object(_)), Value::Object(added))
                if !SANDBOX_REPLACED_PATHS.contains(&path.as_str()) =>
            {
                Value::Object(overlay_sandbox(Some(own), added, &path))
            }
            _ => value.clone(),
        };
        out.insert(key.clone(), merged);
    }
    out
}

/// Node's `path` module and `os.homedir()` as TS's sandbox merge sees them:
/// `path.win32` on Windows, `path.posix` elsewhere.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
struct NodePaths {
    win32: bool,
    /// `process.cwd()`, for `path.win32.relative`.
    cwd: String,
    home: String,
}

impl NodePaths {
    fn here() -> Self {
        Self {
            win32: cfg!(windows),
            cwd: std::env::current_dir()
                .map(|dir| dir.to_string_lossy().into_owned())
                .unwrap_or_default(),
            home: super::session_resume::node_homedir()
                .to_string_lossy()
                .into_owned(),
        }
    }

    /// TS `Xoe`: the trimmed and start-trimmed forms of a sandbox path, with
    /// `~` expanded, a trailing `/**` cut to `/`, normalized and lowercased.
    fn forms(&self, path: &str) -> [String; 2] {
        [js_trim(path), js_trim_start(path)].map(|form| {
            let expanded;
            let form = match form.strip_prefix('~') {
                Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
                    expanded = format!("{}{rest}", self.home);
                    expanded.as_str()
                }
                _ => form,
            };
            let form = match form
                .strip_suffix("/**")
                .or_else(|| form.strip_suffix("\\**"))
            {
                Some(head) => format!("{head}/"),
                None => form.to_string(),
            };
            self.normalize(&form).to_lowercase()
        })
    }

    fn normalize(&self, path: &str) -> String {
        #[cfg(any(windows, test))]
        if self.win32 {
            return crate::alpha::netpath::win32::normalize(path);
        }
        crate::alpha::netpath::normalize(path)
    }

    /// TS `Qoe` (`path.isAbsolute`).
    fn is_absolute(&self, path: &str) -> bool {
        #[cfg(any(windows, test))]
        if self.win32 {
            return crate::alpha::netpath::win32::is_absolute(path);
        }
        path.starts_with('/')
    }

    /// The `allowRead` entries TS `EO` keeps when the option's `denyRead`
    /// or read-blocking `deny` entries cover part of them.
    fn drop_denied(&self, deny_read: &[Value], allow_read: &mut Vec<Value>) {
        let denied: Vec<String> = deny_read
            .iter()
            .filter_map(Value::as_str)
            .flat_map(|path| self.forms(path))
            .collect();
        allow_read.retain(|entry| {
            let Some(entry) = entry.as_str() else {
                return true;
            };
            self.forms(entry).iter().all(|form| {
                let base = glob_free_prefix(form);
                !denied.iter().any(|deny| {
                    !self.is_absolute(form)
                        || self.within(base, deny)
                        || (base != form && self.within(deny, base))
                })
            })
        });
    }

    /// TS `Joe(path, dir)`: `path.relative(dir, path)` is not `..`, does not
    /// start with `..` and a separator, and is not absolute.
    fn within(&self, path: &str, dir: &str) -> bool {
        #[cfg(any(windows, test))]
        if self.win32 {
            use crate::alpha::netpath::win32::{is_absolute, relative};
            let rel = relative(dir, path, &self.cwd, &|drive| {
                std::env::var_os(format!("={drive}")).map(|v| v.to_string_lossy().into_owned())
            });
            return rel != ".." && !rel.starts_with("..\\") && !is_absolute(&rel);
        }
        // `path.posix.relative` of two resolved paths leaves the folder only
        // through a leading `..` segment.
        use crate::alpha::netpath::resolve;
        let (path, dir) = (resolve(path), resolve(dir));
        path == dir
            || dir == "/"
            || path
                .strip_prefix(&dir)
                .is_some_and(|rest| rest.starts_with('/'))
    }
}

/// `path` up to the start of the segment holding its first glob character
/// (TS `.replace(/[^\\/]*[*?[].*$/s, "")`).
fn glob_free_prefix(path: &str) -> &str {
    match path.find(['*', '?', '[']) {
        Some(glob) => &path[..path[..glob].rfind(['/', '\\']).map_or(0, |sep| sep + 1)],
        None => path,
    }
}

fn remove_if(map: &mut Map<String, Value>, key: &str, matches: impl Fn(&Value) -> bool) {
    if map.get(key).is_some_and(matches) {
        map.shift_remove(key);
    }
}

/// `[value ?? []].flat()`: an array's items, nothing for `undefined` or
/// `null`, else the value alone.
fn flat_one(value: Option<&Value>) -> Vec<Value> {
    match value {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items.clone(),
        Some(other) => vec![other.clone()],
    }
}

/// TS `EO`: the `settings` JSON with the `sandbox` option merged in.
/// `settings` is the caller's inline JSON (a path is an error), or `None`.
fn sandbox_settings(settings: Option<&str>, sandbox: &Map<String, Value>) -> Result<String> {
    let mut parsed = Map::new();
    if let Some(settings) = settings.filter(|settings| !settings.is_empty()) {
        let trimmed = js_trim(settings);
        if !(trimmed.starts_with('{') && trimmed.ends_with('}')) {
            return Err(ClaudeSDKError::Other(
                "Cannot use both a settings file path and the sandbox option. Include the sandbox configuration in your settings file instead.".to_string(),
            ));
        }
        match json_parse_keeping(trimmed) {
            Some(Value::Object(map)) => parsed = map,
            _ => {
                return Err(ClaudeSDKError::Other(
                    "Invalid JSON provided to the settings option.".to_string(),
                ))
            }
        }
    }
    // The option's strings join the parsed settings' (see `LONE_MARK`).
    let t_value = keeping_from(&Value::Object(sandbox.clone()));
    let t = Some(&t_value);
    if let Some(Value::Object(own)) = parsed.get_mut("sandbox") {
        for (section, keys) in SANDBOX_REPLACED_TOGETHER {
            let given = prop(t, section);
            if let Some(Value::Object(own)) = own.get_mut(section) {
                if keys.iter().any(|key| prop(given, key).is_some()) {
                    for key in keys {
                        own.shift_remove(key);
                    }
                }
            }
        }
    }
    let mut merged = overlay_sandbox(
        parsed.get("sandbox"),
        t_value.as_object().expect("an object"),
        "",
    );

    let t_filesystem = prop(t, "filesystem");
    let is = |value: Option<&Value>, text: &str| value.and_then(Value::as_str) == Some(text);
    let restricts_files = t_filesystem.is_some()
        || is(prop(prop(t, "credentials"), "preset"), "standard")
        || is(prop(t, "limits"), "all")
        || prop(prop(t, "credentials"), "files")
            .and_then(Value::as_array)
            .is_some_and(|files| !files.is_empty());
    if restricts_files {
        if prop(t_filesystem, "disabled").is_none() {
            if let Some(Value::Object(fs)) = merged.get_mut("filesystem") {
                remove_if(fs, "disabled", |v| *v == Value::Bool(true));
            }
        }
        if prop(t, "limits").is_none() {
            remove_if(&mut merged, "limits", |v| v == "network");
        }
    }
    let mut denied = flat_one(prop(t_filesystem, "denyRead"));
    // TS `[deny ?? [], ask ?? []].flat(2)`.
    let rules = ["deny", "ask"]
        .into_iter()
        .flat_map(|key| flat_one(prop(t_filesystem, key)))
        .flat_map(|item| match item {
            Value::Array(inner) => inner,
            other => vec![other],
        });
    for entry in rules {
        match entry {
            Value::String(_) => denied.push(entry),
            Value::Null => {
                return Err(ClaudeSDKError::Other(
                    "Cannot read properties of null (reading 'access')".to_string(),
                ))
            }
            _ if truthy(prop(Some(&entry), "access")) => {}
            _ => match prop(Some(&entry), "path") {
                Some(Value::Array(paths)) => denied.extend(paths.iter().cloned()),
                path => denied.push(path.cloned().unwrap_or(Value::Null)),
            },
        }
    }
    if let (false, None, Some(Value::Object(fs))) = (
        denied.is_empty(),
        prop(t_filesystem, "allowRead"),
        merged.get_mut("filesystem"),
    ) {
        if let Some(Value::Array(allow_read)) = fs.get_mut("allowRead") {
            NodePaths::here().drop_denied(&denied, allow_read);
        }
    }

    let network = prop(t, "network");
    let restricts_network = prop(network, "allowedDomains").is_some()
        || prop(network, "deniedDomains")
            .and_then(Value::as_array)
            .is_some_and(|domains| !domains.is_empty())
        || ["allow", "ask", "deny"]
            .iter()
            .any(|key| truthy(prop(network, key)))
        || prop(network, "strictAllowlist") == Some(&Value::Bool(true));
    if restricts_network {
        if let Some(Value::Object(net)) = merged.get_mut("network") {
            for key in ["httpProxyPort", "socksProxyPort", "trustGitOverSsh"] {
                if prop(network, key).is_none() {
                    net.shift_remove(key);
                }
            }
        }
    }
    if prop(t, "enabled") == Some(&Value::Bool(true)) && !merged.contains_key("failIfUnavailable") {
        merged.insert("failIfUnavailable".to_string(), Value::Bool(true));
    }
    parsed.insert("sandbox".to_string(), Value::Object(merged));
    Ok(json_stringify_keeping(&Value::Object(parsed)))
}

fn sandbox_map(options: &TransportOptions) -> Result<Option<Map<String, Value>>> {
    let Some(sandbox) = &options.sandbox else {
        return Ok(None);
    };
    match serde_json::to_value(sandbox)? {
        Value::Object(map) => Ok(Some(map)),
        _ => Ok(Some(Map::new())),
    }
}

/// The `settings` value with `sandbox` merged in (TS `EO({settings}, sandbox)`).
pub(crate) fn build_settings_value(options: &TransportOptions) -> Result<Option<String>> {
    match sandbox_map(options)? {
        None => Ok(options.settings.clone()),
        Some(sandbox) => sandbox_settings(options.settings.as_deref(), &sandbox).map(Some),
    }
}

/// Build the CLI argv (without the executable), in TS `nU.initialize` order.
pub(crate) fn build_cli_args(options: &TransportOptions) -> Result<Vec<String>> {
    let init = crate::internal::delivery::init_deliveries(options);
    let allowed_tools = effective_allowed_tools(options)?;
    let mut args: Vec<String> = [
        "--output-format",
        "stream-json",
        "--verbose",
        "--input-format",
        "stream-json",
    ]
    .map(String::from)
    .to_vec();

    // Rust extension; every other system prompt goes in initialize, as TS.
    if let Some(file) = &options.system_prompt_file {
        args.extend(flag_value("--system-prompt-file", file.path.clone()));
    }

    // TS `vU`'s thinking config: `thinking`, else `maxThinkingTokens`.
    let thinking = match &options.thinking {
        Some(t) => Some((t.r#type, t.budget_tokens, t.display)),
        None => options.max_thinking_tokens.map(|tokens| match tokens {
            0 => (ThinkingConfigType::Disabled, None, None),
            tokens => (ThinkingConfigType::Enabled, Some(tokens), None),
        }),
    };
    if let Some((kind, budget, display)) = thinking {
        args.push(match (kind, budget) {
            (ThinkingConfigType::Enabled, Some(tokens)) => eq("--max-thinking-tokens", tokens),
            (ThinkingConfigType::Disabled, _) => "--thinking=disabled".to_string(),
            _ => "--thinking=adaptive".to_string(),
        });
        if let Some(display) = display.filter(|_| kind != ThinkingConfigType::Disabled) {
            args.push(eq("--thinking-display", serialize_cli_value(&display)?));
        }
    }
    if let Some(effort) = options.effort {
        args.push(eq("--effort", effort.as_cli()));
    }
    if let Some(turns) = options.max_turns.filter(|turns| *turns != 0) {
        args.push(eq("--max-turns", turns));
    }
    if let Some(budget) = options.max_budget_usd {
        args.push(eq("--max-budget-usd", number_to_string(budget)));
    }
    if let Some(task_budget) = &options.task_budget {
        args.push(eq("--task-budget", task_budget.total));
    }
    if let Some(model) = options.model.as_deref().filter(|v| !v.is_empty()) {
        args.push(eq("--model", model));
    }
    if let Some(agent) = options.agent.as_deref().filter(|v| !v.is_empty()) {
        args.push(eq("--agent", agent));
    }
    if !options.betas.is_empty() {
        let betas = options
            .betas
            .iter()
            .map(serialize_cli_value)
            .collect::<Result<Vec<_>>>()?;
        args.push(eq("--betas", betas.join(",")));
    }
    if let Some(schema) = options
        .output_format
        .as_ref()
        .filter(|format| format.get("type").and_then(Value::as_str) == Some("json_schema"))
        .and_then(|format| format.get("schema"))
        .filter(|schema| truthy(Some(schema)))
    {
        args.push(eq("--json-schema", json_stringify(schema)));
    }
    if let Some(file) = options.debug_file.as_deref().filter(|v| !v.is_empty()) {
        args.push(eq("--debug-file", file));
    } else if options.debug {
        args.push("--debug".to_string());
    }
    // `can_use_tool` arrives here as the name `stdio` (`TransportOptions`).
    if let Some(name) = options
        .permission_prompt_tool_name
        .as_deref()
        .filter(|v| !v.is_empty())
    {
        args.push(eq("--permission-prompt-tool", name));
    }
    if let Some(prompts) = options.permission_prompts {
        args.push(eq("--permission-prompts", prompts.as_cli()));
    }
    // With a session store the SDK resolves `continue` itself (TS `vU`
    // passes `continueConversation: sessionStore ? undefined : continue`).
    if options.continue_conversation && !options.session_store_enabled {
        args.push("--continue".to_string());
    }
    if let Some(resume) = options.resume.as_deref().filter(|v| !v.is_empty()) {
        args.push(eq("--resume", resume));
    }
    if !allowed_tools.is_empty() {
        args.push(eq("--allowedTools", allowed_tools.join(",")));
    }
    if !options.disallowed_tools.is_empty() && init.disallowed_tools.is_none() {
        args.push(eq("--disallowedTools", options.disallowed_tools.join(",")));
    }
    if options.tools_preset.is_some() {
        // Any preset object maps to the CLI's `default` tool set.
        args.push("--tools=default".to_string());
    } else if options.tools_set {
        args.push(eq("--tools", options.tools.join(",")));
    }
    // In-process servers are named in initialize (`sdkMcpServers`), never
    // here, as TS. `mcp_servers_config` (a raw string) is a Rust extension.
    if let Some(config) = options
        .mcp_servers_config
        .as_ref()
        .filter(|c| !c.is_empty())
    {
        args.extend(flag_value("--mcp-config", config.clone()));
    } else if init.mcp_servers.is_none() {
        let external: Map<String, Value> = crate::internal::delivery::external_mcp_servers(options)
            .map(|(name, config)| Ok((name.clone(), serde_json::to_value(config)?)))
            .collect::<Result<_>>()?;
        if !external.is_empty() {
            let config = serde_json::json!({ "mcpServers": external });
            args.extend(flag_value("--mcp-config", json_stringify(&config)));
        }
    }
    if let Some(sources) = &options.setting_sources {
        args.push(eq("--setting-sources", serialize_setting_sources(sources)?));
    }
    if options.strict_mcp_config {
        args.push("--strict-mcp-config".to_string());
    }
    if let Some(mode) = options.permission_mode {
        args.push(eq("--permission-mode", serialize_cli_value(&mode)?));
    }
    if options.allow_dangerously_skip_permissions {
        args.push("--allow-dangerously-skip-permissions".to_string());
    }
    if let Some(fallback) = options.fallback_model.as_deref().filter(|v| !v.is_empty()) {
        args.push(eq("--fallback-model", fallback));
    }
    if options.include_hook_events {
        args.push("--include-hook-events".to_string());
    }
    if options.include_partial_messages {
        args.push("--include-partial-messages".to_string());
    }
    if options.session_store_enabled {
        args.push("--session-mirror".to_string());
    }
    if let Some(root) = &options.project_config_root {
        args.push(eq("--project-config-root", root));
    }
    if init.additional_directories.is_none() {
        for dir in &options.add_dirs {
            args.push(eq("--add-dir", dir));
        }
    }
    if init.await_initialize() {
        args.push("--await-initialize".to_string());
    }
    if !init.plugins_via_initialize {
        for plugin in &options.plugins {
            if plugin.r#type != "local" {
                return Err(ClaudeSDKError::Other(format!(
                    "Unsupported plugin type: {}",
                    plugin.r#type
                )));
            }
            args.push(if plugin.skip_mcp_discovery == Some(true) {
                eq("--plugin-dir-no-mcp", &plugin.path)
            } else {
                eq("--plugin-dir", &plugin.path)
            });
        }
    }
    if options.fork_session {
        args.push("--fork-session".to_string());
    }
    if let Some(at) = options
        .resume_session_at
        .as_deref()
        .filter(|v| !v.is_empty())
    {
        args.push(eq("--resume-session-at", at));
    }
    // `Some("")` is forwarded so the CLI rejects it, as TS (`!== undefined`).
    if let Some(drops) = options.resume_drops_turn.as_deref() {
        args.push(eq("--resume-drops-turn", drops));
    }
    if let Some(session_id) = options.session_id.as_deref().filter(|v| !v.is_empty()) {
        args.push(eq("--session-id", session_id));
    }
    if !options.persist_session {
        args.push("--no-session-persistence".to_string());
    }
    let fields = init.initialize_fields();
    if !fields.is_empty() {
        args.push(eq("--initialize-fields", fields.join(",")));
    }
    if init.managed_settings.is_some() {
        args.push("--managed-settings-in-initialize".to_string());
    } else if let Some(managed) = &options.managed_settings {
        args.extend(flag_value("--managed-settings", json_stringify(managed)));
    }

    // `extraArgs` as a JS object (a repeated flag keeps its first place and
    // last value), then `settings`, with `sandbox` merged in (TS `EO`).
    let mut extra = Map::new();
    for (flag, value) in &options.extra_args {
        extra.insert(
            flag.clone(),
            value.clone().map_or(Value::Null, Value::String),
        );
    }
    // TS `vU`: `{...extraArgs, ...(workload && {workload})}`.
    if let Some(workload) = options.workload.as_deref().filter(|w| !w.is_empty()) {
        extra.insert("workload".to_string(), Value::from(workload));
    }
    if init.settings.is_none() {
        if let Some(settings) = options.settings.as_deref().filter(|s| !s.is_empty()) {
            extra.insert("settings".to_string(), Value::from(settings));
        }
        if let Some(sandbox) = sandbox_map(options)? {
            let settings =
                sandbox_settings(extra.get("settings").and_then(Value::as_str), &sandbox)?;
            extra.insert("settings".to_string(), Value::String(settings));
        }
    }
    for (flag, value) in crate::sessions::js::js_key_order(extra) {
        match value {
            Value::String(value) => args.extend(flag_value(&format!("--{flag}"), value)),
            _ => args.push(format!("--{flag}")),
        }
    }

    Ok(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TS `EO`'s `allowRead` filter under node's `path.win32` (Windows):
    /// drive letters and both separators, case-insensitive. Expected values
    /// from node v26 running the copied TS `Xoe`/`Joe`/filter with
    /// `path.win32` and this home.
    #[test]
    fn win32_deny_read_drops_covered_allow_read_entries() {
        let paths = NodePaths {
            win32: true,
            cwd: "C:\\Work".into(),
            home: "C:\\Users\\Me".into(),
        };
        let mut allow = serde_json::json!([
            "c:/secret/sub",
            "C:\\Secrets",
            "D:\\secret",
            "~\\.SSH\\config",
            "C:\\Users\\me\\.ssh2",
            "C:\\*\\x",
            "rel\\dir",
            "\\\\srv\\share\\x",
            7
        ]);
        let deny = serde_json::json!(["C:\\Secret", "~/.ssh/**"]);
        let allow_read = allow.as_array_mut().unwrap();
        paths.drop_denied(deny.as_array().unwrap(), allow_read);
        assert_eq!(
            serde_json::to_string(allow_read).unwrap(),
            r#"["C:\\Secrets","D:\\secret","C:\\Users\\me\\.ssh2","\\\\srv\\share\\x",7]"#
        );
        assert_eq!(
            paths.forms(" ~\\Docs\\** "),
            ["c:\\users\\me\\docs\\", "c:\\users\\me\\docs\\** "]
        );
    }
}
