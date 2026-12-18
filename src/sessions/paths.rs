//! Config/project directory resolution shared by every local-disk session
//! helper: config home, projects dir, path sanitizing, project lookup and
//! git worktrees.

use crate::sessions::lite::{read_session_lite, recorded_cwd};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;
use unicode_normalization::UnicodeNormalization;

/// Maximum length of a sanitized project directory name before hashing.
pub(crate) const MAX_SANITIZED_LENGTH: usize = 200;

/// Unicode NFC normalization.
pub(crate) fn nfc(value: &str) -> String {
    value.nfc().collect()
}

/// Strict hyphenated UUID check, case-insensitive (TS `at`).
pub(crate) fn is_valid_uuid(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    bytes.iter().enumerate().all(|(idx, byte)| match idx {
        8 | 13 | 18 | 23 => *byte == b'-',
        _ => byte.is_ascii_hexdigit(),
    })
}

/// A process environment variable, treating an empty value as unset.
pub(crate) fn env_nonempty(name: &str) -> Option<String> {
    std::env::var_os(name)
        .map(|value| value.to_string_lossy().into_owned())
        .filter(|value| !value.is_empty())
}

fn home_dir() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("."))
}

/// `~/.claude`, or `CLAUDE_CONFIG_DIR` when set to a non-empty value (NFC).
pub(crate) fn claude_config_home_dir() -> PathBuf {
    match env_nonempty("CLAUDE_CONFIG_DIR") {
        Some(dir) => PathBuf::from(nfc(&dir)),
        None => PathBuf::from(nfc(&home_dir().join(".claude").to_string_lossy())),
    }
}

/// `<config dir>/projects`. `env_override` (an explicit `options.env`)
/// replaces the process environment, so callers resolve the directory the
/// subprocess uses.
pub(crate) fn projects_dir(env_override: Option<&HashMap<String, String>>) -> PathBuf {
    let Some(env) = env_override else {
        return claude_config_home_dir().join("projects");
    };
    match env.get("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(nfc(dir)).join("projects"),
        None => PathBuf::from(nfc(&home_dir().join(".claude").to_string_lossy())).join("projects"),
    }
}

/// Makes the path absolute, resolves symlinks for the longest existing
/// prefix and normalizes the remainder lexically.
pub(crate) fn realpath(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("/"))
            .join(path)
    };
    if let Ok(resolved) = std::fs::canonicalize(&absolute) {
        return resolved;
    }
    let mut resolved = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => resolved.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                resolved.pop();
            }
            Component::Normal(part) => {
                resolved.push(part);
                if let Ok(canonical) = std::fs::canonicalize(&resolved) {
                    resolved = canonical;
                }
            }
        }
    }
    resolved
}

/// TS `OU`: the resolved directory's real path (its lexical absolute form
/// when that fails), NFC on macOS (TS `st`).
pub(crate) fn canonicalize_path(directory: &str) -> String {
    let path = Path::new(directory);
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("/"))
            .join(path)
    };
    let mut resolved = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                resolved.pop();
            }
            other => resolved.push(other.as_os_str()),
        }
    }
    let real = std::fs::canonicalize(&resolved).unwrap_or(resolved);
    darwin_nfc(&real.to_string_lossy())
}

/// TS `st`: NFC on macOS, unchanged elsewhere.
fn darwin_nfc(value: &str) -> String {
    if cfg!(target_os = "macos") {
        nfc(value)
    } else {
        value.to_string()
    }
}

/// TS `ET` in base 36: the JS 32-bit string hash over UTF-16 units.
pub(crate) fn simple_hash(value: &str) -> String {
    let mut hash = 0i32;
    for unit in value.encode_utf16() {
        hash = hash.wrapping_mul(31).wrapping_add(i32::from(unit));
    }
    let mut n = hash.unsigned_abs();
    if n == 0 {
        return "0".to_string();
    }
    let mut out = Vec::new();
    while n > 0 {
        let digit = (n % 36) as u8;
        out.push(match digit {
            0..=9 => (b'0' + digit) as char,
            _ => (b'a' + digit - 10) as char,
        });
        n /= 36;
    }
    out.iter().rev().collect()
}

/// TS `Rl`: every UTF-16 unit that is not an ASCII letter or digit becomes
/// `-`.
pub(crate) fn sanitize_full(name: &str) -> String {
    name.chars()
        .flat_map(|ch| {
            let keep = ch.is_ascii_alphanumeric();
            std::iter::repeat_n(
                if keep { ch } else { '-' },
                if keep { 1 } else { ch.len_utf16() },
            )
        })
        .collect()
}

