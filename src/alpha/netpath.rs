//! TS `wu` (bundle `core-htp8sts0.mjs`, 0.3.352): where a managed document
//! really lives, as `ah` asks it while `Xl` decides whether a cloud session
//! holds the document. A network path is told by its spelling (`po`), then
//! by a walk that follows links name by name (`fn` over the walker `Hu`,
//! bundle `core-xt4q42yg.mjs`, with `ah`'s options `ih`: network paths
//! surface raw, an unreadable name is unverified, and a link whose text
//! climbs with `..` is opaque). `Xl` never runs on Windows, so this is the
//! POSIX side of TS; the UNC and `\??\` rules still apply to link text.
//!
//! Paths are strings, as node sees them: bytes that are not UTF-8 read as
//! U+FFFD. The spelling rules build everywhere; the walks need a POSIX
//! file system, and Windows' walk is `crate::sessions::win32_walk`.
#![cfg_attr(not(unix), allow(dead_code))]

#[cfg(unix)]
use std::collections::HashSet;

// `workspace_trust` checks `path.win32.isAbsolute` on every platform.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) mod win32;

/// TS `wu`'s answer.
#[cfg(unix)]
#[derive(Debug, PartialEq)]
pub(super) enum Place {
    /// ENOENT or ENOTDIR on the way: no document.
    Gone,
    /// The walk or `realpath(3)` could not tell.
    Unverified,
    /// On a network share, reached at this path.
    Network(#[cfg_attr(not(test), allow(dead_code))] String),
    /// A local real path.
    Real,
}

/// TS `wu`.
#[cfg(unix)]
pub(super) fn place(path: &str) -> Place {
    if is_network(path) && !wsl_share(path) {
        return Place::Network(path.to_string());
    }
    match junction(path, true) {
        Some(Junction::Network(at)) => return Place::Network(at),
        Some(Junction::Unverified) => return Place::Unverified,
        None => {}
    }
    // TS `Me` only strips `\\?\` prefixes, which a POSIX real path never has.
    match std::fs::canonicalize(path) {
        Ok(_) => Place::Real,
        Err(err) if matches!(err.raw_os_error(), Some(libc::ENOENT | libc::ENOTDIR)) => Place::Gone,
        Err(_) => Place::Unverified,
    }
}

/// TS `So` (`wle` or `Xo`): spelled as a UNC path that is no WSL share, an
/// NT object or device path, a share, `/net`, a macOS alias, or under
/// `/Network`.
pub(crate) fn special(path: &str) -> bool {
    (unc(path) && !wsl_share(path))
        || share_root(path).is_some()
        || net_folder(path)
        || nt_device(path)
        || macos_alias(path)
        || under_network(path)
}

/// TS `Z0`: under `\GLOBAL??`, `\GLOBALROOT`, `\DosDevices` or `\Device`.
pub(crate) fn nt_device(path: &str) -> bool {
    path.starts_with(is_sep)
        && ["GLOBAL??", "GLOBALROOT", "DosDevices", "Device"]
            .iter()
            .any(|name| {
                path.get(1..=name.len())
                    .is_some_and(|got| got.eq_ignore_ascii_case(name))
                    && path[name.len() + 1..].starts_with(is_sep)
            })
}

/// TS `n$`: a path the listing does not resolve: one with a `..` name, a
/// UNC path that is no WSL share, a share or `/net`, or one whose walk ends
/// on a network path, a macOS alias, U+FFFD link text or 64 links.
pub(crate) fn unwalkable(path: &str) -> bool {
    path.split(is_sep).any(|name| name == "..")
        || (unc(path) && !wsl_share(path))
        || share_root(path).is_some()
        || net_folder(path)
        || walk_stops(path)
}

/// TS `n$`'s walk (`Np(NA, path, LA())`) found something to stop at.
#[cfg(unix)]
fn walk_stops(path: &str) -> bool {
    junction(path, false).is_some()
}

#[cfg(windows)]
fn walk_stops(path: &str) -> bool {
    win32::stops(path)
}

#[cfg(not(any(unix, windows)))]
fn walk_stops(_: &str) -> bool {
    false
}

/// What the walk (TS `Hu`) found: a network path, or a stop TS reads as
/// unverified (`Ce`, unverified ancestry, and `_t`, opaque link text).
#[cfg(unix)]
#[derive(Debug, PartialEq)]
enum Junction {
    Network(String),
    Unverified,
}

/// TS `fn(fs, path, ih)` (`raw`) or the session listing's `Np(NA, path,
/// LA())`: walk `path` from `/`, one name at a time, and follow each link by
/// its text. Without `raw` (TS `surfaceNetworkRaw`, unverified ancestry and
/// opaque link text) `/Network` counts on macOS only (TS `gp`), an
/// unreadable name ends the walk with no answer, and only link text with
/// U+FFFD stops it.
#[cfg(unix)]
fn junction(path: &str, raw: bool) -> Option<Junction> {
    use Junction::{Network, Unverified};
    let network =
        |r: &str| under_network(r) && (raw || cfg!(target_os = "macos") || share_root(r).is_some());
    let unread = |errno: Option<i32>, hopped: bool, names: &[String]| {
        if raw {
            unreadable(errno, hopped, names)
        } else {
            None
        }
    };
    if network(path) {
        return Some(Network(path.to_string()));
    }
    if (unc(path) && !wsl_share(path)) || share_root(path).is_some() {
        return None;
    }
    let mut at = String::from("/");
    let mut names: Vec<String> = resolve(path)
        .split('/')
        .filter(|n| !n.is_empty())
        .map(String::from)
        .collect();
    let mut hops = 0;
    let mut seen = HashSet::new();
    while hops < 64 {
        let Some(name) = names.first() else { break };
        let step = join(&[&at, name]);
        if share_root(&step).is_some() || network(&step) {
            return Some(Network(collapse(&step, &names[1..])));
        }
        if macos_alias(&step) {
            return Some(Unverified);
        }
        let in_fd = cfg!(target_os = "macos") && step != "/dev/fd" && within(&step, "/dev/fd");
        if in_fd
            && dirname(&step) == "/dev/fd"
            && names.iter().skip(1).any(|n| n == ".." || n == ".")
        {
            names.remove(0);
            while names.first().is_some_and(|n| n == ".") && names.len() > 1 {
                names.remove(0);
            }
            at = step;
            continue;
        }
        let meta = if in_fd {
            Err(Some(libc::ENOENT))
        } else {
            std::fs::symlink_metadata(&step).map_err(|e| e.raw_os_error())
        };
        let meta = match meta {
            Ok(meta) => meta,
            Err(errno) => {
                if errno.is_some_and(|e| {
                    !matches!(e, libc::ENOENT | libc::ENOTDIR | libc::ENAMETOOLONG)
                }) && opens_as_folder(&step)
                {
                    names.remove(0);
                    at = step;
                    continue;
                }
                return unread(errno, hops > 0, &names);
            }
        };
        if !meta.file_type().is_symlink() {
            names.remove(0);
            at = step;
            continue;
        }
        hops += 1;
        if !seen.insert(format!("{step}\0{}", names.join("\0"))) {
            return None;
        }
        let text = match std::fs::read_link(&step) {
            Ok(text) => text.to_string_lossy().into_owned(),
            Err(err) => return unread(err.raw_os_error(), hops > 0, &names),
        };
        let stops = if raw {
            opaque(&text)
        } else {
            text.contains('\u{fffd}')
        };
        if stops {
            return Some(Unverified);
        }
        // TS's `ce` (the share a link landed on) only answers for text with
        // U+FFFD, which `opaque` already stopped.
        if !text.starts_with('/') {
            let parts: Vec<String> = text
                .split('/')
                .filter(|n| !n.is_empty())
                .map(String::from)
                .collect();
            let base = if at.ends_with('/') {
                at.clone()
            } else {
                format!("{at}/")
            };
            let rest: Vec<&str> = parts
                .iter()
                .chain(&names[1..])
                .map(String::as_str)
                .collect();
            if raw {
                if let Some(share) = share_landing(&format!("{base}{}", rest.join("/"))) {
                    return Some(Network(share));
                }
            }
            names.remove(0);
            names.splice(0..0, parts);
            continue;
        }
        if raw && names.len() > 1 && net_folder(&text) {
            let mut whole = vec![text.as_str()];
            whole.extend(names[1..].iter().map(String::as_str));
            if let Some(share) = share_landing(&whole.join("/")) {
                return Some(Network(share));
            }
        }
        if (unc(&text) && !wsl_share(&text))
            || share_root(&text).is_some()
            || (!dotted(&text) && network(&text))
        {
            return Some(Network(collapse(&text, &names[1..])));
        }
        if raw
            && dotted(&text)
            && (unc(&text)
                || share_root(&text).is_some()
                || under_network(&text)
                || net_folder(&text))
        {
            names.remove(0);
            return Some(Network(if names.is_empty() {
                text
            } else {
                format!("{text}/{}", names.join("/"))
            }));
        }
        names.remove(0);
        let mut parts: Vec<String> = text
            .split('/')
            .filter(|n| !n.is_empty())
            .map(String::from)
            .collect();
        parts.append(&mut names);
        names = parts;
        at = String::from("/");
    }
    if !names.is_empty() {
        return Some(Unverified);
    }
    if (hops > 0 && net_folder(&at)) || network(&at) {
        return Some(Network(at));
    }
    None
}

/// TS `Iu` with `unreadableAncestry: "unverified"`: a name that cannot be
/// read stops the walk unverified, unless it is missing, or too long while
/// no link was followed and no name left is dots or ends in a dot or space.
#[cfg(unix)]
fn unreadable(errno: Option<i32>, hopped: bool, names: &[String]) -> Option<Junction> {
    match errno {
        Some(libc::ENOENT | libc::ENOTDIR) => None,
        Some(libc::ENAMETOOLONG)
            if !hopped && !names.iter().any(|n| dotted(n)) && !names[0].ends_with(['.', ' ']) =>
        {
            None
        }
        _ => Some(Junction::Unverified),
    }
}

/// The `opendirNofollow` probe: the name opens as a folder that is no link.
#[cfg(unix)]
fn opens_as_folder(path: &str) -> bool {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)
        .is_ok()
}

