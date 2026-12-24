//! The CLI's OAuth credentials as the macOS Keychain holds them, read the way
//! TS `qpt` does when it seeds a store-backed resume: the item, and, when
//! the item points at an encrypted overflow item, the two merged.

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::time::Duration;

use crate::error::{ClaudeSDKError, Result};
use crate::sessions::js::{
    from_utf16_units, json_parse_keeping, json_stringify_keeping, prop, strict_eq, truthy,
    utf16_cmp, utf16_units,
};

/// TS `wpt`: the `security` exit status for "item not found".
const ITEM_NOT_FOUND: i32 = 44;

/// TS `qpt`: the credentials JSON, `None` off macOS or when the Keychain
/// has no usable item. Errors only where TS throws (an unapproved
/// `CLAUDE_CODE_CUSTOM_OAUTH_URL`).
pub(crate) async fn read_credentials() -> Result<Option<String>> {
    if !cfg!(target_os = "macos") {
        return Ok(None);
    }
    let service = service_name("-credentials")?;
    let Some(stdout) = security(&service).await.stdout else {
        return Ok(None);
    };
    let item = json_parse_keeping(&stdout);
    let Some(slot) = item
        .as_ref()
        .and_then(overflow_pointer)
        .map(|(slot, _)| slot.to_string())
    else {
        return Ok(Some(stdout));
    };
    let item = item.expect("a pointer comes from a parsed item");
    let overflow = security(&format!("{service}-overflow-{slot}")).await;
    Ok(merge_item(&item, &overflow)?.map(|data| json_stringify_keeping(&Value::Object(data))))
}

/// What TS `Cie` resolves to: the exit status (`None` when `security` did
/// not run, or was killed by the timeout) and the trimmed output, `None`
/// when empty or on failure.
pub(crate) struct SecurityOutput {
    pub(crate) exit_code: Option<i32>,
    pub(crate) stdout: Option<String>,
}