/// TS `Ol`: [`sanitize_full`]; past 200 units, the first 200 plus `-` and
/// the TS `ET` hash.
pub(crate) fn sanitize_path(name: &str) -> String {
    let sanitized = sanitize_full(name);
    if sanitized.len() <= MAX_SANITIZED_LENGTH {
        sanitized
    } else {
        format!(
            "{}-{}",
            &sanitized[..MAX_SANITIZED_LENGTH],
            simple_hash(name)
        )
    }
}

/// TS `NT`: the longest folder name a file system with short names takes.
const SHORT_NAME_LIMIT: usize = 143;

/// The `process.platform` a TS rule tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Platform {
    Darwin,
    Linux,
    Win32,
    Other,
}

impl Platform {
    pub(crate) fn current() -> Self {
        if cfg!(windows) {
            Self::Win32
        } else if cfg!(target_os = "macos") {
            Self::Darwin
        } else if cfg!(target_os = "linux") {
            Self::Linux
        } else {
            Self::Other
        }
    }
}

/// The projects folder and the rules every local session lookup applies to
/// it, read once per call (TS `Pt()`, `yp()`, `GBe()` and
/// `process.platform`).
#[derive(Debug, Clone)]
pub(crate) struct Projects {
    /// TS `Pt()`: `<config dir>/projects`.
    pub(crate) dir: PathBuf,
    pub(crate) platform: Platform,
    /// TS `yp()`: `CLAUDE_CODE_PROJECT_DIR_NAME` when `CLAUDE_CONFIG_DIR` is
    /// set and the name is valid (TS `fO`); it names every project folder.
    pub(crate) fixed_name: Option<String>,
    /// TS `GBe()`: the file system refuses names over 143 bytes.
    pub(crate) short_names: bool,
}