/// TS `po`: spelled as a network path.
fn is_network(r: &str) -> bool {
    unc(r)
        || share_root(r).is_some()
        || (cfg!(target_os = "macos") && under_network(r))
        || macos_alias(r)
}

pub(crate) fn is_sep(c: char) -> bool {
    c == '/' || c == '\\'
}

/// TS `B`: a UNC path (two leading separators) or an NT object path.
pub(crate) fn unc(r: &str) -> bool {
    let mut chars = r.chars();
    (chars.next().is_some_and(is_sep) && chars.next().is_some_and(is_sep)) || nt_object(r)
}

/// TS `qo`: `\??\`, spelled as is or after `path.win32.normalize`.
fn nt_object(r: &str) -> bool {
    let b = r.as_bytes();
    let sep = |c: u8| c == b'/' || c == b'\\';
    if b.len() >= 4 && sep(b[0]) && &b[1..3] == b"??" && sep(b[3]) {
        return true;
    }
    // `win32.normalize` gives a leading `\` only to a path with exactly one
    // leading separator: `\` + the names resolved below the root, and a
    // trailing `\` when the path ended in a separator.
    if !r.contains("??") || b.first().is_none_or(|&c| !sep(c)) || b.get(1).is_some_and(|&c| sep(c))
    {
        return false;
    }
    let names = resolved(r.split(is_sep));
    names.first() == Some(&"??") && (names.len() > 1 || b.last().is_some_and(|&c| sep(c)))
}

