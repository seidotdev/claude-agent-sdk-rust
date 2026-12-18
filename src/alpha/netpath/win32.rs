//! TS `n$`'s walk as node runs it on Windows: `r$` under `LA()`
//! (`literalLinkText: "opaque"`, no anchors) with node's `path.win32`
//! (v26.15.0) as `Ke` and `/[\\/]+/` as `_l`. There a name that cannot be
//! read ends the walk with no answer, as does a repeated link; it stops at
//! link text that is opaque (TS `bce`), names a UNC or NT path, or after 64
//! links.
//!
//! All rules test ASCII characters only, so byte offsets stand in for
//! node's UTF-16 offsets.

use super::{is_sep, macos_alias, net_folder, unc, wsl_share};
use std::collections::{HashSet, VecDeque};

/// What `lstat` (then `readlink`) of a name gives.
#[derive(Debug)]
pub(super) enum Probe {
    /// Either call failed.
    Fail,
    /// Not a link.
    Plain,
    /// A link, with its text as libuv reads it.
    Link(String),
}

/// `n$`'s walk of `path` on this machine.
#[cfg(windows)]
pub(super) fn stops(path: &str) -> bool {
    let cwd = std::env::current_dir()
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or_default();
    let drive_cwd = |device: &str| {
        std::env::var_os(format!("={device}")).map(|v| v.to_string_lossy().into_owned())
    };
    walk_stops(path, &cwd, &drive_cwd, &mut probe::lstat)
}

/// TS `r$` on Windows under `LA()`: whether it returns anything.
pub(super) fn walk_stops(
    path: &str,
    cwd: &str,
    drive_cwd: &dyn Fn(&str) -> Option<String>,
    probe: &mut dyn FnMut(&str) -> Probe,
) -> bool {
    if unc(path) && !wsl_share(path) {
        return false;
    }
    let resolved = resolve(path, cwd, drive_cwd);
    let start = root(&resolved);
    let mut at = start.to_string();
    let mut names = split(&resolved[start.len()..]);
    let mut hops = 0;
    let mut seen = HashSet::new();
    while hops < 64 {
        let Some(name) = names.front() else { break };
        let step = join(&at, name);
        if macos_alias(&step) {
            return true;
        }
        let text = match probe(&step) {
            Probe::Fail => return false,
            Probe::Plain => {
                names.pop_front();
                at = step;
                continue;
            }
            Probe::Link(text) => text,
        };
        hops += 1;
        let key = format!("{step}\0{}", Vec::from(names.clone()).join("\0"));
        if !seen.insert(key) {
            return false;
        }
        if opaque(&text) {
            return true;
        }
        names.pop_front();
        if !is_absolute(&text) {
            for name in split(&text).into_iter().rev() {
                names.push_front(name);
            }
            continue;
        }
        if unc(&text) && !wsl_share(&text) {
            return true;
        }
        let link_root = match root(&text) {
            "" => "\\",
            r => r,
        };
        let step_root = root(&step);
        let lone = |r: &str| r.len() == 1 && r.starts_with(is_sep);
        at = if lone(link_root) && !step_root.is_empty() && !lone(step_root) {
            step_root.to_string()
        } else {
            link_root.to_string()
        };
        for name in split(&text[link_root.len()..]).into_iter().rev() {
            names.push_front(name);
        }
    }
    !names.is_empty() || (hops > 0 && net_folder(&at))
}

/// `_l` split, empty names dropped.
fn split(path: &str) -> VecDeque<String> {
    path.split(is_sep)
        .filter(|n| !n.is_empty())
        .map(String::from)
        .collect()
}

/// TS `Nu`: a `..` name.
fn climbs(path: &str) -> bool {
    path.split(is_sep).any(|n| n == "..")
}