impl Projects {
    pub(crate) fn from_env() -> Self {
        let platform = Platform::current();
        let config = claude_config_home_dir();
        let fixed_name = env_nonempty("CLAUDE_CONFIG_DIR")
            .and_then(|_| std::env::var_os("CLAUDE_CODE_PROJECT_DIR_NAME"))
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| valid_dir_name(name));
        let short_names =
            platform == Platform::Linux && !session_mirror_flag() && rejects_long_names(&config);
        Self {
            dir: config.join("projects"),
            platform,
            fixed_name,
            short_names,
        }
    }

    /// TS `st`: NFC on macOS, unchanged elsewhere.
    pub(crate) fn darwin_nfc(&self, value: &str) -> String {
        if self.platform == Platform::Darwin {
            nfc(value)
        } else {
            value.to_string()
        }
    }

    /// Lowercase on Windows, where folder names compare without case.
    pub(crate) fn fold(&self, value: &str) -> String {
        if self.platform == Platform::Win32 {
            value.to_lowercase()
        } else {
            value.to_string()
        }
    }

    /// TS `QT`: whether recorded paths compare without case.
    pub(crate) fn paths_ignore_case(&self) -> bool {
        matches!(self.platform, Platform::Win32 | Platform::Darwin)
    }

    /// TS `ji`: the project folder name for `path`: [`sanitize_path`] (or
    /// the fixed name), cut to 143 bytes plus `-` and 16 hex digits of the
    /// path's SHA-256 where long names fail.
    pub(crate) fn dir_name(&self, path: &str) -> String {
        let name = self
            .fixed_name
            .clone()
            .unwrap_or_else(|| sanitize_path(path));
        if name.len() <= SHORT_NAME_LIMIT || !self.short_names {
            return name;
        }
        use sha2::Digest;
        let digest = sha2::Sha256::digest(path.as_bytes());
        let hash: String = digest[..8]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        format!("{}-{hash}", &name[..SHORT_NAME_LIMIT - 17])
    }

    /// TS `Hr`: the project folders that may hold `path`'s sessions, in
    /// order: its own folder (TS `ic`), then the uncut [`sanitize_path`]
    /// folder when that name differs (TS `ew`); else, for a name cut at 200,
    /// every other folder with that prefix (a CLI that hashed the tail
    /// differently) whose transcripts record `path` (TS `ac`).
    pub(crate) fn candidate_dirs(&self, path: &str) -> Vec<PathBuf> {
        let name = self.dir_name(path);
        let own = self.dir.join(&name);
        let mut dirs = Vec::new();
        if std::fs::read_dir(&own).is_ok() {
            dirs.push(own.clone());
        }
        let full = sanitize_path(path);
        if full != name {
            let other = self.dir.join(&full);
            if std::fs::read_dir(&other).is_ok() {
                dirs.push(other);
            }
            return dirs;
        }
        if full.len() <= MAX_SANITIZED_LENGTH {
            return dirs;
        }
        let prefix = self.fold(&format!("{}-", &full[..MAX_SANITIZED_LENGTH]));
        let own = self.fold(&own.to_string_lossy());
        for (entry, kind) in sorted_entries(&self.dir).unwrap_or_default() {
            if !kind.is_dir() || !self.fold(&entry).starts_with(&prefix) {
                continue;
            }
            let dir = self.dir.join(&entry);
            if self.fold(&dir.to_string_lossy()) != own && self.records_path(&dir, path) {
                dirs.push(dir);
            }
        }
        dirs
    }

    /// TS `ac`: whether a transcript directly in `dir` records a working
    /// directory (TS `AK`) whose uncut folder name is `path`'s.
    pub(crate) fn records_path(&self, dir: &Path, path: &str) -> bool {
        let want = self.fold(&sanitize_full(path));
        let Some(entries) = sorted_entries(dir) else {
            return false;
        };
        entries
            .into_iter()
            .filter(|(entry, kind)| kind.is_file() && entry.ends_with(".jsonl"))
            .any(|(entry, _)| {
                read_session_lite(&dir.join(entry))
                    .and_then(|lite| recorded_cwd(&lite))
                    .is_some_and(|cwd| self.fold(&sanitize_full(&self.darwin_nfc(&cwd))) == want)
            })
    }

    /// TS `Zs`: the real path of `dir`, else `dir` as given (TS `st`).
    pub(crate) fn resolve(&self, dir: &str) -> String {
        match std::fs::canonicalize(dir) {
            Ok(real) => self.darwin_nfc(&plain_path(&real)),
            Err(_) => self.darwin_nfc(dir),
        }
    }

    /// TS `tw`: the spellings of the resolved `dir` to look under. On
    /// Windows a drive path that resolved to a longer path ending in the same
    /// names (a `subst` drive or a mapped share) is also tried as spelled,
    /// and a bare share root also with a trailing `\`.
    pub(crate) fn aliases(&self, dir: &str, resolved: &str) -> Vec<String> {
        let only = vec![resolved.to_string()];
        if self.platform != Platform::Win32 {
            return only;
        }
        let is_sep = |ch: char| ch == '\\' || ch == '/';
        let bytes = dir.as_bytes();
        if !(bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && is_sep(bytes[2] as char))
        {
            // `/^\\\\[^\\]+\\[^\\]+$/`
            let share = resolved
                .strip_prefix("\\\\")
                .and_then(|rest| rest.split_once('\\'))
                .is_some_and(|(host, name)| {
                    !host.is_empty() && !name.is_empty() && !name.contains('\\')
                });
            return if share {
                vec![resolved.to_string(), format!("{resolved}\\")]
            } else {
                only
            };
        }
        let drive = &dir[..1];
        let names: Vec<&str> = dir[2..]
            .split(is_sep)
            .filter(|name| !name.is_empty())
            .collect();
        let mut parts = resolved.trim_end_matches(is_sep).split(is_sep);
        let first = parts.next().unwrap_or_default();
        let real: Vec<&str> = std::iter::once(first)
            .chain(parts.filter(|name| !name.is_empty()))
            .collect();
        let same = |a: &str, b: &str| {
            a.encode_utf16().count() == b.encode_utf16().count()
                && a.to_lowercase() == b.to_lowercase()
        };
        let Some(extra) = real
            .len()
            .checked_sub(names.len())
            .filter(|&extra| extra >= 1)
        else {
            return only;
        };
        if !names
            .iter()
            .enumerate()
            .all(|(at, name)| same(name, real[extra + at]))
            || (extra == 1 && same(real[0], &format!("{drive}:")))
        {
            return only;
        }
        vec![
            resolved.to_string(),
            format!("{drive}:\\{}", names.join("\\")),
        ]
    }

    /// TS `qs`: the paths `git worktree list --porcelain` (5 s timeout)
    /// prints when run in `cwd`, with no repository hooks or fsmonitor and
    /// without the `ANTHROPIC_`, `AWS_`, `CLAUDE_` and `OTEL_` variables.
    /// Empty when git is unavailable or `cwd` is not a repo.
    pub(crate) async fn worktrees(&self, cwd: &str) -> Vec<String> {
        let mut command = tokio::process::Command::new("git");
        command.args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=",
            "worktree",
            "list",
            "--porcelain",
        ]);
        let host_auth = std::env::var("CLAUDE_CODE_HOST_AUTH_ENV_VAR").ok();
        for (name, _) in std::env::vars_os() {
            let text = name.to_string_lossy();
            let upper = text.to_ascii_uppercase();
            let scoped = ["ANTHROPIC_", "AWS_", "CLAUDE_", "OTEL_"]
                .iter()
                .any(|prefix| upper.starts_with(prefix));
            if scoped || host_auth.as_deref() == Some(&*text) {
                command.env_remove(&name);
            }
        }
        let child = command
            .env("GIT_REFERENCE_BACKEND", "files")
            .current_dir(cwd)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn();
        let Ok(child) = child else {
            return Vec::new();
        };
        let Ok(Ok(output)) =
            tokio::time::timeout(Duration::from_secs(5), child.wait_with_output()).await
        else {
            return Vec::new();
        };
        if !output.status.success() || output.stdout.is_empty() {
            return Vec::new();
        }
        String::from_utf8_lossy(&output.stdout)
            .split('\n')
            .filter_map(|line| line.strip_prefix("worktree "))
            .map(|path| self.darwin_nfc(path))
            .collect()
    }

    /// TS `Dze`: each other git worktree of the resolved `dir` with its
    /// project folders ([`Self::candidate_dirs`]).
    pub(crate) async fn worktree_dirs(&self, resolved: &str) -> Vec<(String, PathBuf)> {
        let mut dirs = Vec::new();
        for tree in self.worktrees(resolved).await {
            if tree != resolved {
                for dir in self.candidate_dirs(&tree) {
                    dirs.push((tree.clone(), dir));
                }
            }
        }
        dirs
    }
}

