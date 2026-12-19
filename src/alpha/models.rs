//! `matchDeniedModels`: a port of the CLI's `deniedModels` matcher (TS
//! bundle `p6`, `lb`, `Rs`, `J8e`).

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::LazyLock;

const FAMILIES: [&str; 4] = ["sonnet", "opus", "haiku", "fable"];
const ALIASES: [&str; 9] = [
    "sonnet",
    "opus",
    "haiku",
    "fable",
    "best",
    "sonnet[1m]",
    "opus[1m]",
    "fable[1m]",
    "opusplan",
];
const REGIONS: [&str; 7] = ["us", "eu", "apac", "jp", "au", "us-gov", "global"];
const NOT_A_LIST: &str = "\"deniedModels\" was present but is not a list of model names, so it was ignored and blocks no models until it is fixed.";

static CONTEXT_TAG_END: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[[12]m\]$").unwrap());
static CONTEXT_TAGS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\[(1|2)m\]").unwrap());
static PROVIDER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:([a-z-]+)\.)?anthropic\.(claude-.*)$").unwrap());
static KNOWN_TRAILER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:-fast|-latest)?(?:-v\d{1,3}@\d{8}|[-@]\d{8})?(?:-v\d{1,3}(?::\d{1,3})?)?$")
        .unwrap()
});
static DOTTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d)\.(\d)").unwrap());
static FAMILY_VERSION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"^({})\s+(\d+)(?:\.(\d+))?$", FAMILIES.join("|"))).unwrap()
});

/// What [`match_denied_models`] answers (TS `DeniedModelsMatch`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct DeniedModelsMatch {
    /// For each model asked about, in order: whether an entry blocks it.
    pub denied: Vec<bool>,
    /// Why an entry was ignored, or what one blocks where that may surprise.
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
struct ModelId {
    family: String,
    major: u32,
    minor: Option<u32>,
    base: String,
    trailer: Option<String>,
}

enum Entry {
    Literal(String),
    Family(String),
    Model(ModelId),
}

/// Alpha (TS `@alpha`): say which of `models` a managed `deniedModels` list
/// blocks, without spawning the CLI (TS `matchDeniedModels`). Pass
/// `effective["deniedModels"]` from [`super::resolve_settings`]. Nothing
/// fails: a bad list or entry is ignored and noted in `warnings`.
///
/// Not the CLI's enforcement: `true` means this CLI version refuses the model
/// too; `false` promises nothing (aliases, `modelOverrides` and other names
/// are judged by the CLI alone).
pub fn match_denied_models(models: &[&str], denied_models: Option<&Value>) -> DeniedModelsMatch {
    let entries = match denied_models {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(entries)) => entries.clone(),
        Some(_) => {
            return DeniedModelsMatch {
                denied: vec![false; models.len()],
                warnings: vec![NOT_A_LIST.to_string()],
            }
        }
    };
    let mut warnings = Vec::new();
    let mut strings = Vec::new();
    for entry in &entries {
        match entry {
            Value::String(text) => strings.push(text.as_str()),
            other => warnings.push(format!(
                "\"deniedModels\" contained a non-string entry ({}); the entry was ignored.",
                js_typeof(other)
            )),
        }
    }
    warnings.extend(strings.iter().filter_map(|entry| parse_entry(entry).1));
    let mut seen = std::collections::HashSet::new();
    warnings.retain(|warning| seen.insert(warning.clone()));
    DeniedModelsMatch {
        denied: models
            .iter()
            .map(|model| is_denied(model, &strings))
            .collect(),
        warnings,
    }
}

fn js_typeof(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) | Value::Object(_) => "object",
    }
}

fn is_denied(model: &str, entries: &[&str]) -> bool {
    let name = CONTEXT_TAGS.replace_all(model.trim(), "").to_lowercase();
    let id = parse_model_id(&name);
    entries.iter().any(|entry| match parse_entry(entry).0 {
        Some(Entry::Literal(value)) => name == value,
        Some(Entry::Family(family)) => {
            id.as_ref().is_some_and(|id| id.family == family) || contains_word(&name, &family)
        }
        Some(Entry::Model(entry)) => id.as_ref().is_some_and(|id| model_matches(&entry, id)),
        None => false,
    })
}

fn model_matches(entry: &ModelId, id: &ModelId) -> bool {
    if entry.family != id.family || entry.major != id.major {
        return false;
    }
    if entry
        .minor
        .is_some_and(|minor| id.minor.unwrap_or(0) != minor)
    {
        return false;
    }
    let Some(trailer) = &entry.trailer else {
        return true;
    };
    let other = id.trailer.as_deref().unwrap_or("");
    other == trailer || other.starts_with(&format!("{trailer}-"))
}