/// TS `bce` on Windows: link text with U+FFFD, a `..` name past leading
/// `.` and `..` names (TS `yce`), a drive-relative or rooted path, a `\\?\`
/// path to neither a drive nor `UNC`, or a name ending in a dot or space or
/// naming a device (TS `k0`).
fn opaque(text: &str) -> bool {
    let b = text.as_bytes();
    let sep = |i: usize| b.get(i).is_some_and(|&c| c == b'/' || c == b'\\');
    let drive =
        |i: usize| b.get(i).is_some_and(u8::is_ascii_alphabetic) && b.get(i + 1) == Some(&b':');
    let rest = if is_absolute(text) {
        text
    } else {
        leading_dots_cut(text)
    };
    let verbatim = sep(0) && sep(1) && b.get(2) == Some(&b'?') && sep(3);
    let verbatim_ok = verbatim
        && ((drive(4) && sep(6))
            || (b.get(4..7).is_some_and(|u| u.eq_ignore_ascii_case(b"UNC")) && sep(7)));
    text.contains('\u{fffd}')
        || climbs(rest)
        || (drive(0) && !sep(2))
        || (sep(0) && !sep(1))
        || (verbatim && !verbatim_ok)
        || text.split(is_sep).any(|name| {
            name != "." && name != ".." && (name.ends_with(['.', ' ']) || device_name(name))
        })
}

/// TS `yce`'s `/^(?:\.\.?(?:[\\/]+|$))+/` cut: leading `.` and `..` names.
fn leading_dots_cut(mut text: &str) -> &str {
    fn take(text: &str, n: usize) -> Option<&str> {
        let rest = text.get(n..)?;
        let cut = rest.trim_start_matches(['/', '\\']);
        (cut.len() < rest.len() || rest.is_empty()).then_some(cut)
    }
    loop {
        let next = text
            .starts_with("..")
            .then(|| take(text, 2))
            .flatten()
            .or_else(|| text.starts_with('.').then(|| take(text, 1)).flatten());
        match next {
            Some(cut) => text = cut,
            None => return text,
        }
    }
}

/// TS `k0`: a device name before any `.` or `:` (TS `vh`), or `CONIN$` /
/// `CONOUT$` and spaces.
fn device_name(name: &str) -> bool {
    let head = &name[..name.find(['.', ':']).unwrap_or(name.len())];
    let bare = head.trim_end_matches(' ');
    let lower = bare.to_ascii_lowercase();
    let mut chars = bare.chars();
    let numbered = bare.is_char_boundary(3)
        && (lower.starts_with("com") || lower.starts_with("lpt"))
        && chars
            .nth(3)
            .is_some_and(|c| c.is_ascii_digit() || matches!(c, '¹' | '²' | '³'))
        && chars.next().is_none();
    ["con", "prn", "aux", "nul"].contains(&lower.as_str())
        || numbered
        || ["conin$", "conout$"].contains(&bare.to_ascii_lowercase().as_str())
}

// ---------------------------------------------------------------------------
// node's `path.win32`
// ---------------------------------------------------------------------------

fn sep_at(b: &[u8], i: usize) -> bool {
    b.get(i).is_some_and(|&c| c == b'/' || c == b'\\')
}

/// Node's `isWindowsReservedName(path, colonIndex)`; `None` is `-1`, so
/// JS `slice(0, -1)` drops the last UTF-16 unit.
fn reserved(path: &str, colon: Option<usize>) -> bool {
    let device = match colon {
        Some(at) => &path[..at],
        None => match path.chars().next_back() {
            // Half of an astral character is left: no reserved name.
            Some(c) if c.len_utf16() == 2 => return false,
            Some(c) => &path[..path.len() - c.len_utf8()],
            None => "",
        },
    };
    let upper = device.to_uppercase();
    ["CON", "PRN", "AUX", "NUL"].contains(&upper.as_str())
        || (upper.chars().count() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper
                .chars()
                .nth(3)
                .is_some_and(|c| matches!(c, '1'..='9' | '¹' | '²' | '³')))
}