/// TS `Cie` (0.3.358 `hde`): `security find-generic-password -a <account>
/// -w -s <service>` with a 5 s timeout, run through `/usr/bin/env` with only
/// the absolute `PATH` entries (TS `ek`) and `/` as the working directory, so
/// a relative `PATH` entry cannot pick the binary.
async fn security(service: &str) -> SecurityOutput {
    let failed = |exit_code| SecurityOutput {
        exit_code,
        stdout: None,
    };
    let path = std::env::var_os("PATH").unwrap_or_default();
    let Ok(child) = tokio::process::Command::new("/usr/bin/env")
        .arg(format!(
            "PATH={}",
            absolute_path_entries(&path.to_string_lossy())
        ))
        .current_dir("/")
        .args([
            "security",
            "find-generic-password",
            "-a",
            &keychain_account(),
            "-w",
            "-s",
            service,
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
    else {
        return failed(None);
    };
    let Ok(Ok(output)) =
        tokio::time::timeout(Duration::from_millis(5000), child.wait_with_output()).await
    else {
        return failed(None);
    };
    if !output.status.success() {
        return failed(output.status.code());
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let trimmed = crate::sessions::prompt::js_trim(&text);
    SecurityOutput {
        exit_code: Some(0),
        stdout: (!trimmed.is_empty()).then(|| trimmed.to_string()),
    }
}

/// TS `ek`: the absolute entries of a POSIX `PATH`, else `/usr/bin`.
fn absolute_path_entries(path: &str) -> String {
    let kept: Vec<&str> = path.split(':').filter(|p| p.starts_with('/')).collect();
    if kept.is_empty() {
        "/usr/bin".to_string()
    } else {
        kept.join(":")
    }
}

/// TS `mie`: `$USER`, else the login name, kept only when it is
/// `[a-zA-Z0-9._-]+`.
fn keychain_account() -> String {
    const FALLBACK: &str = "claude-code-user";
    let name = std::env::var("USER")
        .ok()
        .filter(|user| !user.is_empty())
        .or_else(login_name);
    match name {
        Some(name)
            if !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')) =>
        {
            name
        }
        _ => FALLBACK.to_string(),
    }
}

/// `os.userInfo().username`.
#[cfg(unix)]
fn login_name() -> Option<String> {
    let mut buffer = vec![0 as libc::c_char; 16 * 1024];
    // SAFETY: zeroed `passwd` is a valid out-parameter; the buffer outlives
    // every pointer `getpwuid_r` stores in it, and `pw_name` is read only
    // when the call succeeded.
    unsafe {
        let mut entry: libc::passwd = std::mem::zeroed();
        let mut result = std::ptr::null_mut();
        let rc = libc::getpwuid_r(
            libc::getuid(),
            &mut entry,
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut result,
        );
        if rc != 0 || result.is_null() || entry.pw_name.is_null() {
            return None;
        }
        Some(
            std::ffi::CStr::from_ptr(entry.pw_name)
                .to_string_lossy()
                .into_owned(),
        )
    }
}

#[cfg(not(unix))]
fn login_name() -> Option<String> {
    None
}

/// TS `gie`: `Claude Code<oauth suffix><suffix>`, plus `-<8 hex of
/// sha256>` of the secure-storage (or config) dir when one is set.
fn service_name(suffix: &str) -> Result<String> {
    let var = |name: &str| std::env::var(name).ok();
    // TS `HB().OAUTH_FILE_SUFFIX`.
    let oauth_suffix = match var("CLAUDE_CODE_CUSTOM_OAUTH_URL").filter(|url| !url.is_empty()) {
        Some(url) => {
            if url.strip_suffix('/').unwrap_or(&url) != "https://claude.fedstart.com" {
                return Err(ClaudeSDKError::Other(
                    "CLAUDE_CODE_CUSTOM_OAUTH_URL is not an approved endpoint.".to_string(),
                ));
            }
            "-custom-oauth"
        }
        None => "",
    };
    let config_dir = var("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty());
    let (plain, dir) = match var("CLAUDE_SECURESTORAGE_CONFIG_DIR") {
        Some(dir) => (dir.is_empty(), dir),
        None => (
            config_dir.is_none(),
            // TS `jt()`.
            config_dir.unwrap_or_else(|| {
                super::session_resume::node_resolve(
                    &super::session_resume::node_homedir(),
                    ".claude",
                )
                .to_string_lossy()
                .into_owned()
            }),
        ),
    };
    let hash = if plain {
        String::new()
    } else {
        format!("-{}", &sha256_hex(&crate::sessions::paths::nfc(&dir))[..8])
    };
    Ok(format!("Claude Code{oauth_suffix}{suffix}{hash}"))
}

fn sha256_hex(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// TS `aR`: the item's `keychainOverflow` pointer, `(slot, key)`.
fn overflow_pointer(item: &Value) -> Option<(&str, &str)> {
    let pointer = prop(Some(item), "keychainOverflow")?;
    let slot = prop(Some(pointer), "slot")?.as_str()?;
    let key = prop(Some(pointer), "key")?.as_str()?;
    matches!(slot, "a" | "b").then_some((slot, key))
}

/// TS `lR`: the item without its overflow bookkeeping.
fn without_pointer(item: &Map<String, Value>) -> Map<String, Value> {
    let mut data = item.clone();
    data.shift_remove("keychainOverflow");
    data.shift_remove("keychainOlderVersionAt");
    data
}

/// TS `hie` for a fresh cache: the item with its overflow merged in; the
/// item alone when the overflow item is missing or unreadable but
/// `security` exited 0 or 44; otherwise nothing.
pub(crate) fn merge_item(
    item: &Value,
    overflow: &SecurityOutput,
) -> Result<Option<Map<String, Value>>> {
    let (Some(object), Some((_, key))) = (item.as_object(), overflow_pointer(item)) else {
        return Ok(None);
    };
    let sections = overflow
        .stdout
        .as_deref()
        .and_then(|data| decrypt(key, data))
        .filter(|sections| !sections.is_null());
    match sections {
        Some(sections) => merge_sections(object, &sections).map(Some),
        None => {
            Ok(matches!(overflow.exit_code, Some(0 | ITEM_NOT_FOUND))
                .then(|| without_pointer(object)))
        }
    }
}

/// TS `cie`: AES-256-GCM over `iv(12) | ciphertext | tag(16)`, base64 as
/// node decodes it; the plaintext parsed as JSON.
pub(crate) fn decrypt(key: &str, data: &str) -> Option<Value> {
    use aes_gcm::aead::{Aead, KeyInit, Payload};
    let key = node_base64(key);
    let data = node_base64(data);
    if key.len() != 32 || data.len() < 16 {
        return None;
    }
    let (iv, tag) = (&data[..12], &data[data.len() - 16..]);
    let ciphertext = data.get(12..data.len() - 16).unwrap_or_default();
    let cipher = aes_gcm::Aes256Gcm::new_from_slice(&key).ok()?;
    let plaintext = cipher
        .decrypt(
            aes_gcm::Nonce::from_slice(iv),
            Payload {
                msg: &[ciphertext, tag].concat(),
                aad: &[],
            },
        )
        .ok()?;
    json_parse_keeping(&String::from_utf8_lossy(&plaintext))
}

/// `Buffer.from(text, "base64")`: both alphabets, other characters
/// skipped, stopping at the first `=`.
pub(crate) fn node_base64(text: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut bits, mut count) = (0u32, 0u32);
    for c in text.chars() {
        let value = match c {
            'A'..='Z' => c as u32 - 'A' as u32,
            'a'..='z' => c as u32 - 'a' as u32 + 26,
            '0'..='9' => c as u32 - '0' as u32 + 52,
            '+' | '-' => 62,
            '/' | '_' => 63,
            '=' => break,
            _ => continue,
        };
        bits = (bits << 6) | value;
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
            bits &= (1 << count) - 1;
        }
    }
    out
}

/// How a credentials section moves between items (TS `bU`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Login,
    AccountGrant,
    Stays,
    Grows,
    MemberGrant,
    OrganizationMoves,
    OrganizationStays,
}

/// TS `bU` over its table `Cpt`.
fn section_kind(name: &str, value: &Value) -> Section {
    if name.starts_with("trusted") {
        return Section::Stays;
    }
    match name {
        "claudeAiOauth" => Section::Login,
        "designOauth" | "chatHistoryOauth" | "cloudSessionsOauth" => Section::AccountGrant,
        "cloudSessionsSignInEnded"
        | "removedHybridSignIn"
        | "organizationUuid"
        | "gatewayTrust"
        | "gatewayAllowlistEntries"
        | "slackTag"
        | "mcpDiscoveryCacheKey" => Section::Stays,
        "coworkRemoteDevice"
        | "mcpOAuth"
        | "mcpOAuthClientConfig"
        | "pluginSecrets"
        | "mcpXaaIdp"
        | "mcpXaaIdpConfig" => Section::Grows,
        "pastedHostTokens" | "sealedHostTokens" => Section::MemberGrant,
        "enterpriseGateway" => Section::OrganizationMoves,
        _ if prop(Some(value), "organizationUuid").is_some()
            && prop(Some(value), "accountUuid").is_some() =>
        {
            Section::OrganizationStays
        }
        _ => Section::MemberGrant,
    }
}

/// TS `iR`: the first 16 hex digits of the sha256 of the JSON.
fn digest(value: &Value) -> String {
    sha256_hex(&json_stringify_keeping(value))[..16].to_string()
}

/// TS `iie`: the digest of the item's organization-scoped sections.
fn member_digest(data: &Map<String, Value>) -> String {
    let mut names: Vec<String> = data
        .iter()
        .filter(|(name, value)| section_kind(name, value) == Section::OrganizationStays)
        .map(|(name, value)| {
            json_stringify_keeping(&Value::Array(vec![
                Value::String(name.clone()),
                value["organizationUuid"].clone(),
                value["accountUuid"].clone(),
            ]))
        })
        .collect();
    names.sort_by(|a, b| utf16_cmp(a, b));
    digest(&Value::Array(
        names.into_iter().map(Value::String).collect(),
    ))
}

/// `Object.entries(v)` for a JSON value: an object's properties, an array's
/// or a string's indices (each UTF-16 unit, a lone surrogate kept).
fn entries(value: Option<&Value>) -> Vec<(String, Value)> {
    match value {
        Some(Value::Object(map)) => map.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        Some(Value::Array(items)) => items
            .iter()
            .enumerate()
            .map(|(i, v)| (i.to_string(), v.clone()))
            .collect(),
        Some(Value::String(text)) => utf16_units(text, true)
            .into_iter()
            .enumerate()
            .map(|(i, unit)| {
                (
                    i.to_string(),
                    Value::String(from_utf16_units(&[unit], true)),
                )
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// TS `pie`: the item's sections plus the overflow's, by section kind.
/// Errors where TS throws: a growing section that is `null` in the
/// overflow (`Object.entries(null)`).
fn merge_sections(item: &Map<String, Value>, sections: &Value) -> Result<Map<String, Value>> {
    let data = without_pointer(item);
    let pointer_field = |name| prop(item.get("keychainOverflow"), name);
    let organization = data.get("organizationUuid");
    let empty_organization = organization == Some(&Value::String(String::new()));
    let login_matches = if data.get("claudeAiOauth").is_none() || empty_organization {
        pointer_field("login").is_some()
            && strict_eq(pointer_field("organizationUuid"), organization)
    } else {
        let login = digest(&Value::Array(vec![data["claudeAiOauth"].clone()]));
        strict_eq(pointer_field("login"), Some(&Value::String(login)))
    };
    let member = member_digest(&data);
    let member_matches = strict_eq(
        pointer_field("member"),
        Some(&Value::String(member.clone())),
    ) && if member == member_digest(&Map::new()) {
        login_matches
    } else {
        organization.is_some()
    };
    let mut merged = data.clone();
    if empty_organization {
        merged.shift_remove("organizationUuid");
    }
    for (name, value) in entries(Some(sections)) {
        let kind = section_kind(&name, &value);
        if kind == Section::Grows {
            if value.is_null() {
                return Err(ClaudeSDKError::Other(
                    "Cannot convert undefined or null to object".to_string(),
                ));
            }
            let mut grown: Map<String, Value> = entries(Some(&value)).into_iter().collect();
            let own = merged.get(&name).filter(|v| !v.is_null());
            for (entry, own_value) in entries(own) {
                if name != "mcpOAuth"
                    || truthy(prop(Some(&own_value), "accessToken"))
                    || !grown.contains_key(&entry)
                {
                    let next = match grown.get(&entry) {
                        Some(theirs) if name == "pluginSecrets" => Value::Object(
                            entries(Some(theirs))
                                .into_iter()
                                .chain(entries(Some(&own_value)))
                                .collect(),
                        ),
                        _ => own_value,
                    };
                    grown.insert(entry, next);
                }
            }
            merged.insert(name, Value::Object(grown));
        } else if kind != Section::Stays
            && (if kind == Section::MemberGrant {
                member_matches
            } else {
                login_matches
            })
            && !merged.contains_key(&name)
        {
            merged.insert(name, value);
        }
    }
    Ok(merged)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn security_runs_with_only_absolute_path_entries() {
        assert_eq!(
            absolute_path_entries("bin:/usr/bin:.:/opt/x"),
            "/usr/bin:/opt/x"
        );
        assert_eq!(absolute_path_entries(""), "/usr/bin");
        assert_eq!(absolute_path_entries("./a:b"), "/usr/bin");
    }

    /// An item whose overflow holds an older `mcpOAuth` server and a section
    /// the login owns. Expected output from node running TS `hie` on the
    /// same item and ciphertext.
    #[test]
    fn overflow_sections_merge_into_the_item() {
        let item = json_parse_keeping(
            r#"{"claudeAiOauth":{"accessToken":"a"},"mcpOAuth":{"s1":{"accessToken":"new"}},"keychainOverflow":{"slot":"a","key":"BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=","login":"20affdc390881db2"}}"#,
        )
        .unwrap();
        let sealed = "AwMDAwMDAwMDAwMDXtzOYCpnHzcOKGFmkHWMPc8Gm83V9vcVXK3T3oiALpqLhRJO/9nYbOz7eSe3tcUkREd2t/rWUhxJRgyZHFSqFYrPGRzK1R12J6nW8qD/5gmGiL1XMFIzAc4iuLYQa3VjouAKhcIMAjYL8NHfxahK6OqZtll1b5Zx";
        let read = |exit_code, stdout: Option<&str>| {
            merge_item(
                &item,
                &SecurityOutput {
                    exit_code,
                    stdout: stdout.map(str::to_string),
                },
            )
            .unwrap()
            .map(|data| json_stringify_keeping(&Value::Object(data)))
        };
        assert_eq!(
            read(Some(0), Some(sealed)).as_deref(),
            Some(
                r#"{"claudeAiOauth":{"accessToken":"a"},"mcpOAuth":{"s1":{"accessToken":"new"},"s2":{"accessToken":"x"}},"designOauth":{"t":1}}"#
            )
        );
        // No overflow item: the item alone when `security` said "not
        // found", nothing when it failed otherwise.
        assert_eq!(
            read(Some(ITEM_NOT_FOUND), None).as_deref(),
            Some(
                r#"{"claudeAiOauth":{"accessToken":"a"},"mcpOAuth":{"s1":{"accessToken":"new"}}}"#
            )
        );
        assert_eq!(read(Some(1), None), None);
    }

    /// TS `pie`, from node v26: a string section spreads into its UTF-16
    /// units (an emoji's halves stay lone surrogates), parsed lone
    /// surrogates stay, and the login digest hashes their escapes. A
    /// growing section that is `null` throws.
    #[test]
    fn sections_keep_lone_surrogates_as_ts() {
        let merge = |item: &str, sections: &str| {
            let item = json_parse_keeping(item).unwrap();
            merge_sections(
                item.as_object().unwrap(),
                &json_parse_keeping(sections).unwrap(),
            )
            .map(|data| json_stringify_keeping(&Value::Object(data)))
        };
        assert_eq!(
            merge(
                r#"{"mcpOAuth":"😀","pluginSecrets":"😀x","claudeAiOauth":{"accessToken":"a\ud800"},"keychainOverflow":{"slot":"a","key":"k","login":"c1e5b9fce2416406"}}"#,
                r#"{"mcpOAuth":"a😀","pluginSecrets":{"0":{"a":1},"9":2},"designOauth":{"t":"\udfff"}}"#,
            )
            .unwrap(),
            r#"{"mcpOAuth":{"0":"a","1":"\ud83d","2":"\ude00"},"pluginSecrets":{"0":{"0":"\ud83d","a":1},"1":"\ude00","2":"x","9":2},"claudeAiOauth":{"accessToken":"a\ud800"},"designOauth":{"t":"\udfff"}}"#
        );
        let error = merge(
            r#"{"mcpOAuth":{},"keychainOverflow":{"slot":"a","key":"k"}}"#,
            r#"{"mcpOAuth":null}"#,
        )
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "Cannot convert undefined or null to object"
        );
    }
}
