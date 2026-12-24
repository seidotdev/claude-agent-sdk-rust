//! TS `readUsageStats` (`wSt` → `Mue`): Claude Code's `/stats`, counted from
//! the transcripts under `<config>/projects` and the totals `/stats` saved in
//! `<config>/stats-cache.json`. It writes nothing.

use crate::error::{ClaudeSDKError, Result};
use crate::sessions::js::{json_parse, prop, truthy};
use crate::sessions::js_date::{js_date_parse, local_to_utc};
use crate::sessions::paths::claude_config_home_dir;
use crate::sessions::prompt::is_js_space;
use chrono::{DateTime, Local, NaiveDate, Timelike};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs::{self, File, Metadata};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::time::UNIX_EPOCH;

const MS_PER_DAY: i64 = 86_400_000;
const MS_PER_HOUR: i64 = 3_600_000;
/// TS `vF`: the `dailyModelTokensVersion` whose saved totals the scan trusts.
const DAILY_MODEL_TOKENS_VERSION: f64 = 6.0;
/// TS `xue`: days scanned when no saved totals apply.
const SCAN_DAYS: i64 = 182;
/// TS `RSt`: days in [`UsageStats::recent`].
const RECENT_DAYS: i64 = 30;
/// TS `hSt`: only a transcript's last GiB is read.
const TAIL_BYTES: u64 = 1 << 30;
/// TS `kue`: a transcript bigger than this is read again if it was replaced
/// or cut during the read.
const RECHECK_BYTES: u64 = 1 << 20;
/// TS `_St`: a longer line is dropped.
const MAX_LINE: usize = 64 << 20;
/// TS `Tue`: API responses remembered per scan to count each once.
const SEEN_CAP: usize = 500_000;
/// TS `RO`: names `in Object.prototype`, never counted as models.
const PROTOTYPE_KEYS: [&str; 12] = [
    "constructor",
    "__defineGetter__",
    "__defineSetter__",
    "hasOwnProperty",
    "__lookupGetter__",
    "__lookupSetter__",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toString",
    "valueOf",
    "__proto__",
    "toLocaleString",
];

/// What [`read_usage_stats`] counts (TS `UsageStatsOptions`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageStatsOptions {
    /// Count only what this entrypoint's Claude Code wrote.
    pub entrypoint: Option<String>,
    /// Leave out what an unreleased Claude Code wrote. Totals that `/stats`
    /// saved still include it, unless a transcript changed since then shows
    /// such use.
    pub exclude_internal: bool,
    /// Also answer [`UsageStats::recent`].
    pub recent: bool,
}

/// Token counts of one model (TS `UsageStatsTokens`).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct UsageStatsTokens {
    pub input_tokens: f64,
    pub output_tokens: f64,
    pub cache_read_input_tokens: f64,
    pub cache_creation_input_tokens: f64,
}

/// What [`read_usage_stats`] answers (TS `UsageStats`). Dates are local days,
/// `YYYY-MM-DD`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageStats {
    pub total_sessions: f64,
    pub total_messages: f64,
    pub active_days: usize,
    pub streaks: UsageStreaks,
    pub daily_activity: Vec<DailyActivity>,
    pub daily_model_tokens: Vec<DailyModelTokens>,
    pub longest_session: Option<LongestSession>,
    pub model_usage: BTreeMap<String, UsageStatsTokens>,
    pub peak_activity_hour: Option<i64>,
    /// The last 30 days, day by day.
    pub recent: Option<RecentUsage>,
}

/// [`UsageStats::streaks`]: days in a row with activity.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageStreaks {
    pub current_streak: usize,
    pub longest_streak: usize,
}

/// One day of [`UsageStats::daily_activity`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DailyActivity {
    pub date: String,
    pub message_count: f64,
    pub session_count: f64,
    pub tool_call_count: f64,
}

/// One day of [`UsageStats::daily_model_tokens`]: all tokens, by model.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DailyModelTokens {
    pub date: String,
    pub tokens_by_model: BTreeMap<String, f64>,
}

/// [`UsageStats::longest_session`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LongestSession {
    /// Milliseconds from the session's first message to its last.
    pub duration: f64,
}

/// [`UsageStats::recent`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RecentUsage {
    pub from_date: String,
    pub days: Vec<RecentDay>,
}

/// One day of [`RecentUsage::days`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RecentDay {
    pub date: String,
    pub usage_by_model: BTreeMap<String, UsageStatsTokens>,
    pub longest_session_ms: Option<f64>,
}