/// Node's `normalizeString` with `\` as separator.
fn normalize_string(path: &str, above_root: bool) -> String {
    let b = path.as_bytes();
    let mut res = String::new();
    let mut segment = 0usize;
    let mut last_slash: isize = -1;
    let mut dots: i32 = 0;
    let mut code = 0u8;
    for i in 0..=b.len() {
        if i < b.len() {
            code = b[i];
        } else if code == b'/' || code == b'\\' {
            break;
        } else {
            code = b'/';
        }
        if code == b'/' || code == b'\\' {
            let i = i as isize;
            if last_slash == i - 1 || dots == 1 {
            } else if dots == 2 {
                if res.len() < 2 || segment != 2 || !res.ends_with("..") {
                    if res.len() > 2 {
                        match res.len().checked_sub(segment + 1) {
                            None => {
                                res.clear();
                                segment = 0;
                            }
                            Some(cut) => {
                                res.truncate(cut);
                                segment = (res.len() as isize
                                    - 1
                                    - res.rfind('\\').map_or(-1, |x| x as isize))
                                    as usize;
                            }
                        }
                        last_slash = i;
                        dots = 0;
                        continue;
                    } else if !res.is_empty() {
                        res.clear();
                        segment = 0;
                        last_slash = i;
                        dots = 0;
                        continue;
                    }
                }
                if above_root {
                    res.push_str(if res.is_empty() { ".." } else { "\\.." });
                    segment = 2;
                }
            } else {
                let part = &path[(last_slash + 1) as usize..i as usize];
                if !res.is_empty() {
                    res.push('\\');
                }
                res.push_str(part);
                segment = (i - last_slash - 1) as usize;
            }
            last_slash = i;
            dots = 0;
        } else if code == b'.' && dots != -1 {
            dots += 1;
        } else {
            dots = -1;
        }
    }
    res
}

/// The `\\server\share` matcher node's `resolve` and `normalize` share:
/// the end of the server name and the start and end of the share name.
fn unc_root(b: &[u8]) -> Option<(usize, usize, usize)> {
    let len = b.len();
    let mut j = 2;
    while j < len && !sep_at(b, j) {
        j += 1;
    }
    if !(j < len && j != 2) {
        return None;
    }
    let server_end = j;
    while j < len && sep_at(b, j) {
        j += 1;
    }
    if !(j < len && j != server_end) {
        return None;
    }
    let share = j;
    while j < len && !sep_at(b, j) {
        j += 1;
    }
    Some((server_end, share, j))
}

/// Node's `path.win32.normalize`.
pub(crate) fn normalize(path: &str) -> String {
    let b = path.as_bytes();
    let len = b.len();
    if len == 0 {
        return ".".into();
    }
    if len == 1 {
        return if b[0] == b'/' {
            "\\".into()
        } else {
            path.into()
        };
    }
    let mut root_end = 0;
    let mut device: Option<String> = None;
    let mut absolute = false;
    if sep_at(b, 0) {
        absolute = true;
        if sep_at(b, 1) {
            if let Some((server_end, last, j)) = unc_root(b) {
                let first = &path[2..server_end];
                if first == "." || first == "?" {
                    device = Some(format!("\\\\{first}"));
                    root_end = 4;
                    let colon = path.find(':');
                    let end = colon.map_or(0, |c| c + 1);
                    let possible = if end > 4 { &path[4..end] } else { "" };
                    let at = possible.len().checked_sub(1);
                    if reserved(possible, at) {
                        device = Some(format!("\\\\?\\{possible}"));
                        root_end = 4 + possible.len();
                    }
                } else if j == len {
                    return format!("\\\\{first}\\{}\\", &path[last..]);
                } else {
                    device = Some(format!("\\\\{first}\\{}", &path[last..j]));
                    root_end = j;
                }
            }
        } else {
            root_end = 1;
        }
    } else if let Some(colon) = path.find(':').filter(|&c| c > 0) {
        if b[0].is_ascii_alphabetic() && colon == 1 {
            device = Some(path[..2].to_string());
            root_end = 2;
            if len > 2 && sep_at(b, 2) {
                absolute = true;
                root_end = 3;
            }
        } else if reserved(path, Some(colon)) {
            device = Some(path[..=colon].to_string());
            root_end = colon + 1;
        }
    }
    let mut tail = if root_end < len {
        normalize_string(&path[root_end..], !absolute)
    } else {
        String::new()
    };
    if tail.is_empty() && !absolute {
        tail = ".".into();
    }
    if !tail.is_empty() && sep_at(b, len - 1) {
        tail.push('\\');
    }
    if !absolute && device.is_none() && path.contains(':') {
        let t = tail.as_bytes();
        if t.len() >= 2 && t[0].is_ascii_alphabetic() && t[1] == b':' {
            return format!(".\\{tail}");
        }
        for (index, _) in path.match_indices(':') {
            if index == len - 1 || sep_at(b, index + 1) {
                return format!(".\\{tail}");
            }
        }
    }
    if reserved(path, path.find(':')) {
        return format!(".\\{}{tail}", device.as_deref().unwrap_or(""));
    }
    match device {
        None if absolute => format!("\\{tail}"),
        None => tail,
        Some(device) if absolute => format!("{device}\\{tail}"),
        Some(device) => format!("{device}{tail}"),
    }
}