/// TS `Ee` (`up`) off Windows: `\\wsl$\<distro>` or `\\wsl.localhost\<distro>`.
pub(crate) fn wsl_share(r: &str) -> bool {
    let mut chars = r.chars();
    if !(chars.next().is_some_and(is_sep) && chars.next().is_some_and(is_sep)) {
        return false;
    }
    let rest = &r[2..];
    let Some(host) = ["wsl$", "wsl.localhost"].into_iter().find(|h| {
        rest.get(..h.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(h))
    }) else {
        return false;
    };
    let Some(rest) = rest[host.len()..].strip_prefix(is_sep) else {
        return false;
    };
    // `^\.{0,2}[. ]*$`: a distro of dots and spaces only (or none) is none.
    !rest
        .split(is_sep)
        .next()
        .unwrap_or("")
        .chars()
        .all(|c| c == '.' || c == ' ')
}

/// Names of a `/`-split path with `.` dropped and `..` taken back, as TS's
/// lexical walks keep them (`..` above the root is dropped).
fn resolved<'a>(names: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut out = Vec::new();
    for name in names {
        match name {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            _ => out.push(name),
        }
    }
    out
}

/// TS `yl`: drop format characters, then fold case as JS does.
fn fold(name: &str) -> String {
    let kept: String = name
        .chars()
        .filter(|c| {
            !matches!(c, '\u{200c}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{206a}'..='\u{206f}' | '\u{feff}')
        })
        .collect();
    kept.to_uppercase().to_lowercase()
}