/// Claude Code's `/stats`, counted from the transcripts on this computer
/// without spawning the Claude CLI (TS `readUsageStats`). Writes nothing.
pub async fn read_usage_stats(options: UsageStatsOptions) -> Result<UsageStats> {
    tokio::task::spawn_blocking(move || read(&options, &claude_config_home_dir()))
        .await
        .map_err(|error| ClaudeSDKError::IO(io::Error::other(error)))?
}

/// TS `Mue`, over the config dir `config`.
fn read(options: &UsageStatsOptions, config: &Path) -> Result<UsageStats> {
    let files = list_transcripts(&config.join("projects"))?;
    let tomorrow = local_midnight(-1);
    let cache = options
        .entrypoint
        .is_none()
        .then(|| load_cache(&config.join("stats-cache.json")));
    let mut cut = cache
        .as_ref()
        .filter(|c| c.daily_model_tokens_version == Some(DAILY_MODEL_TOKENS_VERSION))
        .and_then(Cache::counted_before);
    let run = |from: i64, cut: Option<i64>| {
        scan(
            &files,
            &ScanOptions {
                from: if from < tomorrow {
                    from
                } else {
                    local_midnight(0)
                },
                before: tomorrow,
                count_fork_copies: cut.is_none(),
                entrypoint: options.entrypoint.as_deref(),
                exclude_internal: options.exclude_internal,
            },
        )
    };
    let mut start = cut.unwrap_or_else(|| local_midnight(SCAN_DAYS));
    let mut found = run(start, cut);
    if cut.is_some() && found.skipped_internal {
        cut = None;
        start = local_midnight(SCAN_DAYS);
        found = run(start, cut);
    }
    let empty = Cache::default();
    let base = match (&cache, cut) {
        (Some(cache), Some(_)) => cache,
        _ => &empty,
    };
    let mut stats = merge(base, &found);
    if !options.recent {
        return Ok(stats);
    }
    let recent_from = local_midnight(RECENT_DAYS - 1);
    if start > recent_from {
        found = run(recent_from, cut);
    }
    let from_date = day_key(recent_from);
    let mut days: BTreeMap<String, RecentDay> = found
        .usage_by_day
        .iter()
        .map(|(date, usage)| {
            let day = RecentDay {
                date: date.clone(),
                usage_by_model: usage.clone(),
                longest_session_ms: None,
            };
            (date.clone(), day)
        })
        .collect();
    for session in &found.sessions {
        let date = day_key(session.start_ms);
        let day = days.entry(date.clone()).or_insert_with(|| RecentDay {
            date,
            ..RecentDay::default()
        });
        day.longest_session_ms = Some(day.longest_session_ms.unwrap_or(0.0).max(session.duration));
        if stats
            .longest_session
            .as_ref()
            .is_none_or(|longest| session.duration > longest.duration)
        {
            stats.longest_session = Some(LongestSession {
                duration: session.duration,
            });
        }
    }
    stats.recent = Some(RecentUsage {
        days: days.into_values().filter(|d| d.date >= from_date).collect(),
        from_date,
    });
    Ok(stats)
}

// --- Dates (JS `Date` in local time) ---

/// TS `o_`: local midnight `days_ago` days before today, in epoch ms.
fn local_midnight(days_ago: i64) -> i64 {
    let date = Local::now().date_naive() - chrono::Duration::days(days_ago);
    let local = date
        .and_hms_opt(0, 0, 0)
        .unwrap_or_default()
        .and_utc()
        .timestamp_millis();
    local_to_utc(local).unwrap_or(local)
}

fn local_time(ms: i64) -> DateTime<Local> {
    DateTime::from_timestamp_millis(ms)
        .unwrap_or_default()
        .with_timezone(&Local)
}

/// TS `wp`: the local day of `ms`, `YYYY-MM-DD`.
fn day_key(ms: i64) -> String {
    local_time(ms).format("%Y-%m-%d").to_string()
}

/// TS `kF`: `text` when it is a real `YYYY-MM-DD` day.
fn valid_day(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?;
    let shape = text.len() == 10
        && text.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            _ => b.is_ascii_digit(),
        });
    (shape && NaiveDate::parse_from_str(text, "%Y-%m-%d").is_ok()).then(|| text.to_owned())
}

fn utc_midnight(day: &str) -> Option<i64> {
    let date = NaiveDate::parse_from_str(day, "%Y-%m-%d").ok()?;
    Some(date.and_hms_opt(0, 0, 0)?.and_utc().timestamp_millis())
}