/// Node's `path.win32.isAbsolute`.
pub(crate) fn is_absolute(path: &str) -> bool {
    let b = path.as_bytes();
    sep_at(b, 0) || (b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && sep_at(b, 2))
}

/// Node's `path.win32.join` of two parts.
pub(crate) fn join(first: &str, second: &str) -> String {
    let parts: Vec<&str> = [first, second]
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect();
    let Some(&lead) = parts.first() else {
        return ".".into();
    };
    let mut joined = parts.join("\\");
    let l = lead.as_bytes();
    let mut replace = true;
    let mut slashes = 0;
    if sep_at(l, 0) {
        slashes += 1;
        if l.len() > 1 && sep_at(l, 1) {
            slashes += 1;
            if l.len() > 2 {
                if sep_at(l, 2) {
                    slashes += 1;
                } else {
                    replace = false;
                }
            }
        }
    }
    if replace {
        let j = joined.as_bytes();
        while slashes < j.len() && sep_at(j, slashes) {
            slashes += 1;
        }
        if slashes >= 2 {
            joined = format!("\\{}", &joined[slashes..]);
        }
    }
    let device = joined
        .split('\\')
        .filter(|p| !p.is_empty())
        .any(|p| p.find(':').is_some_and(|c| reserved(p, Some(c))));
    if device {
        return joined.replace('/', "\\");
    }
    normalize(&joined)
}

/// Node's `path.win32.parse(path).root`.
pub(crate) fn root(path: &str) -> &str {
    let b = path.as_bytes();
    let len = b.len();
    if len == 0 {
        return "";
    }
    if len == 1 {
        return if sep_at(b, 0) { path } else { "" };
    }
    let mut root_end = 0;
    if sep_at(b, 0) {
        root_end = 1;
        if sep_at(b, 1) {
            let mut j = 2;
            while j < len && !sep_at(b, j) {
                j += 1;
            }
            if j < len && j != 2 {
                let mut last = j;
                while j < len && sep_at(b, j) {
                    j += 1;
                }
                if j < len && j != last {
                    last = j;
                    while j < len && !sep_at(b, j) {
                        j += 1;
                    }
                    if j == len {
                        root_end = j;
                    } else if j != last {
                        root_end = j + 1;
                    }
                }
            }
        }
    } else if b[0].is_ascii_alphabetic() && b[1] == b':' {
        if len <= 2 {
            return path;
        }
        root_end = 2;
        if sep_at(b, 2) {
            if len == 3 {
                return path;
            }
            root_end = 3;
        }
    }
    &path[..root_end]
}

/// Node's `path.win32.resolve` of one path, `process.cwd()` being `cwd` and
/// `process.env["=X:"]` being `drive_cwd("X:")`.
pub(crate) fn resolve(path: &str, cwd: &str, drive_cwd: &dyn Fn(&str) -> Option<String>) -> String {
    let mut device = String::new();
    let mut tail = String::new();
    let mut absolute = false;
    // JS: `for (i = 0; i >= -1; i--)`, the path, then a current folder.
    for round in 0..2 {
        let current = if round == 0 {
            if path.is_empty() {
                continue;
            }
            path.to_string()
        } else if device.is_empty() {
            if (path.is_empty() || path == ".") && cwd.starts_with(['/', '\\']) {
                // Node's fast path; off Windows it also turns `/` into a backslash
                // (a Windows cwd has none).
                return cwd.replace('/', "\\");
            }
            cwd.to_string()
        } else {
            let p = drive_cwd(&device)
                .filter(|p| !p.is_empty())
                .unwrap_or_else(|| cwd.to_string());
            let head: String = p.chars().take(2).collect();
            if head.to_lowercase() != device.to_lowercase() && p.encode_utf16().nth(2) == Some(92) {
                format!("{device}\\")
            } else {
                p
            }
        };
        let b = current.as_bytes();
        let len = b.len();
        let mut root_end = 0;
        let mut dev = String::new();
        let mut is_abs = false;
        if len == 1 {
            if sep_at(b, 0) {
                root_end = 1;
                is_abs = true;
            }
        } else if sep_at(b, 0) {
            is_abs = true;
            if !sep_at(b, 1) {
                root_end = 1;
            } else if let Some((server_end, share, j)) = unc_root(b) {
                let first = &current[2..server_end];
                if first != "." && first != "?" {
                    dev = format!("\\\\{first}\\{}", &current[share..j]);
                    root_end = j;
                } else {
                    dev = format!("\\\\{first}");
                    root_end = 4;
                }
            }
        } else if b[0].is_ascii_alphabetic() && b.get(1) == Some(&b':') {
            dev = current[..2].to_string();
            root_end = 2;
            if len > 2 && sep_at(b, 2) {
                is_abs = true;
                root_end = 3;
            }
        }
        if !dev.is_empty() {
            if device.is_empty() {
                device = dev;
            } else if dev.to_lowercase() != device.to_lowercase() {
                continue;
            }
        }
        if absolute {
            if !device.is_empty() {
                break;
            }
        } else {
            tail = format!("{}\\{tail}", &current[root_end..]);
            absolute = is_abs;
            if is_abs && !device.is_empty() {
                break;
            }
        }
    }
    let tail = normalize_string(&tail, !absolute);
    if absolute {
        format!("{device}\\{tail}")
    } else if device.is_empty() && tail.is_empty() {
        ".".into()
    } else {
        format!("{device}{tail}")
    }
}