/// TS `fO`: 1 to 64 ASCII letters, digits, `_` or `-`, and no Windows
/// device name.
fn valid_dir_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let device = ["con", "prn", "aux", "nul"].contains(&lower.as_str())
        || (lower.len() == 4
            && (lower.starts_with("com") || lower.starts_with("lpt"))
            && lower.as_bytes()[3].is_ascii_digit());
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
        && !device
}

/// TS `bF("--session-mirror")`: the flag is in argv, before any `--`.
fn session_mirror_flag() -> bool {
    let args: Vec<_> = std::env::args_os().collect();
    let Some(at) = args.iter().position(|arg| arg == "--session-mirror") else {
        return false;
    };
    args.iter()
        .position(|arg| arg == "--")
        .is_none_or(|end| at < end)
}

/// TS `GBe`'s probe: a 144-byte name under `<config>/projects` (else
/// `<config>`, else its parent) fails with ENAMETOOLONG.
fn rejects_long_names(config: &Path) -> bool {
    let projects = config.join("projects");
    let base = if projects.exists() {
        projects
    } else if config.exists() {
        config.to_path_buf()
    } else {
        match config.parent() {
            Some(parent) if parent.as_os_str().is_empty() => PathBuf::from("."),
            Some(parent) => parent.to_path_buf(),
            None => config.to_path_buf(),
        }
    };
    std::fs::symlink_metadata(base.join("x".repeat(SHORT_NAME_LIMIT + 1)))
        .is_err_and(|error| error.kind() == std::io::ErrorKind::InvalidFilename)
}

/// A real path as node prints it: without Windows' `\\?\` prefix.
fn plain_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) {
        if let Some(rest) = text.strip_prefix("\\\\?\\UNC\\") {
            return format!("\\\\{rest}");
        }
        if let Some(rest) = text.strip_prefix("\\\\?\\") {
            return rest.to_string();
        }
    }
    text.into_owned()
}