/// TS `Fue`.
fn streaks(days: &[DailyActivity]) -> UsageStreaks {
    let dates: HashSet<NaiveDate> = days
        .iter()
        .filter_map(|d| NaiveDate::parse_from_str(&d.date, "%Y-%m-%d").ok())
        .collect();
    if days.is_empty() {
        return UsageStreaks::default();
    }
    let today = Local::now().date_naive();
    let mut day = if dates.contains(&today) {
        today
    } else {
        today.pred_opt().unwrap_or(today)
    };
    let mut current_streak = 0;
    while dates.contains(&day) {
        current_streak += 1;
        let Some(prev) = day.pred_opt() else { break };
        day = prev;
    }
    let mut sorted: Vec<NaiveDate> = dates.into_iter().collect();
    sorted.sort();
    let (mut longest_streak, mut run) = (0, 1);
    for pair in sorted.windows(2) {
        if (pair[1] - pair[0]).num_days() == 1 {
            run += 1;
        } else {
            longest_streak = longest_streak.max(run);
            run = 1;
        }
    }
    if !sorted.is_empty() {
        longest_streak = longest_streak.max(run);
    }
    UsageStreaks {
        current_streak,
        longest_streak,
    }
}

// --- Transcript listing (TS `ESt`) ---

fn entries(dir: &Path) -> io::Result<Vec<(String, fs::FileType)>> {
    fs::read_dir(dir)?
        .map(|entry| {
            let entry = entry?;
            Ok((
                entry.file_name().to_string_lossy().into_owned(),
                entry.file_type()?,
            ))
        })
        .collect()
}

fn list_transcripts(projects: &Path) -> Result<Vec<PathBuf>> {
    let projects_entries = match entries(projects) {
        Ok(list) => list,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut files = Vec::new();
    for (name, kind) in projects_entries {
        if !kind.is_dir() {
            continue;
        }
        let dir = projects.join(name);
        match project_transcripts(&dir) {
            Ok(found) => files.extend(found),
            Err(error) => {
                tracing::debug!(
                    "Failed to read project directory {}: {error}",
                    dir.display()
                )
            }
        }
    }
    Ok(files)
}

fn project_transcripts(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let list = entries(dir)?;
    let mut files: Vec<PathBuf> = list
        .iter()
        .filter(|(name, kind)| {
            kind.is_file()
                && name
                    .strip_suffix(".jsonl")
                    .is_some_and(|id| !id.contains(".superseded-") && !id.ends_with(".filling"))
        })
        .map(|(name, _)| dir.join(name))
        .collect();
    for (name, kind) in &list {
        if kind.is_dir() {
            files.extend(agent_transcripts(&dir.join(name).join("subagents")));
        }
    }
    Ok(files)
}

/// TS `Hue`: the agent transcripts in `dir` and in its `workflows/*`.
fn agent_transcripts(dir: &Path) -> Vec<PathBuf> {
    let list = |dir: &Path| {
        entries(dir).unwrap_or_else(|error| {
            if !matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) {
                tracing::debug!(
                    "stats: cannot list {}, so any agent transcripts in it are left out of the \
                     token totals: {error}",
                    dir.display()
                );
            }
            Vec::new()
        })
    };
    let agents = |dir: &Path, list: &[(String, fs::FileType)]| -> Vec<PathBuf> {
        list.iter()
            .filter(|(name, kind)| {
                kind.is_file()
                    && name.starts_with("agent-")
                    && name.ends_with(".jsonl")
                    && !is_aside_history(name)
            })
            .map(|(name, _)| dir.join(name))
            .collect()
    };
    let top = list(dir);
    let mut files = agents(dir, &top);
    if top
        .iter()
        .any(|(name, kind)| kind.is_dir() && name == "workflows")
    {
        let workflows = dir.join("workflows");
        for (name, kind) in list(&workflows) {
            if kind.is_dir() {
                let sub = workflows.join(name);
                files.extend(agents(&sub, &list(&sub)));
            }
        }
    }
    files
}

/// TS `Gp`: `/^(?:agent-)?aside_chat-.*-history(?:\.jsonl)?$/`.
fn is_aside_history(name: &str) -> bool {
    let name = name.strip_prefix("agent-").unwrap_or(name);
    name.strip_prefix("aside_chat-").is_some_and(|rest| {
        let rest = rest.strip_suffix(".jsonl").unwrap_or(rest);
        rest.ends_with("-history")
    })
}