/// Node's `path.win32.dirname`.
pub(crate) fn dirname(path: &str) -> &str {
    let b = path.as_bytes();
    let len = b.len();
    if len == 0 {
        return ".";
    }
    if len == 1 {
        return if sep_at(b, 0) { path } else { "." };
    }
    let (mut root_end, mut offset) = (None, 0);
    if sep_at(b, 0) {
        (root_end, offset) = (Some(1), 1);
        if sep_at(b, 1) {
            let mut j = 2;
            while j < len && !sep_at(b, j) {
                j += 1;
            }
            if j < len && j != 2 {
                let mut last = j;
                while j < len && sep_at(b, j) {
                    j += 1;
                }
                if j < len && j != last {
                    last = j;
                    while j < len && !sep_at(b, j) {
                        j += 1;
                    }
                    if j == len {
                        return path;
                    }
                    if j != last {
                        (root_end, offset) = (Some(j + 1), j + 1);
                    }
                }
            }
        }
    } else if b[0].is_ascii_alphabetic() && b[1] == b':' {
        let end = if len > 2 && sep_at(b, 2) { 3 } else { 2 };
        (root_end, offset) = (Some(end), end);
    }
    let mut matched_slash = true;
    for i in (offset..len).rev() {
        if !sep_at(b, i) {
            matched_slash = false;
        } else if !matched_slash {
            return &path[..i];
        }
    }
    root_end.map_or(".", |end| &path[..end])
}