/// TS `_l` over folded names: `/net/<host>` or `/Network/Servers/<host>`.
fn is_share(names: &[String]) -> bool {
    match names {
        [first, _] => first == "net",
        [first, second, _] => first == "network" && second == "servers",
        _ => false,
    }
}

/// TS `zo` (`Bt` and `se` off Windows): the automount share root a path
/// reaches (the first two names folded), if any.
pub(crate) fn share_root(r: &str) -> Option<String> {
    if !r.starts_with('/') {
        return None;
    }
    let (mut names, mut folded): (Vec<&str>, Vec<String>) = (Vec::new(), Vec::new());
    for name in r.split('/') {
        match name {
            "" | "." => continue,
            ".." => {
                names.pop();
                folded.pop();
                continue;
            }
            _ => {}
        }
        names.push(name);
        folded.push(if names.len() <= 2 {
            fold(name)
        } else {
            name.to_string()
        });
        if is_share(&folded) {
            return Some(format!("/{}", names.join("/")));
        }
    }
    None
}

/// TS `sr`: the host of the share a path reaches, ASCII-lowercased.
fn share_host(r: &str) -> Option<String> {
    if !r.starts_with('/') {
        return None;
    }
    let mut names: Vec<&str> = Vec::new();
    for name in r.split('/') {
        match name {
            "" | "." => continue,
            ".." => {
                names.pop();
                continue;
            }
            _ => names.push(name),
        }
        let folded: Vec<String> = names.iter().map(|n| fold(n)).collect();
        if is_share(&folded) {
            return Some(name.to_ascii_lowercase());
        }
    }
    None
}

/// TS `Yt`: under `/Network` (its first name, lowercased, at any point).
pub(crate) fn under_network(r: &str) -> bool {
    if !r.starts_with('/') {
        return false;
    }
    let mut names: Vec<&str> = Vec::new();
    for name in r.split('/') {
        match name {
            "" | "." => continue,
            ".." => {
                names.pop();
                continue;
            }
            _ => names.push(name),
        }
        if names.len() == 1 && names[0].to_lowercase() == "network" {
            return true;
        }
    }
    false
}

/// TS `vn`: the `/net` folder itself.
pub(crate) fn net_folder(r: &str) -> bool {
    r.starts_with('/')
        && matches!(resolved(r.split('/'))[..], [only] if only.to_lowercase() == "net")
}