/// TS `gSt`: `/^(?:workflow-)?agent-[A-Za-z0-9_-]+\.jsonl$/`.
fn is_agent_name(name: &str) -> bool {
    let name = name.strip_prefix("workflow-").unwrap_or(name);
    name.strip_prefix("agent-")
        .and_then(|rest| rest.strip_suffix(".jsonl"))
        .is_some_and(|id| {
            !id.is_empty()
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        })
}

// --- Saved totals (TS `Sue`, `hue`) ---

#[derive(Default)]
struct Cache {
    last_computed_date: Option<String>,
    counted_before: Option<i64>,
    daily_model_tokens_version: Option<f64>,
    daily_activity: Vec<DailyActivity>,
    daily_model_tokens: Vec<DailyModelTokens>,
    model_usage: BTreeMap<String, UsageStatsTokens>,
    hour_counts: BTreeMap<i64, f64>,
    total_sessions: f64,
    total_messages: f64,
    longest_session: Option<LongestSession>,
}

impl Cache {
    /// TS `Cue`: the instant the saved totals count up to.
    fn counted_before(&self) -> Option<i64> {
        let day = self.last_computed_date.as_deref()?;
        self.counted_before
            .or_else(|| Some(utc_midnight(day)? + MS_PER_DAY))
    }
}

/// TS `nn`: a finite number.
fn finite(value: Option<&Value>) -> Option<f64> {
    value?.as_f64().filter(|n| n.is_finite())
}

fn count(value: Option<&Value>, key: &str) -> f64 {
    finite(prop(value, key)).unwrap_or(0.0)
}

fn object_entries(value: Option<&Value>) -> impl Iterator<Item = (&String, &Value)> {
    value
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(key, _)| !PROTOTYPE_KEYS.contains(&key.as_str()))
}

/// JS `parseInt(text, 10)`, for the integers an hour key can hold.
fn parse_int(text: &str) -> Option<i64> {
    let text = text.trim_start_matches(is_js_space);
    let (sign, digits) = match text.as_bytes().first() {
        Some(b'-') => (-1, &text[1..]),
        Some(b'+') => (1, &text[1..]),
        _ => (1, text),
    };
    let end = digits.bytes().take_while(u8::is_ascii_digit).count();
    // shortcut: an hour key past i64 is dropped, where JS keeps a float; none is ever written.
    digits[..end].parse::<i64>().ok().map(|n| sign * n)
}

fn tokens_of(value: Option<&Value>) -> UsageStatsTokens {
    let value = value.filter(|v| v.is_object());
    UsageStatsTokens {
        input_tokens: count(value, "inputTokens"),
        output_tokens: count(value, "outputTokens"),
        cache_read_input_tokens: count(value, "cacheReadInputTokens"),
        cache_creation_input_tokens: count(value, "cacheCreationInputTokens"),
    }
}

fn load_cache(path: &Path) -> Cache {
    let text = match fs::read(path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(error) => {
            tracing::debug!("Failed to load stats cache: {error}");
            return Cache::default();
        }
    };
    let Some(value) = json_parse(&text) else {
        tracing::debug!("Failed to load stats cache: not JSON");
        return Cache::default();
    };
    let root = Some(&value);
    // TS `Sue` takes version 5 as is and migrates versions 1 to 4 (`cSt`)
    // with the same checks and defaults.
    let version_ok = finite(prop(root, "version")).is_some_and(|v| (1.0..=5.0).contains(&v));
    let shape_ok = prop(root, "dailyActivity").is_some_and(Value::is_array)
        && prop(root, "dailyModelTokens").is_some_and(Value::is_array)
        && prop(root, "totalSessions").is_some_and(Value::is_number)
        && prop(root, "totalMessages").is_some_and(Value::is_number);
    if !version_ok || !shape_ok {
        tracing::debug!("Stats cache has invalid structure or version, returning empty cache");
        return Cache::default();
    }
    normalize_cache(root)
}