/// Node's `path.win32.relative`, over UTF-16 units as node counts them.
pub(crate) fn relative(
    from: &str,
    to: &str,
    cwd: &str,
    drive_cwd: &dyn Fn(&str) -> Option<String>,
) -> String {
    if from == to {
        return String::new();
    }
    let (from_orig, to_orig) = (resolve(from, cwd, drive_cwd), resolve(to, cwd, drive_cwd));
    let (from_low, to_low) = (from_orig.to_lowercase(), to_orig.to_lowercase());
    if from_orig == to_orig || from_low == to_low {
        return String::new();
    }
    let units = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    let (fo, tor, from, to) = (
        units(&from_orig),
        units(&to_orig),
        units(&from_low),
        units(&to_low),
    );
    if fo.len() != from.len() || tor.len() != to.len() {
        let split = |s: &str| {
            let mut parts: Vec<String> = s.split('\\').map(String::from).collect();
            if parts.last().is_some_and(String::is_empty) {
                parts.pop();
            }
            parts
        };
        let (fs, ts) = (split(&from_orig), split(&to_orig));
        let length = fs.len().min(ts.len());
        let i = (0..length)
            .find(|&i| fs[i].to_lowercase() != ts[i].to_lowercase())
            .unwrap_or(length);
        return if i == 0 {
            to_orig
        } else if i == length {
            if ts.len() > length {
                ts[i..].join("\\")
            } else if fs.len() > length {
                "..\\".repeat(fs.len() - 1 - i) + ".."
            } else {
                String::new()
            }
        } else {
            "..\\".repeat(fs.len() - i) + &ts[i..].join("\\")
        };
    }
    const BS: u16 = b'\\' as u16;
    let slice = |a: usize, b: usize| String::from_utf16_lossy(&tor[a.min(b)..b]);
    let trimmed = |s: &[u16]| {
        let start = s.iter().take_while(|&&c| c == BS).count();
        let mut end = s.len();
        while end > start + 1 && s[end - 1] == BS {
            end -= 1;
        }
        (start, end)
    };
    let (from_start, from_end) = trimmed(&from);
    let (to_start, to_end) = trimmed(&to);
    let (from_len, to_len) = (from_end - from_start, to_end - to_start);
    let length = from_len.min(to_len);
    let mut last_common: Option<usize> = None;
    let mut i = 0;
    while i < length {
        let code = from[from_start + i];
        if code != to[to_start + i] {
            break;
        }
        if code == BS {
            last_common = Some(i);
        }
        i += 1;
    }
    if i != length {
        if last_common.is_none() {
            return to_orig;
        }
    } else {
        if to_len > length {
            if to[to_start + i] == BS {
                return slice(to_start + i + 1, tor.len());
            }
            if i == 2 {
                return slice(to_start + i, tor.len());
            }
        }
        if from_len > length {
            if from[from_start + i] == BS {
                last_common = Some(i);
            } else if i == 2 {
                last_common = Some(3);
            }
        }
    }
    let last_common = last_common.unwrap_or(0);
    let first = from_start + last_common + 1;
    let mut out = String::new();
    if first <= from_end {
        let ups = from[first..from_end].iter().filter(|&&c| c == BS).count() + 1;
        out = vec![".."; ups].join("\\");
    }
    let mut to_start = to_start + last_common;
    if !out.is_empty() {
        return out + &slice(to_start, to_end);
    }
    if tor.get(to_start) == Some(&BS) {
        to_start += 1;
    }
    slice(to_start, to_end)
}

#[cfg(windows)]
pub(crate) mod probe {
    //! libuv's `lstat` and `readlink` on Windows: the path as given (no
    //! `\\?\` prefix), a reparse point counted as a link only when libuv can
    //! read it as one (a symlink, a junction to a drive, an app execution
    //! alias), and its text with `\??\` taken off as libuv does.

    use super::Probe;
    use std::ffi::c_void;
    use std::os::windows::fs::MetadataExt;
    use std::os::windows::io::FromRawHandle;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateFileW(
            name: *const u16,
            access: u32,
            share: u32,
            security: *mut c_void,
            disposition: u32,
            flags: u32,
            template: *mut c_void,
        ) -> *mut c_void;
        fn DeviceIoControl(
            handle: *mut c_void,
            code: u32,
            input: *mut c_void,
            input_size: u32,
            output: *mut c_void,
            output_size: u32,
            returned: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
    }

    const FILE_READ_ATTRIBUTES: u32 = 0x80;
    const SHARE_ALL: u32 = 0x7;
    const OPEN_EXISTING: u32 = 3;
    pub(crate) const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    pub(crate) const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    pub(crate) const REPARSE_POINT: u32 = 0x400;
    const FSCTL_GET_REPARSE_POINT: u32 = 0x0009_00A8;
    const SYMLINK: u32 = 0xA000_000C;
    const MOUNT_POINT: u32 = 0xA000_0003;
    const APPEXECLINK: u32 = 0x8000_001B;
    pub(crate) const SYMLINK_NOT_SUPPORTED: u32 = 1464;

    /// `CreateFileW` with read-attributes access, every share mode and
    /// `flags`; the error is `GetLastError()`.
    pub(crate) fn open(path: &str, flags: u32) -> Result<std::fs::File, u32> {
        open_with(path, FILE_READ_ATTRIBUTES, SHARE_ALL, flags)
    }

    pub(crate) fn open_with(
        path: &str,
        access: u32,
        share: u32,
        flags: u32,
    ) -> Result<std::fs::File, u32> {
        let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
        // SAFETY: `wide` is NUL-terminated and outlives the call; the handle
        // is owned by the returned `File`, which closes it.
        unsafe {
            let handle = CreateFileW(
                wide.as_ptr(),
                access,
                share,
                std::ptr::null_mut(),
                OPEN_EXISTING,
                flags,
                std::ptr::null_mut(),
            );
            if handle as isize == -1 {
                return Err(last_error());
            }
            Ok(std::fs::File::from_raw_handle(handle))
        }
    }