/// TS `Ne`: under macOS's `/.vol`, `/.file`, `/.nofollow` or `/.resolve`.
pub(crate) fn macos_alias(r: &str) -> bool {
    if !r.starts_with('/') {
        return false;
    }
    let mut names: Vec<&str> = Vec::new();
    for name in r.split('/') {
        match name {
            "" | "." => continue,
            ".." => {
                names.pop();
                continue;
            }
            _ => names.push(name),
        }
        if names.len() == 1
            && [".vol", ".file", ".nofollow", ".resolve"]
                .iter()
                .any(|a| a.eq_ignore_ascii_case(name))
        {
            return true;
        }
    }
    false
}

/// TS `wt`: a name of dots, then dots or spaces (`.`, `..`, `. .`).
pub(crate) fn dotted(r: &str) -> bool {
    r.split(is_sep)
        .any(|n| n.starts_with('.') && n.chars().all(|c| c == '.' || c == ' '))
}

/// TS `nf` off Windows (`literalLinkText: "opaque"`): link text with U+FFFD,
/// or with a `..` name past the leading `./` and `../` of relative text.
fn opaque(text: &str) -> bool {
    if text.contains('\u{fffd}') {
        return true;
    }
    let mut rest = text;
    if !text.starts_with('/') {
        // `/^(?:\.\.?(?:\/+|$))+/`
        loop {
            let after = rest
                .strip_prefix("..")
                .filter(|r| r.is_empty() || r.starts_with('/'))
                .or_else(|| {
                    rest.strip_prefix('.')
                        .filter(|r| r.is_empty() || r.starts_with('/'))
                });
            match after {
                Some(after) if !rest.is_empty() => rest = after.trim_start_matches('/'),
                _ => break,
            }
        }
    }
    rest.split(is_sep).any(|n| n == "..")
}

/// TS `sa`: `r` is `base` or below it.
fn within(r: &str, base: &str) -> bool {
    let trim = |s: &str| {
        if s.len() > 1 {
            s.trim_end_matches('/').to_string()
        } else {
            s.to_string()
        }
    };
    let (r, base) = (trim(r), trim(base));
    r == base
        || r.starts_with(&if base == "/" {
            base.clone()
        } else {
            format!("{base}/")
        })
}

/// TS `Mu` (no anchors): the path a text that lands on a share names.
fn share_landing(r: &str) -> Option<String> {
    let root = share_root(r)?;
    let joined = join(&[r]);
    if share_root(&joined).is_some() && share_host(&joined) == share_host(&root) {
        return Some(joined);
    }
    Some(collapse(r, &[]))
}

/// TS `ss` (no callback): `r` with `rest` joined, or cut at a dotted name.
fn collapse(r: &str, rest: &[String]) -> String {
    let dots = dotted(r);
    if rest.is_empty() || dots || rest.iter().any(|n| n == "." || n == "..") {
        return if dots { cut(r) } else { r.to_string() };
    }
    let mut all = vec![r];
    all.extend(rest.iter().map(String::as_str));
    join(&all)
}

/// TS `Fu` off Windows (`ef`): the share root of the path, or the path up to
/// its first `.` or `..` name (`ra`).
fn cut(r: &str) -> String {
    if r.starts_with("\\\\") {
        return before_dots(r);
    }
    let one = format!("/{}", r.trim_start_matches('/'));
    let one = if r.starts_with('/') {
        one
    } else {
        r.to_string()
    };
    share_root(&one).unwrap_or_else(|| before_dots(r))
}

/// TS `ra`.
fn before_dots(r: &str) -> String {
    let mut out = String::new();
    let mut rest = r;
    while !rest.is_empty() {
        let split = rest.find(is_sep).unwrap_or(rest.len());
        let (name, tail) = rest.split_at(split);
        if name == "." || name == ".." {
            break;
        }
        out.push_str(name);
        let seps = tail.len() - tail.trim_start_matches(is_sep).len();
        out.push_str(&tail[..seps]);
        rest = &tail[seps..];
    }
    let trimmed = out.trim_end_matches(is_sep);
    let kept = if trimmed.is_empty() {
        out.as_str()
    } else {
        trimmed
    };
    if kept.is_empty() {
        r.to_string()
    } else {
        kept.to_string()
    }
}