/// TS `hue`.
fn normalize_cache(root: Option<&Value>) -> Cache {
    let list = |key| {
        prop(root, key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
    };
    let daily_model_tokens: Vec<DailyModelTokens> = list("dailyModelTokens")
        .filter_map(|day| {
            Some(DailyModelTokens {
                date: valid_day(prop(Some(day), "date"))?,
                tokens_by_model: object_entries(prop(Some(day), "tokensByModel"))
                    .map(|(model, n)| (model.clone(), finite(Some(n)).unwrap_or(0.0)))
                    .collect(),
            })
        })
        .collect();
    let daily_activity: Vec<DailyActivity> = list("dailyActivity")
        .filter_map(|day| {
            let day = Some(day);
            Some(DailyActivity {
                date: valid_day(prop(day, "date"))?,
                message_count: count(day, "messageCount"),
                session_count: count(day, "sessionCount"),
                tool_call_count: count(day, "toolCallCount"),
            })
        })
        .collect();
    let daily_model_tokens_version = finite(prop(root, "dailyModelTokensVersion"));
    let mut last_computed_date = valid_day(prop(root, "lastComputedDate"));
    let mut counted_before = None;
    if let (Some(day), Some(text)) = (
        &last_computed_date,
        prop(root, "countedBefore").and_then(Value::as_str),
    ) {
        if let (Some(at), Some(day_ms)) = (js_date_parse(text), utc_midnight(day)) {
            let next = day_ms + 24 * MS_PER_HOUR;
            if at >= next - 14 * MS_PER_HOUR && at <= next + 12 * MS_PER_HOUR {
                counted_before = Some(at);
            }
        }
    }
    if last_computed_date.is_none() {
        last_computed_date = daily_activity
            .iter()
            .map(|d| &d.date)
            .chain(daily_model_tokens.iter().map(|d| &d.date))
            .max()
            .cloned();
    }
    if last_computed_date.is_none() {
        tracing::debug!("Stats cache has no usable date; resetting aggregates for a full rescan");
        return Cache {
            daily_model_tokens_version,
            ..Cache::default()
        };
    }
    Cache {
        last_computed_date,
        counted_before,
        daily_model_tokens_version,
        daily_activity,
        daily_model_tokens,
        model_usage: object_entries(prop(root, "modelUsage"))
            .map(|(model, usage)| (model.clone(), tokens_of(Some(usage))))
            .collect(),
        hour_counts: prop(root, "hourCounts")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter_map(|(hour, n)| Some((parse_int(hour)?, finite(Some(n)).unwrap_or(0.0))))
            .collect(),
        total_sessions: count(root, "totalSessions"),
        total_messages: count(root, "totalMessages"),
        longest_session: prop(root, "longestSession")
            .filter(|v| v.is_object())
            .map(|session| LongestSession {
                duration: count(Some(session), "duration"),
            }),
    }
}

// --- Scan (TS `ySt`) ---

struct ScanOptions<'a> {
    from: i64,
    before: i64,
    count_fork_copies: bool,
    entrypoint: Option<&'a str>,
    exclude_internal: bool,
}

/// TS `TSt`: what the scan keeps of a transcript row.
struct Row {
    uuid: Option<String>,
    ms: i64,
    sidechain: bool,
    unmetered: bool,
    forked: bool,
    tool_calls: f64,
    reply: Option<Reply>,
}

struct Reply {
    id: Option<String>,
    model: String,
    tokens: UsageStatsTokens,
}

struct Session {
    start_ms: i64,
    duration: f64,
}

#[derive(Default)]
struct Scan {
    daily_activity: BTreeMap<String, DailyActivity>,
    usage_by_day: BTreeMap<String, BTreeMap<String, UsageStatsTokens>>,
    model_usage: BTreeMap<String, UsageStatsTokens>,
    sessions: Vec<Session>,
    hour_counts: BTreeMap<i64, f64>,
    total_messages: f64,
    skipped_internal: bool,
}

impl UsageStatsTokens {
    fn total(&self) -> f64 {
        self.input_tokens
            + self.output_tokens
            + self.cache_read_input_tokens
            + self.cache_creation_input_tokens
    }

    fn add(&mut self, other: &Self) {
        self.input_tokens += other.input_tokens;
        self.output_tokens += other.output_tokens;
        self.cache_read_input_tokens += other.cache_read_input_tokens;
        self.cache_creation_input_tokens += other.cache_creation_input_tokens;
    }
}