/// `needle` appears in `text` with no letter or digit on either side.
fn contains_word(text: &str, needle: &str) -> bool {
    let bytes = text.as_bytes();
    text.match_indices(needle).any(|(start, _)| {
        let end = start + needle.len();
        (start == 0 || !bytes[start - 1].is_ascii_alphanumeric())
            && (end == bytes.len() || !bytes[end].is_ascii_alphanumeric())
    })
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// Control characters as `?`, cut to 128 characters.
fn shown(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .map(|c| {
            if (c as u32) < 0x20 || (0x7f..=0x9f).contains(&(c as u32)) {
                '?'
            } else {
                c
            }
        })
        .collect();
    if cleaned.chars().count() > 128 {
        format!("{}…", cleaned.chars().take(128).collect::<String>())
    } else {
        cleaned
    }
}

/// The entry an item of `deniedModels` stands for, and the warning on it.
fn parse_entry(raw: &str) -> (Option<Entry>, Option<String>) {
    let lowered = raw.trim().to_lowercase();
    let name = CONTEXT_TAGS.replace_all(&lowered, "").trim().to_string();
    let tag_note = if name != lowered {
        " Context-size tags such as [1m] are ignored: the entry blocks the model at every context size."
    } else {
        ""
    };
    if name.is_empty() {
        return (
            None,
            Some("An empty deniedModels entry was ignored.".to_string()),
        );
    }
    if FAMILIES.contains(&name.as_str()) {
        let warning = (!tag_note.is_empty()).then(|| {
            format!(
                "\"{}\" blocks every {} model.{tag_note}",
                shown(raw),
                capitalize(&name)
            )
        });
        return (Some(Entry::Family(name)), warning);
    }
    if ALIASES.contains(&name.as_str()) || name == "default" {
        return (None, Some(format!("\"{}\" was ignored: it names a different model depending on the release and settings. Name the model instead, for example \"claude-opus-5-5\".", shown(raw))));
    }
    let parsed = parse_model_id(&name);
    let spelled = if parsed.is_some() || name.starts_with("claude-") {
        name.clone()
    } else {
        format!("claude-{name}")
    };
    let id = parsed.or_else(|| {
        (spelled != name)
            .then(|| parse_model_id(&spelled))
            .flatten()
    });
    if let Some(id) = id {
        let rest = spelled
            .rfind(&id.base)
            .map(|at| &spelled[at + id.base.len()..])
            .unwrap_or("");
        let rest_note = if id.trailer.is_none() && !rest.is_empty() {
            format!(" \"{}\" is ignored.", shown(rest))
        } else {
            String::new()
        };
        let warning = (!tag_note.is_empty() || !rest_note.is_empty()).then(|| {
            let blocks = match id.minor {
                None => format!("every {} {}.x model", capitalize(&id.family), id.major),
                Some(minor) => format!(
                    "{} {}.{minor} in every spelling and snapshot",
                    capitalize(&id.family),
                    id.major
                ),
            };
            format!("\"{}\" blocks {blocks}.{rest_note}{tag_note}", shown(raw))
        });
        return (Some(Entry::Model(id)), warning);
    }
    let warning = literal_warning(raw, &name);
    (Some(Entry::Literal(name)), Some(warning))
}

fn literal_warning(raw: &str, name: &str) -> String {
    let base = format!(
        "\"{}\" blocks only the exact model name \"{}\"; other spellings of the same model are not blocked.",
        shown(raw),
        shown(name)
    );
    let hyphenated = DOTTED.replace_all(name, "$1-$2");
    if hyphenated != name {
        let id = if hyphenated.starts_with("claude-") {
            hyphenated.to_string()
        } else {
            format!("claude-{hyphenated}")
        };
        if parse_model_id(&id).is_some() {
            return format!(
                "{base} To block a version, write it with a hyphen: \"{}\".",
                shown(&id)
            );
        }
    }
    if let Some(caps) = FAMILY_VERSION.captures(name) {
        let (family, major) = (&caps[1], &caps[2]);
        return match caps.get(3) {
            Some(minor) => format!(
                "{base} To block a version, write its model ID, for example \"claude-{family}-{major}-{}\".",
                minor.as_str()
            ),
            None => format!(
                "{base} To block only version {major}, write \"claude-{family}-{major}-0\"; \"claude-{family}-{major}\" blocks every {} {major}.x model.",
                capitalize(family)
            ),
        };
    }
    if !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase()) {
        return match FAMILIES.iter().find(|family| osa_distance(name, family) == 1) {
            Some(family) => format!(
                "{base} If you meant the {} family, write \"{family}\".",
                capitalize(family)
            ),
            None => format!(
                "{base} To block a model family other than sonnet, opus, haiku or fable, list its versioned IDs."
            ),
        };
    }
    base
}