    pub(crate) fn last_error() -> u32 {
        std::io::Error::last_os_error()
            .raw_os_error()
            .map_or(0, |e| e as u32)
    }

    /// libuv `fs__readlink_handle`: the error is `GetLastError()` of the
    /// read, or `ERROR_SYMLINK_NOT_SUPPORTED` for a reparse point that is
    /// no link.
    pub(crate) fn read_link(file: &std::fs::File) -> Result<String, u32> {
        read_link_text(file).map_err(|read| read.unwrap_or(SYMLINK_NOT_SUPPORTED))
    }

    /// `Err(Some(code))` when the read failed, `Err(None)` when no link.
    fn read_link_text(file: &std::fs::File) -> Result<String, Option<u32>> {
        use std::os::windows::io::AsRawHandle;
        let mut buf = vec![0u8; 16 * 1024];
        let mut got = 0u32;
        // SAFETY: the buffer is valid for its length and `got` for a u32.
        let ok = unsafe {
            DeviceIoControl(
                file.as_raw_handle(),
                FSCTL_GET_REPARSE_POINT,
                std::ptr::null_mut(),
                0,
                buf.as_mut_ptr().cast(),
                buf.len() as u32,
                &mut got,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(Some(last_error()));
        }
        parse(&buf[..got as usize]).ok_or(None)
    }

    /// The link text in reparse data, as libuv reads it.
    fn parse(buf: &[u8]) -> Option<String> {
        let u16_at = |i: usize| buf.get(i..i + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
        let u32_at = |i: usize| {
            buf.get(i..i + 4)
                .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        };
        let units = |from: usize, bytes: usize| -> Option<Vec<u16>> {
            let raw = buf.get(from..from + bytes)?;
            Some(
                raw.as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| u16::from_le_bytes(*c))
                    .collect(),
            )
        };
        let drive_prefixed = |t: &[u16]| {
            t.len() >= 6
                && t[..4] == [92, 63, 63, 92]
                && (t[4] as u8 as char).is_ascii_alphabetic()
                && t[4] < 128
                && t[5] == u16::from(b':')
                && (t.len() == 6 || t[6] == 92)
        };
        let target: Vec<u16> = match u32_at(0)? {
            SYMLINK => {
                let t = units(20 + usize::from(u16_at(8)?), usize::from(u16_at(10)?))?;
                if t.len() >= 4 && t[..4] == [92, 63, 63, 92] {
                    if drive_prefixed(&t) {
                        t[4..].to_vec()
                    } else if t.len() >= 8
                        && String::from_utf16_lossy(&t[4..7]).eq_ignore_ascii_case("UNC")
                        && t[7] == 92
                    {
                        let mut out = vec![92u16];
                        out.extend_from_slice(&t[7..]);
                        out
                    } else {
                        t
                    }
                } else {
                    t
                }
            }
            MOUNT_POINT => {
                let t = units(16 + usize::from(u16_at(8)?), usize::from(u16_at(10)?))?;
                if !drive_prefixed(&t) {
                    return None;
                }
                t[4..].to_vec()
            }
            APPEXECLINK => {
                if u32_at(8)? < 3 {
                    return None;
                }
                let list = units(12, buf.len().checked_sub(12)?)?;
                let mut strings = list.split(|&u| u == 0);
                let (a, b) = (strings.next()?, strings.next()?);
                let t = strings.next()?;
                if a.is_empty() || b.is_empty() || t.is_empty() {
                    return None;
                }
                let abs = t.len() >= 3
                    && t[0] < 128
                    && (t[0] as u8).is_ascii_alphabetic()
                    && t[1] == u16::from(b':')
                    && t[2] == 92;
                if !abs {
                    return None;
                }
                t.to_vec()
            }
            _ => return None,
        };
        Some(String::from_utf16_lossy(&target))
    }

    /// libuv `fs__stat_impl` (`lstat`), then `readlink` for a link.
    pub(super) fn lstat(path: &str) -> Probe {
        let Ok(file) = open(path, BACKUP_SEMANTICS | OPEN_REPARSE_POINT) else {
            return Probe::Fail;
        };
        let Ok(meta) = file.metadata() else {
            return Probe::Fail;
        };
        if meta.file_attributes() & REPARSE_POINT == 0 {
            return Probe::Plain;
        }
        match read_link(&file) {
            Ok(text) => Probe::Link(text),
            // libuv retries a reparse point that is no link as `stat`.
            Err(_) => match open(path, BACKUP_SEMANTICS) {
                Ok(_) => Probe::Plain,
                Err(_) => Probe::Fail,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Node-derived: TS `r$` under `LA()` with `process.platform` set to
    /// `win32`, `Ke` = `path.win32`, `process.cwd()` = `C:\work`, over the
    /// same fake file system (unlisted names are missing). Columns: path,
    /// file system, whether the walk stops, names probed.
    #[test]
    fn windows_walk_follows_ts() {
        let mut lp = Vec::new();
        for i in 0..70 {
            lp.push((format!("C:\\l{i}"), format!("link:C:\\l{}", i + 1)));
        }
        let rows: Vec<(&str, Files, bool, usize)> = vec![
            (r"C:\a\b", vec![], false, 1),
            (
                r"C:\a\b",
                fs(&[(r"C:\a", "dir"), (r"C:\a\b", "dir")]),
                false,
                2,
            ),
            (
                r"C:\a\b",
                fs(&[(r"C:\a", "link:CON"), (r"C:\a\b", "dir")]),
                true,
                1,
            ),
            (
                r"C:\a\b",
                fs(&[(r"C:\a", r"link:d\x."), (r"C:\a\b", "dir")]),
                true,
                1,
            ),
            (r"C:\a\b", fs(&[(r"C:\a", "link:D:rel")]), true, 1),
            (r"C:\a\b", fs(&[(r"C:\a", r"link:\rooted")]), true, 1),
            (r"C:\a\b", fs(&[(r"C:\a", r"link:\\srv\share")]), true, 1),
            (
                r"C:\a\b",
                fs(&[
                    (r"C:\a", r"link:\\wsl$\Ubuntu\home"),
                    (r"\\wsl$\Ubuntu\home", "dir"),
                    (r"\\wsl$\Ubuntu\home\b", "dir"),
                ]),
                false,
                3,
            ),
            (r"C:\a\b", fs(&[(r"C:\a", r"link:\\?\C:\t")]), true, 1),
            (r"C:\a\b", fs(&[(r"C:\a", r"link:\\?\Volume{x}\")]), true, 1),
            (
                r"C:\a\b",
                fs(&[
                    (r"C:\a", r"link:..\x"),
                    (r"C:\x", "dir"),
                    (r"C:\x\b", "dir"),
                ]),
                false,
                2,
            ),
            (r"C:\a\b", fs(&[(r"C:\a", r"link:x\..\..\y")]), true, 1),
            (
                r"C:\a\b",
                fs(&[
                    (r"C:\a", r"link:D:\t"),
                    (r"D:\t", "dir"),
                    (r"D:\t\b", "dir"),
                ]),
                false,
                3,
            ),
            (r"C:\a", fs(&[(r"C:\a", r"link:C:\a")]), false, 2),
            (
                r"a\b",
                fs(&[
                    (r"C:\work", "dir"),
                    (r"C:\work\a", "dir"),
                    (r"C:\work\a\b", "link:nul.txt"),
                ]),
                true,
                3,
            ),
            (
                r"\\srv\share\a",
                fs(&[(r"\\srv\share\a", "link:CON")]),
                false,
                0,
            ),
            (r"C:\l0", lp, true, 64),
        ];
        for (path, files, stops, probes) in rows {
            let mut probed = 0;
            let mut probe = |name: &str| {
                probed += 1;
                match files
                    .iter()
                    .find(|(p, _)| p == name)
                    .map(|(_, a)| a.as_str())
                {
                    None => Probe::Fail,
                    Some("dir") => Probe::Plain,
                    Some(link) => Probe::Link(link["link:".len()..].to_string()),
                }
            };
            let got = walk_stops(path, r"C:\work", &|_| None, &mut probe);
            assert_eq!((got, probed), (stops, probes), "{path} {files:?}");
        }
    }

    type Files = Vec<(String, String)>;

    fn fs(rows: &[(&str, &str)]) -> Files {
        rows.iter()
            .map(|(p, a)| (p.to_string(), a.to_string()))
            .collect()
    }
}