/// TS `s_(wF(usage, pausedResponses))`: a reply's tokens plus those of the
/// responses it paused.
fn reply_tokens(usage: Option<&Value>, paused: Option<&Value>) -> UsageStatsTokens {
    let field = |key: &str| {
        let base = prop(usage, key);
        let Some(paused) = paused.and_then(Value::as_array).filter(|p| !p.is_empty()) else {
            return finite(base).unwrap_or(0.0);
        };
        // JS `(a ?? 0) + b`: a non-number `a` other than a boolean ends as a
        // string, which `nn` reads as 0.
        let mut sum = match base {
            None | Some(Value::Null) => Some(0.0),
            Some(Value::Bool(flag)) => Some(f64::from(u8::from(*flag))),
            Some(Value::Number(n)) => n.as_f64(),
            Some(_) => None,
        };
        for response in paused {
            let add = prop(prop(Some(response), "usage"), key).and_then(Value::as_f64);
            sum = sum.map(|s| s + add.unwrap_or(0.0));
        }
        sum.filter(|n| n.is_finite()).unwrap_or(0.0)
    };
    UsageStatsTokens {
        input_tokens: field("input_tokens"),
        output_tokens: field("output_tokens"),
        cache_read_input_tokens: field("cache_read_input_tokens"),
        cache_creation_input_tokens: field("cache_creation_input_tokens"),
    }
}

/// TS `ySt`'s `A`: the row, or `None` when the scan skips it.
fn row(value: &Value, options: &ScanOptions, skipped_internal: &mut bool) -> Option<Row> {
    let line = Some(value);
    let kind = prop(line, "type")?.as_str()?;
    if !["user", "assistant", "attachment", "system"].contains(&kind) {
        return None;
    }
    let ms = js_date_parse(prop(line, "timestamp")?.as_str()?)?;
    let text = |key| prop(line, key).and_then(Value::as_str);
    if text("version") == Some("claude-export-import")
        || options
            .entrypoint
            .is_some_and(|e| text("entrypoint") != Some(e))
    {
        return None;
    }
    if options.exclude_internal && text("userType") == Some("ant") {
        *skipped_internal = true;
        return None;
    }
    let message = if kind == "assistant" {
        prop(line, "message")
    } else {
        None
    };
    let tool_calls = prop(message, "content")
        .and_then(Value::as_array)
        .map_or(0, |content| {
            content
                .iter()
                .filter(|block| {
                    prop(Some(block), "type").and_then(Value::as_str) == Some("tool_use")
                })
                .count()
        });
    let usage = prop(message, "usage");
    Some(Row {
        uuid: nonempty(prop(line, "uuid")).map(str::to_owned),
        ms,
        sidechain: truthy(prop(line, "isSidechain")),
        unmetered: prop(line, "isUnmetered") == Some(&Value::Bool(true)),
        forked: prop(line, "forkedFrom").is_some(),
        tool_calls: tool_calls as f64,
        reply: truthy(usage).then(|| Reply {
            id: prop(message, "id")
                .and_then(Value::as_str)
                .map(str::to_owned),
            model: nonempty(prop(message, "model"))
                .unwrap_or("unknown")
                .to_owned(),
            tokens: reply_tokens(usage, prop(message, "pausedResponses")),
        }),
    })
}

impl Row {
    /// TS `Bue`: the id of the response an unmetered `msg_cut_` reply repeats.
    fn cut_id(&self) -> Option<String> {
        let id = self.reply.as_ref()?.id.as_deref()?;
        if !self.unmetered {
            return None;
        }
        id.strip_prefix("msg_cut_").map(str::to_owned)
    }

    /// TS `Iue`: the key that counts a response once.
    fn response_id(&self) -> Option<String> {
        self.cut_id()
            .or_else(|| self.reply.as_ref()?.id.clone().filter(|id| !id.is_empty()))
            .or_else(|| self.uuid.clone())
    }
}