/// Optimal string alignment distance (ASCII input).
fn osa_distance(a: &str, b: &str) -> usize {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    d[0] = (0..=b.len()).collect();
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
}

/// A run of exactly one or two digits at the start of `text` (JS
/// `\d{1,2}(?!\d)`): its value and length.
fn short_number(text: &str) -> Option<(u32, usize)> {
    let len = text.bytes().take_while(u8::is_ascii_digit).count();
    (1..=2)
        .contains(&len)
        .then(|| (text[..len].parse().unwrap(), len))
}

fn letters(text: &str) -> usize {
    text.bytes().take_while(u8::is_ascii_lowercase).count()
}

/// `(family, major, minor, base length)` of a model id's leading name
/// (`claude-opus-4-5` or the legacy `claude-3-5-sonnet`).
fn model_base(id: &str) -> Option<(String, u32, Option<u32>, usize)> {
    let rest = id.strip_prefix("claude-")?;
    let start = "claude-".len();
    let family_len = letters(rest);
    if family_len > 0 {
        let after = rest[family_len..].strip_prefix('-')?;
        let (major, major_len) = short_number(after)?;
        let mut end = start + family_len + 1 + major_len;
        let minor = id[end..]
            .strip_prefix('-')
            .and_then(short_number)
            .map(|(minor, len)| {
                end += 1 + len;
                minor
            });
        return Some((rest[..family_len].to_string(), major, minor, end));
    }
    let (major, major_len) = short_number(rest)?;
    let after_major = start + major_len;
    // With the minor first, then without it, as the regex backtracks.
    let with_minor = id[after_major..]
        .strip_prefix('-')
        .and_then(short_number)
        .map(|(minor, len)| (Some(minor), after_major + 1 + len));
    for (minor, at) in with_minor.into_iter().chain([(None, after_major)]) {
        if let Some(family_rest) = id[at..].strip_prefix('-') {
            let len = letters(family_rest);
            if len > 0 {
                return Some((family_rest[..len].to_string(), major, minor, at + 1 + len));
            }
        }
    }
    None
}

fn parse_model_id(raw: &str) -> Option<ModelId> {
    let lowered = raw.trim().to_lowercase();
    if lowered.is_empty() || lowered.chars().any(char::is_whitespace) {
        return None;
    }
    let mut id = CONTEXT_TAG_END.replace(&lowered, "").to_string();
    if let Some(slash) = id.rfind('/') {
        id = id[slash + 1..].to_string();
    }
    if let Some(caps) = PROVIDER.captures(&id) {
        if caps
            .get(1)
            .is_some_and(|region| !REGIONS.contains(&region.as_str()))
        {
            return None;
        }
        id = caps[2].to_string();
    }
    let (family, major, minor, base_len) = model_base(&id)?;
    let rest = &id[base_len..];
    if !rest.is_empty() && !rest.starts_with(['-', '@']) {
        return None;
    }
    let trailer = (!KNOWN_TRAILER.is_match(rest)).then(|| rest.to_string());
    Some(ModelId {
        family,
        major,
        minor,
        base: id[..base_len].to_string(),
        trailer,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn matches_families_versions_and_literals_like_the_cli() {
        let denied = json!(["haiku", "claude-opus-4", "opus 4.5", "best", 3, "sonet"]);
        let result = match_denied_models(
            &[
                "claude-haiku-4-5-20251001",
                "claude-opus-4-1",
                "us.anthropic.claude-opus-4-20250514-v1:0",
                "claude-opus-5",
                "opus 4.5",
                "claude-sonnet-4-5",
            ],
            Some(&denied),
        );
        assert_eq!(result.denied, [true, true, true, false, true, false]);
        assert_eq!(
            result.warnings,
            [
                "\"deniedModels\" contained a non-string entry (number); the entry was ignored.",
                "\"opus 4.5\" blocks only the exact model name \"opus 4.5\"; other spellings of the same model are not blocked. To block a version, write its model ID, for example \"claude-opus-4-5\".",
                "\"best\" was ignored: it names a different model depending on the release and settings. Name the model instead, for example \"claude-opus-5-5\".",
                "\"sonet\" blocks only the exact model name \"sonet\"; other spellings of the same model are not blocked. If you meant the Sonnet family, write \"sonnet\".",
            ]
        );
    }

    #[test]
    fn a_non_list_blocks_nothing() {
        let result = match_denied_models(&["claude-opus-4"], Some(&json!("opus")));
        assert_eq!(result.denied, [false]);
        assert_eq!(result.warnings, [NOT_A_LIST]);
    }
}