/// The entries of `dir` with their own (unfollowed) types, in node's
/// `readdir` order (byte order); `None` when `dir` cannot be read.
pub(crate) fn sorted_entries(dir: &Path) -> Option<Vec<(String, std::fs::FileType)>> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|entry| Some((entry.file_name(), entry.file_type().ok()?)))
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    Some(
        entries
            .into_iter()
            .map(|(name, kind)| (name.to_string_lossy().into_owned(), kind))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid_validation_is_strict_hyphenated() {
        assert!(is_valid_uuid("550e8400-e29b-41d4-a716-446655440000"));
        assert!(is_valid_uuid("550E8400-E29B-41D4-A716-446655440000"));
        assert!(!is_valid_uuid("550e8400e29b41d4a716446655440000"));
        assert!(!is_valid_uuid("{550e8400-e29b-41d4-a716-446655440000}"));
        assert!(!is_valid_uuid(
            "urn:uuid:550e8400-e29b-41d4-a716-446655440000"
        ));
        assert!(!is_valid_uuid("../../etc/passwd"));
    }

    #[test]
    fn sanitizes_project_paths() {
        assert_eq!(
            sanitize_path("/Users/alice/my project"),
            "-Users-alice-my-project"
        );
        assert_eq!(sanitize_path("/tmp/caf\u{e9}"), "-tmp-caf-");
        let long = "a".repeat(MAX_SANITIZED_LENGTH + 1);
        assert!(sanitize_path(&long).starts_with(&format!("{}-", "a".repeat(200))));
        assert_eq!(simple_hash("abc"), "22ci");
        // As TS: per UTF-16 unit, so an astral character is two (node-derived values).
        assert_eq!(sanitize_path("/tmp/\u{1f600}"), "-tmp---");
        assert_eq!(simple_hash(&"\u{1f600}".repeat(3)), "rhtlav");
        let long = format!("/x/{}", "\u{1f600}".repeat(120));
        assert_eq!(
            sanitize_path(&long),
            format!("-x{}-rq304y", "-".repeat(198))
        );
    }

    #[test]
    fn realpath_normalizes_missing_suffix() {
        let base = realpath(&std::env::temp_dir());
        let missing = base.join("does-not-exist-xyz").join("..").join("other");
        assert_eq!(realpath(&missing), base.join("other"));
    }

    fn projects(platform: Platform, fixed_name: Option<&str>, short_names: bool) -> Projects {
        Projects {
            dir: PathBuf::from("/nonexistent/projects"),
            platform,
            fixed_name: fixed_name.map(String::from),
            short_names,
        }
    }

    #[test]
    fn project_folder_names_follow_ts() {
        // Expected values: TS `ji` and `fO` (0.3.352) run in node.
        let long = format!("/tmp/{}", "a".repeat(150));
        let longer = format!("/tmp/\u{e9}{}", "b".repeat(240));
        let rows = [
            (
                None,
                false,
                long.as_str(),
                format!("-tmp-{}", "a".repeat(150)),
            ),
            (
                None,
                true,
                &long,
                format!("-tmp-{}-cfc202bd3377c695", "a".repeat(121)),
            ),
            (
                None,
                true,
                &longer,
                format!("-tmp--{}-2f33e5206da088b0", "b".repeat(120)),
            ),
            (None, true, "/tmp/p", "-tmp-p".to_string()),
            (Some("my_proj"), true, &long, "my_proj".to_string()),
        ];
        for (fixed, short, path, want) in rows {
            let got = projects(Platform::Linux, fixed, short).dir_name(path);
            assert_eq!(got, want, "{fixed:?} {short} {path}");
        }
        for (name, valid) in [
            ("my_proj-1", true),
            ("", false),
            ("a.b", false),
            ("COM1", false),
            ("com10", true),
            ("Lpt9", false),
            ("nulx", true),
            (&"x".repeat(64), true),
            (&"x".repeat(65), false),
            ("\u{e9}", false),
        ] {
            assert_eq!(valid_dir_name(name), valid, "{name}");
        }
    }

    #[test]
    fn windows_drive_spellings_follow_ts() {
        // Expected values: TS `tw` (0.3.352) run in node as win32.
        let rows: [(&str, &str, &[&str]); 12] = [
            (r"C:\proj", r"C:\proj", &[r"C:\proj"]),
            (
                r"X:\a\b",
                r"\\server\share\a\b",
                &[r"\\server\share\a\b", r"X:\a\b"],
            ),
            (
                "x:/a/b/",
                r"\\server\share\A\B",
                &[r"\\server\share\A\B", r"x:\a\b"],
            ),
            (r"X:\a\b", r"C:\real\a\c", &[r"C:\real\a\c"]),
            (r"X:\", r"\\server\share", &[r"\\server\share", r"X:\"]),
            (r"X:\a", r"x:\a", &[r"x:\a"]),
            (r"X:\a\\b", r"D:\x\a\b", &[r"D:\x\a\b", r"X:\a\b"]),
            ("X:a", r"D:\x\a", &[r"D:\x\a"]),
            ("rel", r"\\srv\share", &[r"\\srv\share", "\\\\srv\\share\\"]),
            (r"\\srv\share\x", r"\\srv\share\x", &[r"\\srv\share\x"]),
            (
                "C:\\\u{1c5}",
                "D:\\p\\\u{1c6}",
                &["D:\\p\\\u{1c6}", "C:\\\u{1c5}"],
            ),
            (r"C:\a\b", r"\a\b", &[r"\a\b", r"C:\a\b"]),
        ];
        let win32 = projects(Platform::Win32, None, false);
        for (dir, resolved, want) in rows {
            assert_eq!(win32.aliases(dir, resolved), want, "{dir} {resolved}");
        }
        let posix = projects(Platform::Darwin, None, false);
        assert_eq!(posix.aliases(r"X:\a\b", r"C:\real\a\b"), [r"C:\real\a\b"]);
    }
}