fn nonempty(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// TS `Pue`.
fn counts_model(model: &str) -> bool {
    model != "<synthetic>" && !PROTOTYPE_KEYS.contains(&model)
}

/// TS `ySt`'s `y` and `Lue`: the tokens a response adds over what an earlier
/// row of the same response already counted.
#[derive(Default)]
struct Seen {
    by_id: HashMap<String, UsageStatsTokens>,
    order: VecDeque<String>,
    cap_logged: bool,
}

impl Seen {
    fn fresh(&mut self, id: &str, tokens: &UsageStatsTokens) -> UsageStatsTokens {
        if !self.by_id.contains_key(id) {
            if self.by_id.len() >= SEEN_CAP {
                if let Some(oldest) = self.order.pop_front() {
                    self.by_id.remove(&oldest);
                }
                if !self.cap_logged {
                    self.cap_logged = true;
                    tracing::debug!(
                        "stats: over {SEEN_CAP} API responses in one scan; a response seen \
                         again later in the scan (for example in a forked session) may have \
                         its tokens counted twice"
                    );
                }
            }
            self.by_id
                .insert(id.to_owned(), UsageStatsTokens::default());
            self.order.push_back(id.to_owned());
        }
        let seen = self.by_id.entry(id.to_owned()).or_default();
        let delta = |had: &mut f64, now: f64| {
            let add = (now - *had).max(0.0);
            *had += add;
            add
        };
        UsageStatsTokens {
            input_tokens: delta(&mut seen.input_tokens, tokens.input_tokens),
            output_tokens: delta(&mut seen.output_tokens, tokens.output_tokens),
            cache_read_input_tokens: delta(
                &mut seen.cache_read_input_tokens,
                tokens.cache_read_input_tokens,
            ),
            cache_creation_input_tokens: delta(
                &mut seen.cache_creation_input_tokens,
                tokens.cache_creation_input_tokens,
            ),
        }
    }
}

fn modified_ms(meta: &Metadata) -> f64 {
    match meta.modified().map(|t| t.duration_since(UNIX_EPOCH)) {
        Ok(Ok(since)) => since.as_secs_f64() * 1000.0,
        Ok(Err(before)) => -before.duration().as_secs_f64() * 1000.0,
        Err(_) => f64::NAN,
    }
}

#[cfg(unix)]
fn inode(meta: &Metadata) -> u64 {
    std::os::unix::fs::MetadataExt::ino(meta)
}

// shortcut: no inode on stable Windows Rust, so only a cut file is re-read there; upgrade
// when `MetadataExt::file_index` stabilizes.
#[cfg(not(unix))]
fn inode(_: &Metadata) -> u64 {
    0
}

/// TS `$ue`: the rows of the last GiB of `path`, read again once if the file
/// was replaced or cut meanwhile.
fn read_rows(
    path: &Path,
    meta: &Metadata,
    options: &ScanOptions,
    skipped_internal: &mut bool,
    recheck: bool,
) -> io::Result<Vec<Row>> {
    let size = meta.len();
    let start = size.saturating_sub(TAIL_BYTES);
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(start))?;
    let mut rows = Vec::new();
    for line in BufReader::new(file.take(size - start)).split(b'\n') {
        let line = line?;
        if line.len() > MAX_LINE {
            continue;
        }
        if let Some(value) = json_parse(&String::from_utf8_lossy(&line)) {
            rows.extend(row(&value, options, skipped_internal));
        }
    }
    if recheck && size > RECHECK_BYTES {
        let now = fs::metadata(path)?;
        if inode(&now) != inode(meta) || now.len() < size {
            return read_rows(path, &now, options, skipped_internal, false);
        }
    }
    Ok(rows)
}

fn scan(files: &[PathBuf], options: &ScanOptions) -> Scan {
    let mut out = Scan::default();
    let mut seen = Seen::default();
    let mut agent_tools: BTreeMap<String, f64> = BTreeMap::new();
    let subagents_part = format!("{MAIN_SEPARATOR}subagents{MAIN_SEPARATOR}");
    for file in files {
        let rows = fs::metadata(file).and_then(|meta| {
            if modified_ms(&meta) < options.from as f64 {
                return Ok(Vec::new());
            }
            read_rows(file, &meta, options, &mut out.skipped_internal, true)
        });
        let rows = match rows {
            Ok(rows) if !rows.is_empty() => rows,
            Ok(_) => continue,
            Err(error) => {
                tracing::debug!("Failed to read session file {}: {error}", file.display());
                continue;
            }
        };
        let name = file
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default();
        let parent = file
            .parent()
            .and_then(Path::file_name)
            .map(|n| n.to_string_lossy())
            .unwrap_or_default();
        let subagent = file.to_string_lossy().contains(&subagents_part)
            || (parent.starts_with("ssh-") && is_agent_name(&name));
        let rows: Vec<Row> = if subagent {
            rows
        } else {
            rows.into_iter().filter(|r| !r.sidechain).collect()
        };
        let (Some(first), Some(last)) = (rows.first(), rows.last()) else {
            continue;
        };
        let start = first.ms;
        if start >= options.before {
            continue;
        }
        if !subagent && start >= options.from {
            out.sessions.push(Session {
                start_ms: start,
                duration: (last.ms - start) as f64,
            });
            out.daily_activity
                .entry(day_key(start))
                .or_insert_with_key(|date| new_day(date))
                .session_count += 1.0;
            let hour = i64::from(local_time(start).hour());
            *out.hour_counts.entry(hour).or_insert(0.0) += 1.0;
        }
        for row in &rows {
            if row.ms >= options.before {
                continue;
            }
            if row.ms < options.from {
                // Remember responses counted before the scan, so a later
                // copy (a fork, a resume) adds only what is new.
                if let (Some(reply), Some(id)) = (&row.reply, row.response_id()) {
                    if counts_model(&reply.model) {
                        seen.fresh(&id, &reply.tokens);
                    }
                }
                continue;
            }
            let date = day_key(row.ms);
            if subagent {
                *agent_tools.entry(date.clone()).or_insert(0.0) += row.tool_calls;
            } else {
                out.total_messages += 1.0;
                let day = out
                    .daily_activity
                    .entry(date.clone())
                    .or_insert_with_key(|date| new_day(date));
                day.message_count += 1.0;
                day.tool_call_count += row.tool_calls;
            }
            let Some(reply) = &row.reply else { continue };
            if !counts_model(&reply.model)
                || (row.unmetered && row.cut_id().is_none())
                || (!options.count_fork_copies && row.forked)
            {
                continue;
            }
            let fresh = match row.response_id() {
                Some(id) => seen.fresh(&id, &reply.tokens),
                None => reply.tokens,
            };
            let total = out.model_usage.entry(reply.model.clone()).or_default();
            if fresh.total() > 0.0 {
                total.add(&fresh);
                out.usage_by_day
                    .entry(date)
                    .or_default()
                    .entry(reply.model.clone())
                    .or_default()
                    .add(&fresh);
            }
        }
    }
    for (date, tools) in agent_tools {
        if let Some(day) = out.daily_activity.get_mut(&date) {
            day.tool_call_count += tools;
        }
    }
    out
}