/// Node `path.posix.normalize`.
pub(crate) fn normalize(path: &str) -> String {
    if path.is_empty() {
        return ".".into();
    }
    let absolute = path.starts_with('/');
    let trailing = path.ends_with('/');
    let mut out: Vec<&str> = Vec::new();
    for name in path.split('/') {
        match name {
            "" | "." => {}
            ".." if out.last().is_some_and(|l| *l != "..") => {
                out.pop();
            }
            ".." if absolute => {}
            _ => out.push(name),
        }
    }
    let mut s = out.join("/");
    if s.is_empty() {
        return match (absolute, trailing) {
            (true, _) => "/".into(),
            (false, true) => "./".into(),
            (false, false) => ".".into(),
        };
    }
    if trailing {
        s.push('/');
    }
    if absolute {
        format!("/{s}")
    } else {
        s
    }
}

/// Node `path.posix.join`.
pub(crate) fn join(parts: &[&str]) -> String {
    let parts: Vec<&str> = parts.iter().copied().filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return ".".into();
    }
    normalize(&parts.join("/"))
}

/// Node `path.posix.resolve` of one path.
pub(crate) fn resolve(path: &str) -> String {
    let whole = if path.starts_with('/') {
        path.to_string()
    } else {
        let cwd = std::env::current_dir().unwrap_or_default();
        format!("{}/{path}", cwd.to_string_lossy())
    };
    let s = normalize(&whole);
    match s.strip_suffix('/') {
        Some(head) if !head.is_empty() => head.to_string(),
        _ => s,
    }
}