fn new_day(date: &str) -> DailyActivity {
    DailyActivity {
        date: date.to_owned(),
        ..DailyActivity::default()
    }
}

/// TS `CSt` (saved totals plus a scan) and `OSt` (a scan alone, with empty
/// saved totals).
fn merge(cache: &Cache, scan: &Scan) -> UsageStats {
    let mut activity: BTreeMap<String, DailyActivity> = cache
        .daily_activity
        .iter()
        .map(|d| (d.date.clone(), d.clone()))
        .collect();
    for (date, day) in &scan.daily_activity {
        let merged = activity
            .entry(date.clone())
            .or_insert_with_key(|date| new_day(date));
        merged.message_count += day.message_count;
        merged.session_count += day.session_count;
        merged.tool_call_count += day.tool_call_count;
    }
    let mut tokens: BTreeMap<String, BTreeMap<String, f64>> = cache
        .daily_model_tokens
        .iter()
        .map(|d| (d.date.clone(), d.tokens_by_model.clone()))
        .collect();
    for (date, usage) in &scan.usage_by_day {
        let day = tokens.entry(date.clone()).or_default();
        for (model, used) in usage {
            *day.entry(model.clone()).or_insert(0.0) += used.total();
        }
    }
    let mut model_usage = cache.model_usage.clone();
    for (model, used) in &scan.model_usage {
        model_usage.entry(model.clone()).or_default().add(used);
    }
    let mut longest_session = cache.longest_session.clone();
    for session in &scan.sessions {
        if longest_session
            .as_ref()
            .is_none_or(|longest| session.duration > longest.duration)
        {
            longest_session = Some(LongestSession {
                duration: session.duration,
            });
        }
    }
    // Saved hours first, then new ones: the first hour with the most wins.
    let mut hours: Vec<(i64, f64)> = cache.hour_counts.iter().map(|(h, n)| (*h, *n)).collect();
    for (hour, n) in &scan.hour_counts {
        match hours.iter_mut().find(|(h, _)| h == hour) {
            Some((_, had)) => *had += n,
            None => hours.push((*hour, *n)),
        }
    }
    let peak_activity_hour = hours
        .iter()
        .fold(None::<(i64, f64)>, |best, &(hour, n)| match best {
            Some((_, most)) if n <= most => best,
            _ => Some((hour, n)),
        })
        .map(|(hour, _)| hour);
    let daily_activity: Vec<DailyActivity> = activity.into_values().collect();
    UsageStats {
        total_sessions: cache.total_sessions + scan.sessions.len() as f64,
        total_messages: cache.total_messages + scan.total_messages,
        active_days: daily_activity.len(),
        streaks: streaks(&daily_activity),
        daily_activity,
        daily_model_tokens: tokens
            .into_iter()
            .map(|(date, tokens_by_model)| DailyModelTokens {
                date,
                tokens_by_model,
            })
            .collect(),
        longest_session,
        model_usage,
        peak_activity_hour,
        recent: None,
    }
}

#[cfg(test)]
#[path = "usage_stats_tests.rs"]
mod tests;