/// Node `path.posix.dirname` of an absolute path.
fn dirname(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(0) | None => "/",
        Some(i) => &trimmed[..i],
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn net(at: &str) -> Option<Junction> {
        Some(Junction::Network(at.into()))
    }

    #[test]
    fn network_paths_are_told_by_spelling_and_by_links() {
        // Expected values: TS `fn(…, ih)` and `wu` (bundle 0.3.352) run in
        // node on the same paths and links, on darwin and on linux.
        use std::os::unix::fs::symlink;
        let root = std::env::temp_dir().join(format!("sei-wu-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("d")).unwrap();
        let root = std::fs::canonicalize(root).unwrap();
        let r = root.to_str().unwrap();
        std::fs::write(root.join("d/f"), "{}").unwrap();
        let up = format!("../{}/d/f", root.file_name().unwrap().to_str().unwrap());
        let links = [
            ("net", "/net/host/share/x"),
            ("unc", "//server/share/x"),
            ("ntobj", "/??/C:/x"),
            ("ntobj2", "/a/../??/x"),
            ("wsl", "//wsl$/Ubuntu/etc"),
            ("servers", "/Network/Servers/h/x"),
            ("dottednet", "/net/host/./x"),
            ("spacedot", "/net/. /x"),
            ("netbare", "/net"),
            (
                "netup",
                "../../../../../../../../../../../../../../../../net",
            ),
            ("climb", "d/../d/f"),
            ("back", "a\\..\\b"),
            ("rel", "d/f"),
            ("up", up.as_str()),
            ("vol", "/.vol/1/2"),
            ("loopa", "loopb"),
            ("loopb", "loopa"),
            ("fffd", "d/\u{fffd}"),
        ];
        for (name, text) in links {
            symlink(text, root.join(name)).unwrap();
        }
        for i in 0..70 {
            symlink(format!("c{}", i + 1), root.join(format!("c{i}"))).unwrap();
        }
        std::fs::write(root.join("c70"), "{}").unwrap();
        let long = "x".repeat(300);
        let cases: Vec<(String, Option<Junction>, Place)> = vec![
            (
                "net".into(),
                net("/net/host/share/x"),
                Place::Network("/net/host/share/x".into()),
            ),
            (
                "unc".into(),
                net("//server/share/x"),
                Place::Network("//server/share/x".into()),
            ),
            (
                "unc/more".into(),
                net("/server/share/x/more"),
                Place::Network("/server/share/x/more".into()),
            ),
            (
                "ntobj".into(),
                net("/??/C:/x"),
                Place::Network("/??/C:/x".into()),
            ),
            (
                "ntobj2".into(),
                Some(Junction::Unverified),
                Place::Unverified,
            ),
            ("wsl".into(), None, Place::Gone),
            (
                "servers".into(),
                net("/Network/Servers/h/x"),
                Place::Network("/Network/Servers/h/x".into()),
            ),
            (
                "dottednet".into(),
                net("/net/host"),
                Place::Network("/net/host".into()),
            ),
            (
                "spacedot".into(),
                net("/net/. "),
                Place::Network("/net/. ".into()),
            ),
            (
                "netbare/host/share".into(),
                net("/net/host/share"),
                Place::Network("/net/host/share".into()),
            ),
            (
                "netup/host/share".into(),
                net("/net/host/share"),
                Place::Network("/net/host/share".into()),
            ),
            (
                "climb".into(),
                Some(Junction::Unverified),
                Place::Unverified,
            ),
            ("back".into(), Some(Junction::Unverified), Place::Unverified),
            ("rel".into(), None, Place::Real),
            ("up".into(), None, Place::Real),
            ("vol".into(), Some(Junction::Unverified), Place::Unverified),
            ("loopa".into(), None, Place::Unverified),
            ("fffd".into(), Some(Junction::Unverified), Place::Unverified),
            ("c0".into(), Some(Junction::Unverified), Place::Unverified),
            ("c10".into(), None, Place::Unverified),
            ("d/f".into(), None, Place::Real),
            ("missing".into(), None, Place::Gone),
            ("d/f/x".into(), None, Place::Gone),
            (long, None, Place::Unverified),
            ("/net/h/s".into(), None, Place::Network("/net/h/s".into())),
            ("//srv/s".into(), None, Place::Network("//srv/s".into())),
            (
                "/x/../net/h".into(),
                None,
                Place::Network("/x/../net/h".into()),
            ),
            (
                "/n\u{200c}et/h/x".into(),
                None,
                Place::Network("/n\u{200c}et/h/x".into()),
            ),
            ("/Ne\u{200c}twork/x".into(), None, Place::Gone),
            (
                "/networ\u{212a}".into(),
                net("/networ\u{212a}"),
                Place::Network("/networ\u{212a}".into()),
            ),
            (
                "/a/../??/b".into(),
                None,
                Place::Network("/a/../??/b".into()),
            ),
            ("//wsl$/u/x".into(), None, Place::Gone),
            (
                "//wsl$/../x".into(),
                None,
                Place::Network("//wsl$/../x".into()),
            ),
            (
                "/.file/1".into(),
                Some(Junction::Unverified),
                Place::Network("/.file/1".into()),
            ),
        ];
        for (name, walk, verdict) in cases {
            let path = if name.starts_with('/') {
                name.clone()
            } else {
                format!("{r}/{name}")
            };
            assert_eq!(
                (junction(&path, true), place(&path)),
                (walk, verdict),
                "{name}"
            );
        }
        // SAFETY: neither call takes arguments or can fail.
        if unsafe { libc::geteuid() } != 0 {
            use std::os::unix::fs::PermissionsExt;
            std::fs::create_dir(root.join("closed")).unwrap();
            std::fs::set_permissions(root.join("closed"), std::fs::Permissions::from_mode(0o000))
                .unwrap();
            let inside = format!("{r}/closed/f");
            assert_eq!(
                (junction(&inside, true), place(&inside)),
                (Some(Junction::Unverified), Place::Unverified)
            );
            std::fs::set_permissions(root.join("closed"), std::fs::Permissions::from_mode(0o700))
                .unwrap();
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
