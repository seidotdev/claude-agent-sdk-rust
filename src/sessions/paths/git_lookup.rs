//! TS `az` (sdk.mjs 0.3.352): how `F_("git")` finds git on Windows. It
//! walks the current folder, then each absolute `PATH` folder that is no
//! network or device path, trying `git` with each `PATHEXT` extension that
//! is one of `.com`, `.exe`, `.bat` and `.cmd`. A folder whose walk meets a
//! network path, cannot be read or takes over 5 s is skipped, and a match
//! is refused when it lies in the current folder, behind a link out of its
//! folder, under a `node_modules` or virtual-env folder of the folder the
//! SDK started in, or in a network folder. Answers are kept per process
//! (TS `ez`) and checked again on each call.
//!
//! The file system calls go through [`WinFs`] so a test can play node's.
//! All rules test ASCII characters only, so byte offsets stand in for
//! node's UTF-16 offsets.

use crate::alpha::netpath::win32::{dirname, is_absolute, join, relative, resolve, root};
use crate::alpha::netpath::{
    dotted, is_sep, macos_alias, net_folder, nt_device, share_root, special, unc, under_network,
    wsl_share,
};
use std::collections::{HashMap, HashSet};

/// TS `M_`: a probe slower than this marks its folder unreachable.
const STALL_MS: f64 = 5000.0;
/// TS `tz`: how long an earlier failure to read a folder still stands.
const FRESH_MS: f64 = 600_000.0;
/// TS `lhe`: failures quicker than this do not count toward [`STALL_MS`].
const SLOW_MS: f64 = 250.0;
/// TS `phe`.
const VETTED_MAX: usize = 512;
/// TS `j0`.
const MAX_LINKS: usize = 40;
/// TS `N_`.
const EXTS: [&str; 4] = [".com", ".exe", ".bat", ".cmd"];
/// TS `RT`: errors that settle a folder as unreadable.
const SETTLED: [&str; 6] = [
    "EACCES",
    "EPERM",
    "ENOTDIR",
    "ELOOP",
    "ENAMETOOLONG",
    "EINVAL",
];
/// TS `nF`: errors TS's `Lu` tries again (4 tries, 50 ms apart).
const RETRIED: [&str; 3] = ["EPERM", "EBUSY", "EACCES"];
/// TS `Ple`.
const ENV_DIRS: [&str; 10] = [
    "node_modules",
    ".venv",
    "venv",
    "env",
    ".env",
    "virtualenv",
    ".tox",
    ".nox",
    ".direnv",
    "__pypackages__",
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Kind {
    File,
    Dir,
    Link,
}

/// What node's `lstatSync` / `statSync` (`bigint`) gives. libuv reports
/// nothing else on Windows (but for the `NUL` device, which a `\\?\` path
/// never names).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Stat {
    pub(crate) kind: Kind,
    pub(crate) dev: u64,
    pub(crate) ino: u64,
}

/// Node's file system calls as libuv makes them on Windows, failing with
/// node's error code (`ENOENT` included).
pub(crate) trait WinFs {
    fn lstat(&mut self, path: &str) -> Result<Stat, String>;
    fn stat(&mut self, path: &str) -> Result<Stat, String>;
    fn readlink(&mut self, path: &str) -> Result<String, String>;
    /// `realpathSync.native`.
    fn realpath(&mut self, path: &str) -> Result<String, String>;
    /// `process.hrtime.bigint()`, in nanoseconds.
    fn now(&mut self) -> u128;
    /// TS `Atomics.wait` for `ms` milliseconds.
    fn wait(&mut self, ms: u64);
}

/// `process.env["=X:"]` for drive `X:`.
pub(crate) type DriveCwd = Box<dyn Fn(&str) -> Option<String>>;

/// What the lookup reads from the process.
pub(crate) struct Env {
    /// TS `Bs("PATH")`: trimmed, `None` when empty.
    pub(crate) path: Option<String>,
    /// TS `Bs("PATHEXT")`.
    pub(crate) pathext: Option<String>,
    /// `process.cwd()`, `None` when it throws.
    pub(crate) cwd: Option<String>,
    /// `os.homedir()`.
    pub(crate) home: String,
    /// `LOCALAPPDATA`, trimmed.
    pub(crate) local: String,
    /// TS `vu`: the current folder when the SDK started.
    pub(crate) launch: Option<String>,
    /// `process.env["=X:"]`, the current folder of drive `X:`.
    pub(crate) drive_cwd: DriveCwd,
}

#[derive(Clone, Copy, PartialEq)]
enum Skip {
    Denied,
    Unreachable,
}

#[derive(Clone, Copy)]
struct Failed {
    last_at: u128,
    spent: f64,
    stands: bool,
}

#[derive(Clone)]
struct Link {
    path: String,
    dev: u64,
    ino: u64,
}

/// TS `AT`, the per-process answers (TS's write-only `namesMaybeMissed`
/// left out).
#[derive(Default)]
struct Names {
    resolved: HashMap<String, Option<String>>,
    env_key: Option<String>,
    cwd_key: Option<String>,
    skipped: HashMap<String, Skip>,
    failed: HashMap<String, Failed>,
    vetted: HashMap<String, Vec<Link>>,
}

/// TS `ez`'s state and TS `FR` (the real spellings of the app alias folders).
#[derive(Default)]
pub(crate) struct Lookup {
    names: Names,
    aliases: Option<(String, Vec<String>)>,
}

struct Cx<'a> {
    fs: &'a mut dyn WinFs,
    env: &'a Env,
    cwd: &'a str,
    aliases: &'a mut Option<(String, Vec<String>)>,
}

/// TS `sz`'s answer.
enum Verdict {
    Pass { plain: bool },
    Stalled { missing: bool, settled: bool },
    Refused,
    Unreadable,
    Unsure,
}

/// The `report` TS `Pu` fills.
#[derive(Default)]
struct Report {
    chain: Option<Vec<Link>>,
    met_link: bool,
    ended_missing: bool,
    unclassifiable: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Lexical,
    Canonical,
}

const NAME: &str = "git";

impl Lookup {
    /// TS `az("git")`.
    pub(crate) fn git(&mut self, fs: &mut dyn WinFs, env: &Env) -> Option<String> {
        let Lookup { names: n, aliases } = self;
        let s = env.cwd.as_deref()?;
        let cx = &mut Cx {
            fs,
            env,
            cwd: s,
            aliases,
        };
        // TS `iz`.
        let env_key = format!(
            "{}\0{}",
            env.path.as_deref().unwrap_or(""),
            env.pathext.as_deref().unwrap_or("")
        );
        if n.env_key.as_deref() != Some(&env_key) {
            n.env_key = Some(env_key);
            n.resolved.clear();
            n.skipped.clear();
            n.failed.clear();
        }
        if n.cwd_key.as_deref() != Some(s) {
            n.cwd_key = Some(s.to_string());
            n.resolved.clear();
        }
        match n.resolved.get(NAME).cloned() {
            None => {}
            Some(None) => return None,
            Some(Some(i)) => {
                let a = dirname(&i).to_string();
                let l = if n.skipped.get(&a) == Some(&Skip::Denied) {
                    Verdict::Refused
                } else {
                    vet(
                        cx,
                        &a,
                        &mut n.vetted,
                        &mut HashSet::new(),
                        &mut HashMap::new(),
                    )
                };
                match l {
                    Verdict::Stalled { missing, settled } => {
                        n.skipped.insert(a, Skip::Unreachable);
                        if missing {
                            return Some(i);
                        }
                        if settled {
                            n.resolved.remove(NAME);
                        }
                    }
                    Verdict::Pass { plain } => {
                        let u = match lstat_opt(cx, &i) {
                            Ok(u) => u,
                            Err(code) => {
                                let denied = (code == "EACCES" || code == "EPERM")
                                    && !in_app_aliases(cx, &a);
                                if code != "ENOENT" && code != "ENOTDIR" && !denied {
                                    return Some(i);
                                }
                                None
                            }
                        };
                        if plain {
                            n.failed.remove(&a);
                            if n.skipped.get(&a) == Some(&Skip::Unreachable) {
                                n.skipped.remove(&a);
                            }
                        }
                        if let Some(u) = u {
                            if matches!(u.kind, Kind::File | Kind::Link)
                                && !unsafe_at(cx, &i, s, Some(u))
                            {
                                return Some(i);
                            }
                        }
                        n.resolved.remove(NAME);
                    }
                    Verdict::Refused | Verdict::Unreadable | Verdict::Unsure => {
                        n.resolved.remove(NAME);
                    }
                }
            }
        }
        search(cx, n, s)
    }
}

/// TS `uz` (`searchCwdFirst`); `p` and `g` are TS's "may have missed" and
/// "do not keep the answer" flags (TS's `f` only feeds `namesMaybeMissed`).
fn search(cx: &mut Cx, n: &mut Names, cwd: &str) -> Option<String> {
    let folders: Vec<String> = std::iter::once(cwd.to_string())
        .chain(path_dirs(cx, cx.env.path.as_deref().unwrap_or("")))
        .collect();
    // TS: `PATHEXT`'s entries, in order and once, that are in `EXTS`.
    let exts: Vec<&str> = match &cx.env.pathext {
        None => EXTS.to_vec(),
        Some(list) => {
            let mut exts = Vec::new();
            for ext in list.split(';').map(|e| js_trim(e).to_lowercase()) {
                if let Some(&known) = EXTS.iter().find(|&&e| e == ext) {
                    if !exts.contains(&known) {
                        exts.push(known);
                    }
                }
            }
            exts
        }
    };
    let candidates: Vec<String> = exts.iter().map(|e| format!("{NAME}{e}")).collect();
    let mut p = false;
    let mut g = false;
    let mut checked = HashSet::new();
    for h in &folders {
        if let Some(skip) = n.skipped.get(h) {
            if *skip == Skip::Unreachable {
                (p, g) = (true, true);
            }
            continue;
        }
        let plain = match vet(cx, h, &mut n.vetted, &mut checked, &mut n.failed) {
            Verdict::Pass { plain } => plain,
            Verdict::Stalled { .. } => {
                n.skipped.insert(h.clone(), Skip::Unreachable);
                (p, g) = (true, true);
                continue;
            }
            Verdict::Refused => {
                n.skipped.insert(h.clone(), Skip::Denied);
                continue;
            }
            Verdict::Unreadable => continue,
            Verdict::Unsure => {
                (p, g) = (true, true);
                continue;
            }
        };
        let b = cx.fs.now();
        if !plain {
            // `statSync(h, { throwIfNoEntry: false })`.
            let (dir, error) = match cx.fs.stat(h) {
                Ok(st) => (st.kind == Kind::Dir, None),
                Err(code) if code == "ENOENT" || code == "ENOTDIR" => (false, None),
                Err(code) => (false, Some(code)),
            };
            if !dir {
                if since(cx, b) > STALL_MS {
                    n.skipped.insert(h.clone(), Skip::Unreachable);
                    (p, g) = (true, true);
                } else if let Some(code) = error {
                    if SETTLED.contains(&code.as_str()) {
                        if matches!(
                            unreadable(cx, h, &mut n.failed, b, false),
                            Verdict::Stalled { .. }
                        ) {
                            n.skipped.insert(h.clone(), Skip::Unreachable);
                            (p, g) = (true, true);
                        }
                    } else {
                        (p, g) = (true, true);
                    }
                }
                continue;
            }
            n.failed.remove(h);
        }
        let lower = h.to_lowercase();
        let parts: Vec<&str> = lower.split(is_sep).filter(|p| !p.is_empty()).collect();
        let app_aliases = parts.last() == Some(&"windowsapps")
            && parts.len() >= 2
            && parts[parts.len() - 2] == "microsoft";
        for a in &candidates {
            let w = join(h, a);
            let start = cx.fs.now();
            let (k, allowed) = match lstat_opt(cx, &w) {
                Ok(k) => (k, false),
                Err(code) => {
                    let allowed = (code == "EACCES" || code == "EPERM") && app_aliases;
                    if !allowed {
                        (p, g) = (true, true);
                    }
                    (None, allowed)
                }
            };
            if !allowed && k.is_none() {
                if since(cx, start) > STALL_MS {
                    n.skipped.insert(h.clone(), Skip::Unreachable);
                    (p, g) = (true, true);
                    break;
                }
                continue;
            }
            if !allowed && !k.is_some_and(|k| matches!(k.kind, Kind::File | Kind::Link)) {
                continue;
            }
            if unsafe_at(cx, &w, cwd, k) {
                p = true;
                continue;
            }
            if !g {
                n.resolved.insert(NAME.into(), Some(w.clone()));
            }
            return Some(w);
        }
    }
    if !p {
        n.resolved.insert(NAME.into(), None);
    }
    None
}

/// TS `che`: the absolute `PATH` folders (quotes dropped) that are no
/// network or device paths, resolved.
fn path_dirs(cx: &Cx, path: &str) -> Vec<String> {
    path.split(';')
        .filter_map(|entry| {
            let t = js_trim(&entry.replace('"', "")).to_string();
            let b = t.as_bytes();
            let rooted = (b.len() >= 3
                && b[0].is_ascii_alphabetic()
                && b[1] == b':'
                && is_sep(b[2] as char))
                || (b.len() >= 2 && is_sep(b[0] as char) && is_sep(b[1] as char));
            if !is_absolute(&t) || !rooted || special(&t) {
                return None;
            }
            let full = res(cx, &t);
            (!special(&full)).then_some(full)
        })
        .collect()
}

/// TS `sz`: whether folder `e` can be trusted, and whether its walk was
/// plain folders only.
fn vet(
    cx: &mut Cx,
    e: &str,
    vetted: &mut HashMap<String, Vec<Link>>,
    checked: &mut HashSet<String>,
    failed: &mut HashMap<String, Failed>,
) -> Verdict {
    let o = cx.fs.now();
    if still_vetted(cx, e, vetted, checked) {
        failed.remove(e);
        return Verdict::Pass { plain: true };
    }
    let a = failed
        .get(e)
        .is_some_and(|i| i.stands && since(cx, i.last_at) <= FRESH_MS);
    let mut l = Report::default();
    let wsl = local_wsl(e);
    if walk_stops(cx, e, wsl, true, &mut l, a) {
        let Some(code) = l.unclassifiable else {
            return Verdict::Refused;
        };
        let settled = SETTLED.contains(&code.as_str());
        if since(cx, o) > STALL_MS {
            return Verdict::Stalled {
                missing: false,
                settled,
            };
        }
        if settled {
            return unreadable(
                cx,
                e,
                failed,
                o,
                !a && (code == "EACCES" || code == "EPERM"),
            );
        }
        return Verdict::Unsure;
    }
    if l.ended_missing && since(cx, o) > STALL_MS {
        return Verdict::Stalled {
            missing: true,
            settled: false,
        };
    }
    let plain = l
        .chain
        .as_ref()
        .and_then(|c| c.last())
        .is_some_and(|last| last.path == e);
    if plain {
        failed.remove(e);
    }
    // TS `ghe`.
    if let Some(chain) = l.chain.filter(|c| {
        !l.met_link && c.last().is_some_and(|last| last.path == e) && c.iter().all(|r| r.ino != 0)
    }) {
        if vetted.len() >= VETTED_MAX {
            vetted.clear();
        }
        checked.extend(chain.iter().map(|f| f.path.clone()));
        vetted.insert(e.to_string(), chain);
    }
    Verdict::Pass { plain }
}

/// TS `oz`: count a failure to read folder `e` that began at `start`.
fn unreadable(
    cx: &mut Cx,
    e: &str,
    failed: &mut HashMap<String, Failed>,
    start: u128,
    stands: bool,
) -> Verdict {
    let o = cx.fs.now();
    let s = failed.get(e).copied();
    let i = ms(start, o);
    let spent = s.map_or(0.0, |s| s.spent) + if i > SLOW_MS { i } else { 0.0 };
    let stands = stands || s.is_some_and(|s| s.stands && ms(s.last_at, o) <= FRESH_MS);
    failed.insert(
        e.to_string(),
        Failed {
            last_at: o,
            spent,
            stands,
        },
    );
    if spent > STALL_MS {
        Verdict::Stalled {
            missing: false,
            settled: true,
        }
    } else {
        Verdict::Unreadable
    }
}

/// TS `fhe`: each folder of `e`'s last plain walk is still the same folder.
fn still_vetted(
    cx: &mut Cx,
    e: &str,
    vetted: &mut HashMap<String, Vec<Link>>,
    checked: &mut HashSet<String>,
) -> bool {
    let Some(chain) = vetted.get(e).cloned() else {
        return false;
    };
    for link in chain {
        if checked.contains(&link.path) {
            continue;
        }
        let same = cx
            .fs
            .lstat(&link.path)
            .is_ok_and(|s| s.kind == Kind::Dir && s.dev == link.dev && s.ino == link.ino);
        if !same {
            vetted.remove(e);
            return false;
        }
        checked.insert(link.path);
    }
    true
}

/// TS `Fh`.
fn walk_stops(
    cx: &mut Cx,
    e: &str,
    wsl: bool,
    eisdir: bool,
    report: &mut Report,
    single: bool,
) -> bool {
    walk_from_root(cx, e, wsl, eisdir, report, single)
        || (dotted(e) && walk_from_root(cx, &res(cx, e), wsl, eisdir, report, single))
}

/// TS `K0`.
fn walk_from_root(
    cx: &mut Cx,
    e: &str,
    wsl: bool,
    eisdir: bool,
    report: &mut Report,
    single: bool,
) -> bool {
    let s = strip_verbatim(e);
    if !is_absolute(s) {
        return true;
    }
    report.chain = Some(Vec::new());
    report.met_link = false;
    report.ended_missing = false;
    let start = root(s);
    walk(
        cx,
        start,
        &split(&s[start.len()..]),
        0,
        wsl,
        false,
        start,
        eisdir,
        report,
        single,
    )
}

/// TS `Pu`: walk `names` from folder `e`, following links; `true` when it
/// meets a network or device path, cannot classify a name, or follows over
/// [`MAX_LINKS`] links. Paths under `trusted_root` are not checked when
/// `trusted`.
#[allow(clippy::too_many_arguments)]
fn walk(
    cx: &mut Cx,
    e: &str,
    names: &[String],
    depth: usize,
    wsl: bool,
    trusted: bool,
    trusted_root: &str,
    eisdir: bool,
    report: &mut Report,
    single: bool,
) -> bool {
    let f = if trusted_root.ends_with('\\') {
        trusted_root.to_string()
    } else {
        format!("{trusted_root}\\")
    };
    let g = |s: &str| trusted && (s == trusted_root || s.starts_with(&f));
    let mut m = e.to_string();
    if !g(&m) && stops_at(&m, wsl) {
        return true;
    }
    let mut on_drive: Option<bool> = None;
    for (at, name) in names.iter().enumerate() {
        if name == "." {
            continue;
        }
        if name == ".." {
            m = dirname(&m).to_string();
            continue;
        }
        let step = join(&m, name);
        if !g(&step) && stops_at(&step, wsl) {
            return true;
        }
        let b = match retry(cx, single, |fs| fs.lstat(&step)) {
            Ok(b) => b,
            Err(code) => {
                if code != "ENOENT" && code != "ENOTDIR" {
                    report.unclassifiable = Some(code);
                    return true;
                }
                report.ended_missing = true;
                let mut k = step;
                for p in &names[at + 1..] {
                    k = match p.as_str() {
                        ".." => dirname(&k).to_string(),
                        "." => k,
                        _ => join(&k, p),
                    };
                    if !g(&k) && stops_at(&k, wsl) {
                        return true;
                    }
                }
                return false;
            }
        };
        let target = match b.kind {
            Kind::Link => {
                report.met_link = true;
                if depth >= MAX_LINKS {
                    return true;
                }
                match retry(cx, single, |fs| fs.readlink(&step)) {
                    Ok(t) => t,
                    Err(code) => {
                        report.unclassifiable = Some(code);
                        return true;
                    }
                }
            }
            Kind::Dir => match retry(cx, single, |fs| fs.readlink(&step)) {
                // TS `Ble`: a folder libuv reads as a link is a junction.
                Ok(t) => {
                    report.met_link = true;
                    if depth >= MAX_LINKS {
                        return true;
                    }
                    t
                }
                Err(code) if code == "EINVAL" => {
                    push(report, &step, b);
                    m = step;
                    continue;
                }
                Err(code)
                    if eisdir
                        && code == "EISDIR"
                        && if local_wsl(&step) {
                            wsl
                        } else {
                            *on_drive.get_or_insert_with(|| drive_root(root(&step)))
                        } =>
                {
                    push(report, &step, b);
                    m = step;
                    continue;
                }
                Err(code) => {
                    report.unclassifiable = Some(code);
                    return true;
                }
            },
            Kind::File => {
                m = step;
                continue;
            }
        };
        let c = target;
        if !(trusted && is_absolute(&c) && !dotted(&c) && g(&c)) && stops_at(&c, wsl) {
            return true;
        }
        let rest = &names[at + 1..];
        if drive_relative(&c) {
            return true;
        }
        let with_rest = |head: &str| {
            let mut next = split(head);
            next.extend(rest.iter().cloned());
            next
        };
        if is_absolute(&c) {
            if trusted && !dotted(&c) && g(&c) {
                let next = with_rest(c.get(f.len()..).unwrap_or(""));
                return walk(
                    cx,
                    trusted_root,
                    &next,
                    depth + 1,
                    wsl,
                    true,
                    trusted_root,
                    eisdir,
                    report,
                    single,
                );
            }
            let w = root(&c);
            let k = if w.len() == 1 && w.starts_with(is_sep) {
                root(&m).to_string()
            } else {
                w.to_string()
            };
            let next = with_rest(&c[w.len()..]);
            return walk(
                cx,
                &k,
                &next,
                depth + 1,
                wsl,
                false,
                &k,
                eisdir,
                report,
                single,
            );
        }
        let next = with_rest(&c);
        let trusted_m = g(&m);
        return walk(
            cx,
            &m,
            &next,
            depth + 1,
            wsl,
            trusted_m,
            trusted_root,
            eisdir,
            report,
            single,
        );
    }
    false
}

fn push(report: &mut Report, path: &str, st: Stat) {
    if let Some(chain) = &mut report.chain {
        chain.push(Link {
            path: path.to_string(),
            dev: st.dev,
            ino: st.ino,
        });
    }
}

/// TS `oO`: candidate `e` is not safe to run from current folder `t`.
fn unsafe_at(cx: &mut Cx, e: &str, t: &str, st: Option<Stat>) -> bool {
    let full = res(cx, e);
    // TS `Dle`.
    let (n, r) = (dirname(&full).to_lowercase(), res(cx, t).to_lowercase());
    if shares(cx, &n, &r, Mode::Lexical) || in_env_dir(cx, &n, Some(&r), Mode::Lexical) {
        return true;
    }
    // TS `Ile`: a link out of its folder (not the app alias folders).
    if !in_app_aliases(cx, dirname(&full))
        && st.is_some_and(|s| s.kind == Kind::Link)
        && link_escapes(cx, &full)
    {
        return true;
    }
    let o = real(cx, dirname(&full)).map(|o| o.to_lowercase());
    if let Some(o) = &o {
        if special(o) && local_root(cx, root(&full)) {
            return true;
        }
    }
    let s = real(cx, t).map(|s| s.to_lowercase());
    match (o, s) {
        (o, None) => o.is_some_and(|o| in_env_dir(cx, &o, None, Mode::Canonical)),
        (None, Some(_)) => true,
        (Some(o), Some(s)) => {
            shares(cx, &o, &s, Mode::Canonical) || in_env_dir(cx, &o, Some(&s), Mode::Canonical)
        }
    }
}

/// TS `rF`: `e` is `t`, a virtual-env folder below it, or both lie in one
/// app alias folder.
fn shares(cx: &mut Cx, e: &str, t: &str, mode: Mode) -> bool {
    let (r, o) = (wsl_localhost(e), wsl_localhost(t));
    if r == o || below_env_dir(&r, &o) {
        return true;
    }
    // TS `Nle`.
    let dirs = if mode == Mode::Lexical {
        alias_dirs(cx, &mut |cx, n| res(cx, n).to_lowercase())
    } else {
        let key = format!("{}\0{}", cx.env.home, cx.env.local);
        match cx.aliases.as_ref().filter(|(k, _)| *k == key) {
            Some((_, dirs)) => dirs.clone(),
            None => {
                let mut all = true;
                let dirs = alias_dirs(cx, &mut |cx, l| {
                    if !drive_root(l) {
                        return res(cx, l).to_lowercase();
                    }
                    match real(cx, l) {
                        Some(u) => u.to_lowercase(),
                        None => {
                            all = false;
                            res(cx, l).to_lowercase()
                        }
                    }
                });
                if all {
                    *cx.aliases = Some((key, dirs.clone()));
                }
                dirs
            }
        }
    };
    // TS `HR`.
    let r_top = trim_sep(&o);
    dirs.iter().any(|d| {
        (d == r_top || d.starts_with(&format!("{r_top}\\")))
            && (r == *d || r.starts_with(&format!("{d}\\")))
    })
}

/// TS `jR`: `e` is in a virtual-env folder below the folder the SDK started
/// in, its main worktree, or `t`'s main worktree.
fn in_env_dir(cx: &mut Cx, e: &str, t: Option<&str>, mode: Mode) -> bool {
    if !has_env_dir(e) {
        return false;
    }
    let o = cx.env.launch.clone().and_then(|r| match mode {
        Mode::Lexical => Some(res(cx, &r)),
        Mode::Canonical => real(cx, &r),
    });
    let s = wsl_localhost(e);
    let i = o.map(|o| wsl_localhost(&o.to_lowercase()));
    let a = t.map(wsl_localhost);
    let main = |p: &Option<String>| {
        p.as_ref().and_then(|p| {
            p.find("\\.claude\\worktrees\\")
                .map(|at| p[..at].to_string())
        })
    };
    [i.clone(), main(&i), main(&a)]
        .into_iter()
        .flatten()
        .any(|l| s == l || below_env_dir(&s, &l))
}

/// TS `oF`.
fn below_env_dir(e: &str, t: &str) -> bool {
    e.starts_with(&format!("{}\\", trim_sep(t))) && has_env_dir(e)
}

/// TS `sF`.
fn has_env_dir(e: &str) -> bool {
    e.split('\\').any(|n| ENV_DIRS.contains(&n))
}

/// TS `Mi`: `\\wsl$\` spelled `\\wsl.localhost\`.
fn wsl_localhost(e: &str) -> String {
    let b = e.as_bytes();
    if b.len() >= 7
        && is_sep(b[0] as char)
        && is_sep(b[1] as char)
        && b[2..6].eq_ignore_ascii_case(b"wsl$")
        && is_sep(b[6] as char)
    {
        return format!("{}wsl.localhost{}", &e[..2], &e[6..]);
    }
    e.to_string()
}

/// TS `lF`: the app alias folders under the home and `LOCALAPPDATA`.
fn alias_dirs(cx: &mut Cx, f: &mut dyn FnMut(&mut Cx, &str) -> String) -> Vec<String> {
    let (home, local) = (cx.env.home.clone(), cx.env.local.clone());
    let mut out = Vec::new();
    if !home.is_empty() {
        out.push(format!(
            "{}\\appdata\\local\\microsoft\\windowsapps",
            trim_sep(&f(cx, &home))
        ));
    }
    if !local.is_empty() {
        let o = format!("{}\\microsoft\\windowsapps", trim_sep(&f(cx, &local)));
        if !out.contains(&o) {
            out.push(o);
        }
    }
    out
}

/// TS `sO`: `e` is an app alias folder.
fn in_app_aliases(cx: &mut Cx, e: &str) -> bool {
    let e = res(cx, e).to_lowercase();
    alias_dirs(cx, &mut |cx, n| res(cx, n).to_lowercase()).contains(&e)
}

/// TS `Fle`: link `e`'s text leaves its folder for a network path or
/// another folder.
fn link_escapes(cx: &mut Cx, e: &str) -> bool {
    let t = dirname(e).to_string();
    let text = match retry(cx, false, |fs| fs.readlink(e)) {
        Ok(text) => text,
        Err(code) => return code != "ENOENT" && code != "EINVAL",
    };
    if drive_relative(&text) {
        return true;
    }
    let b = text.as_bytes();
    let rooted = b.first().is_some_and(|&c| is_sep(c as char))
        && !b.get(1).is_some_and(|&c| is_sep(c as char));
    if rooted && dotted(&text) {
        return true;
    }
    let s = if rooted { join(root(&t), &text) } else { text };
    let mut none = Report::default();
    if is_absolute(&s) {
        let u = rel(cx, &t, &s);
        if !dotted(&s) && !u.is_empty() && !climbs_out(&u) && !is_absolute(&u) {
            return walk(
                cx,
                &t,
                &split(&u),
                1,
                false,
                true,
                &t,
                false,
                &mut none,
                false,
            );
        }
        return stops(&s) || walk_stops(cx, &s, false, false, &mut none, false);
    }
    if stops(&s) {
        return true;
    }
    let a = rel(cx, &t, dirname(e));
    let inside = !climbs_out(&a) && !is_absolute(&a);
    let mut names = if inside { split(&a) } else { Vec::new() };
    names.extend(split(&s));
    let start = if inside {
        t.clone()
    } else {
        dirname(e).to_string()
    };
    walk(
        cx, &start, &names, 1, false, true, &t, false, &mut none, false,
    )
}

/// TS `aO`: drive root `e` is really a local path.
fn local_root(cx: &mut Cx, e: &str) -> bool {
    real(cx, e).is_some_and(|t| !unc(&t))
}

/// TS `pl`: `realpathSync.native` (tried as TS `Lu` does), with `\\?\`
/// taken off (TS `$s`).
fn real(cx: &mut Cx, e: &str) -> Option<String> {
    let path = retry(cx, false, |fs| fs.realpath(e)).ok()?;
    if let Some(rest) = path.strip_prefix("\\\\?\\UNC\\") {
        return Some(format!("\\\\{rest}"));
    }
    if path.starts_with("\\\\?\\")
        && path.encode_utf16().count() >= 7
        && path.encode_utf16().nth(5) == Some(u16::from(b':'))
    {
        return Some(path[4..].to_string());
    }
    Some(path)
}

/// TS `Lu` (`$le`) or, `single`, TS `WR`.
fn retry<T>(
    cx: &mut Cx,
    single: bool,
    mut op: impl FnMut(&mut dyn WinFs) -> Result<T, String>,
) -> Result<T, String> {
    let mut tries = 0;
    loop {
        match op(cx.fs) {
            Err(code) if !single && tries < 3 && RETRIED.contains(&code.as_str()) => {
                cx.fs.wait(50);
                tries += 1;
            }
            other => return other,
        }
    }
}

/// `lstatSync(path, { throwIfNoEntry: false })`.
fn lstat_opt(cx: &mut Cx, path: &str) -> Result<Option<Stat>, String> {
    match cx.fs.lstat(path) {
        Ok(st) => Ok(Some(st)),
        Err(code) if code == "ENOENT" => Ok(None),
        Err(code) => Err(code),
    }
}

/// TS `dp`: a path the walk stops at.
fn stops_at(e: &str, wsl: bool) -> bool {
    stops(e) && !(wsl && local_wsl(e))
}

/// TS `GR`: a network, NT or device path (TS `Kle`, `Ole`, `Z0`).
fn stops(e: &str) -> bool {
    let t = strip_verbatim(e);
    unc(t)
        || share_root(t).is_some()
        || net_folder(t)
        || under_network(t)
        || macos_alias(t)
        || nt_device(t)
}

/// TS `mp` on Windows: a WSL share with no dotted name.
fn local_wsl(e: &str) -> bool {
    let t = strip_verbatim(e);
    wsl_share(t) && !dotted(t)
}

/// TS `Qo` on Windows: `\\?\X:\…` or `\??\X:\…` as `X:\…` when that reads the
/// same.
fn strip_verbatim(e: &str) -> &str {
    let b = e.as_bytes();
    let sep = |i: usize| b.get(i).is_some_and(|&c| is_sep(c as char));
    let prefixed = sep(0)
        && ((sep(1) && matches!(b.get(2), Some(b'?' | b'.')) && sep(3))
            || (b.get(1..3) == Some(b"??") && sep(3)));
    if !prefixed
        || !(b.get(4).is_some_and(u8::is_ascii_alphabetic) && b.get(5) == Some(&b':') && sep(6))
    {
        return e;
    }
    let (n, r) = (&e[4..], &e[6..]);
    if (e[..4].contains('\\') && r.contains('/')) || unclear(r) {
        e
    } else {
        n
    }
}

/// TS `jle`: a dotted name, a name ending in `.`, ` ` or `:`, or a device
/// name (TS `vh`) before any `:`.
fn unclear(e: &str) -> bool {
    let b = e.as_bytes();
    dotted(e)
        || b.iter().enumerate().any(|(i, c)| {
            matches!(c, b'.' | b' ' | b':') && b.get(i + 1).is_none_or(|&n| is_sep(n as char))
        })
        || e.split(is_sep)
            .any(|t| device(t) || device(&t[..t.find(':').unwrap_or(0)]))
}

/// TS `vh`: a device name before any `.`, trailing spaces dropped.
fn device(e: &str) -> bool {
    let head = e[..e.find('.').unwrap_or(e.len())].trim_end_matches(' ');
    let lower = head.to_ascii_lowercase();
    if ["con", "prn", "aux", "nul"].contains(&lower.as_str()) {
        return true;
    }
    let mut chars = lower.chars();
    let prefix: String = chars.by_ref().take(3).collect();
    (prefix == "com" || prefix == "lpt")
        && chars
            .next()
            .is_some_and(|c| c.is_ascii_digit() || matches!(c, '¹' | '²' | '³'))
        && chars.next().is_none()
}

/// TS `dF` on Windows: a drive-relative path like `C:x`.
fn drive_relative(e: &str) -> bool {
    let b = e.as_bytes();
    b.len() >= 2
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && !b.get(2).is_some_and(|&c| is_sep(c as char))
}

/// TS `uF` (`Mle`) on Windows: `X:\` not followed by another separator.
fn drive_root(e: &str) -> bool {
    let b = e.as_bytes();
    b.len() >= 3
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && is_sep(b[2] as char)
        && !b.get(3).is_some_and(|&c| is_sep(c as char))
}

/// TS `G0`.
fn climbs_out(e: &str) -> bool {
    e == ".." || (e.starts_with("..") && e[2..].starts_with(is_sep))
}

/// TS `Mh`.
fn trim_sep(e: &str) -> &str {
    e.strip_suffix('\\').unwrap_or(e)
}

/// TS `Li` on Windows.
fn split(e: &str) -> Vec<String> {
    e.split(is_sep)
        .filter(|n| !n.is_empty())
        .map(String::from)
        .collect()
}

/// `path.resolve` in the lookup's current folder.
fn res(cx: &Cx, e: &str) -> String {
    resolve(e, cx.cwd, &*cx.env.drive_cwd)
}

fn rel(cx: &Cx, from: &str, to: &str) -> String {
    relative(from, to, cx.cwd, &*cx.env.drive_cwd)
}

/// TS `U_`.
fn since(cx: &mut Cx, start: u128) -> f64 {
    let now = cx.fs.now();
    ms(start, now)
}

/// TS `CT`.
fn ms(from: u128, to: u128) -> f64 {
    to.saturating_sub(from) as f64 / 1e6
}

/// JS `String.prototype.trim`.
fn js_trim(s: &str) -> &str {
    s.trim_matches(super::js_space)
}

/// TS `F_("git")` on Windows: TS `az` over this process and its file system.
#[cfg(windows)]
pub(crate) fn find() -> Option<String> {
    use std::sync::{Mutex, OnceLock};
    static LOOKUP: OnceLock<Mutex<Lookup>> = OnceLock::new();
    static LAUNCH: OnceLock<Option<String>> = OnceLock::new();
    let cwd = real::cwd();
    // TS reads `vu` when sdk.mjs loads; the first lookup is the nearest point here.
    let launch = LAUNCH.get_or_init(|| cwd.clone()).clone();
    let var = |name: &str| std::env::var_os(name).map(|v| v.to_string_lossy().into_owned());
    let trimmed = |name: &str| {
        var(name)
            .map(|v| js_trim(&v).to_string())
            .filter(|v| !v.is_empty())
    };
    let env = Env {
        path: trimmed("PATH"),
        pathext: trimmed("PATHEXT"),
        home: var("USERPROFILE")
            .or_else(|| std::env::home_dir().map(|h| h.to_string_lossy().into_owned()))
            .unwrap_or_default(),
        local: var("LOCALAPPDATA")
            .map(|v| js_trim(&v).to_string())
            .unwrap_or_default(),
        launch,
        drive_cwd: Box::new(move |drive| var(&format!("={drive}"))),
        cwd,
    };
    let mut fs = real::Fs {
        cwd: env.cwd.clone().unwrap_or_default(),
    };
    LOOKUP
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .git(&mut fs, &env)
}

/// libuv 1.52.1's `lstat`, `stat`, `readlink` and `realpath` on Windows as
/// node calls them (paths made `\\?\` paths first, as node's
/// `toNamespacedPath` does). Left out: `fs__stat_path`, a fast path
/// (`GetFileInformationByName`) that gives the same kind, volume and file id
/// as the handle path and the denied-open fallback below; and the `NUL`
/// device answer (`fs__stat_assign_statbuf_null`), which needs the device
/// itself opened, and the lookup only probes names under a drive root or a
/// WSL share, as `\\?\` paths where `NUL` is a plain name.
#[cfg(windows)]
mod real {
    use super::{Kind, Stat, WinFs};
    use crate::alpha::netpath::win32::probe::{
        last_error, open, open_with, read_link, BACKUP_SEMANTICS, OPEN_REPARSE_POINT,
        REPARSE_POINT, SYMLINK_NOT_SUPPORTED,
    };
    use crate::alpha::netpath::win32::resolve;
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    use std::sync::OnceLock;
    use std::time::Instant;

    #[repr(C)]
    #[derive(Default)]
    struct Info {
        attributes: u32,
        times: [u32; 6],
        volume: u32,
        size: [u32; 2],
        links: u32,
        index_high: u32,
        index_low: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetFileInformationByHandle(handle: *mut c_void, info: *mut Info) -> i32;
        fn GetFinalPathNameByHandleW(
            handle: *mut c_void,
            buf: *mut u16,
            len: u32,
            flags: u32,
        ) -> u32;
    }

    #[repr(C)]
    struct UnicodeString {
        length: u16,
        max: u16,
        buffer: *const u16,
    }

    #[link(name = "ntdll")]
    extern "system" {
        fn NtQueryDirectoryFile(
            handle: *mut c_void,
            event: *mut c_void,
            apc: *mut c_void,
            context: *mut c_void,
            io: *mut [usize; 2],
            info: *mut c_void,
            len: u32,
            class: u32,
            single: u8,
            mask: *const UnicodeString,
            restart: u8,
        ) -> i32;
        fn NtQueryVolumeInformationFile(
            handle: *mut c_void,
            io: *mut [usize; 2],
            info: *mut c_void,
            len: u32,
            class: u32,
        ) -> i32;
        fn RtlNtStatusToDosError(status: i32) -> u32;
    }

    const NOT_A_REPARSE_POINT: u32 = 4390;
    const ACCESS_DENIED: u32 = 5;
    const SHARING_VIOLATION: u32 = 32;
    const LIST_DIRECTORY: u32 = 1;
    const ID_FULL_DIRECTORY_INFORMATION: u32 = 38;
    const FS_VOLUME_INFORMATION: u32 = 1;
    const FS_DEVICE_INFORMATION: u32 = 4;
    const BUFFER_OVERFLOW: i32 = 0x8000_0005_u32 as i32;
    const NO_MORE_FILES: i32 = 0x8000_0006_u32 as i32;
    const NOT_IMPLEMENTED: i32 = 0xC000_0002_u32 as i32;
    const INVALID_PARAMETER: i32 = 0xC000_000D_u32 as i32;

    /// `NT_ERROR`: severity "error".
    fn nt_error(status: i32) -> bool {
        (status as u32) >> 30 == 3
    }

    /// libuv `fs__stat_directory`: stat `path` from its folder's listing,
    /// when opening it failed with `ret`.
    fn stat_directory(path: &str, lstat: bool, ret: u32) -> Result<Stat, u32> {
        let wide: Vec<u16> = path.encode_utf16().collect();
        let is = |c: u16, ch: u8| c == u16::from(ch);
        // Split at the last `\`, `/` or `:`; a name of dots only is no name.
        let mut split = wide.len();
        let mut includes_name = false;
        while split > 0
            && !is(wide[split - 1], b'\\')
            && !is(wide[split - 1], b'/')
            && !is(wide[split - 1], b':')
        {
            includes_name |= !is(wide[split - 1], b'.');
            split -= 1;
        }
        let (dir, name): (Vec<u16>, &[u16]) = if split == 0 && includes_name {
            (".".encode_utf16().collect(), &wide[..])
        } else if split > 0 && (is(wide[split - 1], b'\\') || is(wide[split - 1], b'/')) {
            if includes_name {
                (wide[..split - 1].to_vec(), &wide[split..])
            } else {
                (wide.clone(), &[])
            }
        } else {
            (wide.clone(), &[])
        };
        if name.iter().any(|&c| b"*?><\"".iter().any(|&b| is(c, b))) {
            return Err(123); // ERROR_INVALID_NAME
        }
        let file = open_with(
            &String::from_utf16_lossy(&dir),
            LIST_DIRECTORY,
            0x7,
            BACKUP_SEMANTICS,
        )?;
        let handle = file.as_raw_handle();
        // uv__RtlUnicodeStringInit
        if name.len() > 0x7FFF {
            // SAFETY: plain status conversion.
            return Err(unsafe { RtlNtStatusToDosError(INVALID_PARAMETER) });
        }
        let mask = UnicodeString {
            length: (name.len() * 2) as u16,
            max: (name.len() * 2) as u16,
            buffer: name.as_ptr(),
        };
        // FILE_ID_FULL_DIR_INFORMATION: 88 bytes, the name not fitting.
        let mut info = [0u64; 11];
        let mut io = [0usize; 2];
        // SAFETY: every buffer is valid for its stated length during the call.
        let status = unsafe {
            NtQueryDirectoryFile(
                handle,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut io,
                info.as_mut_ptr().cast(),
                88,
                ID_FULL_DIRECTORY_INFORMATION,
                1,
                &mask,
                1,
            )
        };
        if status < 0 && status != BUFFER_OVERFLOW {
            return Err(if status == NO_MORE_FILES {
                3 // ERROR_PATH_NOT_FOUND
            } else {
                // SAFETY: plain status conversion.
                unsafe { RtlNtStatusToDosError(status) }
            });
        }
        let attributes = info[7] as u32;
        let id = info[9];
        // `fs__stat_assign_statbuf`: under `lstat` a reparse point is a link
        // here, its target unread; `stat` gives the open's error.
        let kind = if attributes & REPARSE_POINT != 0 {
            if !lstat {
                return Err(ret);
            }
            Kind::Link
        } else if attributes & DIRECTORY != 0 {
            Kind::Dir
        } else {
            Kind::File
        };
        // FILE_FS_VOLUME_INFORMATION: 24 bytes, the label not fitting.
        let mut volume = [0u32; 6];
        // SAFETY: as above.
        let status = unsafe {
            NtQueryVolumeInformationFile(
                handle,
                &mut io,
                volume.as_mut_ptr().cast(),
                24,
                FS_VOLUME_INFORMATION,
            )
        };
        let dev = if io[0] as u32 as i32 == NOT_IMPLEMENTED {
            0
        } else if nt_error(status) {
            // SAFETY: plain status conversion.
            return Err(unsafe { RtlNtStatusToDosError(status) });
        } else {
            u64::from(volume[2])
        };
        let mut device = [0u32; 2];
        // SAFETY: as above.
        let status = unsafe {
            NtQueryVolumeInformationFile(
                handle,
                &mut io,
                device.as_mut_ptr().cast(),
                8,
                FS_DEVICE_INFORMATION,
            )
        };
        if nt_error(status) {
            // SAFETY: plain status conversion.
            return Err(unsafe { RtlNtStatusToDosError(status) });
        }
        Ok(Stat { kind, dev, ino: id })
    }
    const DIRECTORY: u32 = 0x10;

    /// `process.cwd()`: libuv drops a trailing `\` except after `X:`.
    pub(super) fn cwd() -> Option<String> {
        let dir = std::env::current_dir().ok()?.to_string_lossy().into_owned();
        Some(match dir.strip_suffix('\\') {
            Some(head) if !head.ends_with(':') && !head.is_empty() => head.to_string(),
            _ => dir,
        })
    }

    /// libuv's error name for a Windows error, for the names the lookup
    /// tells apart; any other is `UNKNOWN` (the lookup treats all others
    /// alike).
    fn code(error: u32) -> String {
        match error {
            740 | 1920 => "EACCES",
            32 | 33 | 231 => "EBUSY",
            13 | 87 | 122 | 1464 => "EINVAL",
            1 => "EISDIR",
            1921 => "ELOOP",
            111 | 206 => "ENAMETOOLONG",
            2 | 3 | 15 | 123 | 126 | 161 | 203 | 267 | 4392 => "ENOENT",
            5 | 1314 => "EPERM",
            _ => "UNKNOWN",
        }
        .into()
    }

    pub(super) struct Fs {
        pub(super) cwd: String,
    }

    impl Fs {
        /// Node's C++ `ToNamespacedPath`.
        fn ns(&self, path: &str) -> String {
            if path.is_empty() {
                return String::new();
            }
            let full = resolve(path, &self.cwd, &|drive| {
                std::env::var_os(format!("={drive}")).map(|v| v.to_string_lossy().into_owned())
            });
            let b = full.as_bytes();
            if b.len() <= 2 {
                path.to_string()
            } else if b[0] == b'\\' && b[1] == b'\\' && b[2] != b'?' && b[2] != b'.' {
                format!("\\\\?\\UNC\\{}", &full[2..])
            } else if b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\' {
                format!("\\\\?\\{full}")
            } else {
                path.to_string()
            }
        }

        /// libuv `fs__stat_impl` after `fs__stat_prepare_path`.
        fn stat_impl(&self, path: &str, lstat: bool) -> Result<Stat, u32> {
            let mut path = self.ns(path);
            if path.len() > 1
                && !path[..path.len() - 1].ends_with(':')
                && path.ends_with(['\\', '/'])
            {
                path.pop();
            }
            let flags = BACKUP_SEMANTICS | if lstat { OPEN_REPARSE_POINT } else { 0 };
            // fs__stat_impl_from_path: a denied open reads the folder listing.
            let file = match open(&path, flags) {
                Ok(file) => file,
                Err(e @ (ACCESS_DENIED | SHARING_VIOLATION)) => {
                    return stat_directory(&path, lstat, e)
                }
                Err(e) => return Err(e),
            };
            let mut info = Info::default();
            // SAFETY: `file` holds an open handle and `info` matches
            // BY_HANDLE_FILE_INFORMATION.
            if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
                return Err(last_error());
            }
            let kind = if lstat && info.attributes & REPARSE_POINT != 0 {
                match read_link(&file) {
                    Ok(_) => Kind::Link,
                    Err(e) if e == SYMLINK_NOT_SUPPORTED || e == NOT_A_REPARSE_POINT => {
                        return self.stat_impl(&path, false)
                    }
                    Err(e) => return Err(e),
                }
            } else if info.attributes & DIRECTORY != 0 {
                Kind::Dir
            } else {
                Kind::File
            };
            Ok(Stat {
                kind,
                dev: u64::from(info.volume),
                ino: (u64::from(info.index_high) << 32) | u64::from(info.index_low),
            })
        }
    }

    impl WinFs for Fs {
        fn lstat(&mut self, path: &str) -> Result<Stat, String> {
            self.stat_impl(path, true).map_err(code)
        }

        fn stat(&mut self, path: &str) -> Result<Stat, String> {
            self.stat_impl(path, false).map_err(code)
        }

        /// libuv `fs__readlink`.
        fn readlink(&mut self, path: &str) -> Result<String, String> {
            let file = open_with(&self.ns(path), 0, 0, BACKUP_SEMANTICS | OPEN_REPARSE_POINT)
                .map_err(code)?;
            read_link(&file).map_err(|e| {
                if e == NOT_A_REPARSE_POINT {
                    "EINVAL".into()
                } else {
                    code(e)
                }
            })
        }

        /// libuv `fs__realpath`.
        fn realpath(&mut self, path: &str) -> Result<String, String> {
            let file = open_with(&self.ns(path), 0, 0, BACKUP_SEMANTICS | 0x80).map_err(code)?;
            let handle = file.as_raw_handle();
            // SAFETY: a null buffer of length 0 asks for the needed length.
            let len = unsafe { GetFinalPathNameByHandleW(handle, std::ptr::null_mut(), 0, 0) };
            if len == 0 {
                return Err(code(last_error()));
            }
            let mut buf = vec![0u16; len as usize + 1];
            // SAFETY: `buf` holds `len` units.
            let got = unsafe { GetFinalPathNameByHandleW(handle, buf.as_mut_ptr(), len, 0) };
            if got == 0 {
                return Err(code(6));
            }
            let text = String::from_utf16_lossy(&buf[..got as usize]);
            if let Some(rest) = text.strip_prefix("\\\\?\\UNC\\") {
                Ok(format!("\\\\{rest}"))
            } else if let Some(rest) = text.strip_prefix("\\\\?\\") {
                Ok(rest.to_string())
            } else {
                Err(code(6))
            }
        }

        fn now(&mut self) -> u128 {
            static START: OnceLock<Instant> = OnceLock::new();
            START.get_or_init(Instant::now).elapsed().as_nanos()
        }

        fn wait(&mut self, ms: u64) {
            std::thread::sleep(std::time::Duration::from_millis(ms));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy)]
    enum Entry {
        Dir(u64),
        File,
        Link(&'static str),
        /// Every call fails with `EACCES`.
        Denied,
        /// Missing, found so after 6 s.
        SlowMissing,
    }

    struct Files {
        rows: Vec<(&'static str, Entry)>,
        clock: u128,
    }

    impl Files {
        fn get(&mut self, path: &str, ms: u128) -> Result<Entry, String> {
            self.clock += ms * 1_000_000;
            match self.rows.iter().find(|(p, _)| p.eq_ignore_ascii_case(path)) {
                Some((_, Entry::Denied)) => Err("EACCES".into()),
                Some((_, Entry::SlowMissing)) => {
                    self.clock += 6000 * 1_000_000;
                    Err("ENOENT".into())
                }
                Some((_, e)) => Ok(*e),
                None => Err("ENOENT".into()),
            }
        }
    }

    impl WinFs for Files {
        fn lstat(&mut self, path: &str) -> Result<Stat, String> {
            let kind = match self.get(path, 1)? {
                Entry::Dir(_) => Kind::Dir,
                Entry::Link(_) => Kind::Link,
                _ => Kind::File,
            };
            let ino = match self.get(path, 0)? {
                Entry::Dir(ino) => ino,
                _ => 1,
            };
            Ok(Stat { kind, dev: 1, ino })
        }
        fn stat(&mut self, path: &str) -> Result<Stat, String> {
            self.lstat(path)
        }
        fn readlink(&mut self, path: &str) -> Result<String, String> {
            match self.get(path, 1)? {
                Entry::Link(to) => Ok(to.into()),
                _ => Err("EINVAL".into()),
            }
        }
        fn realpath(&mut self, path: &str) -> Result<String, String> {
            match self.get(path, 1)? {
                Entry::Link(to) => Ok(to.into()),
                _ => Ok(path.into()),
            }
        }
        fn now(&mut self) -> u128 {
            self.clock
        }
        fn wait(&mut self, ms: u64) {
            self.clock += u128::from(ms) * 1_000_000;
        }
    }

    fn env(path: &str, pathext: Option<&str>, cwd: Option<&str>) -> Env {
        Env {
            path: Some(path.into()),
            pathext: pathext.map(String::from),
            cwd: cwd.map(String::from),
            home: r"C:\Users\me".into(),
            local: String::new(),
            launch: Some(r"C:\work".into()),
            drive_cwd: Box::new(|_| None),
        }
    }

    const BASE: [(&str, Entry); 6] = [
        (r"C:\work", Entry::Dir(2)),
        (r"C:\tools", Entry::Dir(3)),
        (r"C:\other", Entry::Dir(4)),
        (r"C:\work\node_modules", Entry::Dir(5)),
        (r"C:\work\node_modules\.bin", Entry::Dir(6)),
        (r"C:\tools\git.exe", Entry::File),
    ];

    /// Node-derived: TS `az("git")` (sdk.mjs 0.3.352) with `process.platform`
    /// set to `win32`, node's `path.win32`, a fake clock and these files on
    /// top of `BASE` (later rows win). Columns: `PATH`, `PATHEXT`, current
    /// folder, files, answer.
    #[test]
    fn git_lookup_follows_ts() {
        type Row = (
            &'static str,
            Option<&'static str>,
            Option<&'static str>,
            Vec<(&'static str, Entry)>,
            Option<&'static str>,
        );
        let rows: Vec<Row> = vec![
            (
                r"C:\tools",
                None,
                Some(r"C:\work"),
                vec![],
                Some(r"C:\tools\git.exe"),
            ),
            // A copy in the current folder is refused.
            (
                r"C:\work;C:\tools",
                None,
                Some(r"C:\work"),
                vec![(r"C:\work\git.exe", Entry::File)],
                Some(r"C:\tools\git.exe"),
            ),
            (
                r"C:\tools",
                Some(".CMD;.EXE"),
                Some(r"C:\work"),
                vec![(r"C:\tools\git.cmd", Entry::File)],
                Some(r"C:\tools\git.cmd"),
            ),
            (r"C:\tools", Some(".JS"), Some(r"C:\work"), vec![], None),
            (
                r"\\srv\share\bin",
                None,
                Some(r"C:\work"),
                vec![
                    (r"\\srv\share\bin", Entry::Dir(7)),
                    (r"\\srv\share\bin\git.exe", Entry::File),
                ],
                None,
            ),
            // `node_modules` of the folder the SDK started in.
            (
                r"C:\work\node_modules\.bin;C:\tools",
                None,
                Some(r"C:\other"),
                vec![(r"C:\work\node_modules\.bin\git.exe", Entry::File)],
                Some(r"C:\tools\git.exe"),
            ),
            // A probe over 5 s skips its folder.
            (
                r"C:\slow;C:\tools",
                None,
                Some(r"C:\work"),
                vec![
                    (r"C:\slow", Entry::Dir(8)),
                    (r"C:\slow\git.com", Entry::SlowMissing),
                    (r"C:\slow\git.exe", Entry::File),
                ],
                Some(r"C:\tools\git.exe"),
            ),
            (
                r"C:\tools",
                None,
                Some(r"C:\work"),
                vec![(r"C:\tools\git.exe", Entry::Link(r"\\srv\share\git.exe"))],
                None,
            ),
            (
                r"C:\deny;C:\bin",
                None,
                Some(r"C:\work"),
                vec![
                    (r"C:\deny", Entry::Denied),
                    (r"C:\bin", Entry::Dir(9)),
                    (r"C:\bin\git.exe", Entry::File),
                ],
                Some(r"C:\bin\git.exe"),
            ),
            ("tools", None, Some(r"C:\"), vec![], None),
            (r"C:\tools", None, None, vec![], None),
        ];
        for (path, pathext, cwd, extra, want) in rows {
            let mut rows = extra.clone();
            rows.extend(BASE);
            let mut fs = Files {
                rows,
                clock: 1_000_000_000,
            };
            let got = Lookup::default().git(&mut fs, &env(path, pathext, cwd));
            assert_eq!(got.as_deref(), want, "{path} {pathext:?} {cwd:?}");
        }
        // The answer is kept, and looked up again once its file is gone.
        let mut rows = vec![(r"C:\bin", Entry::Dir(9)), (r"C:\bin\git.exe", Entry::File)];
        rows.extend(BASE);
        let mut fs = Files {
            rows,
            clock: 1_000_000_000,
        };
        let (mut lookup, env) = (
            Lookup::default(),
            env(r"C:\tools;C:\bin", None, Some(r"C:\work")),
        );
        assert_eq!(
            lookup.git(&mut fs, &env).as_deref(),
            Some(r"C:\tools\git.exe")
        );
        fs.rows.retain(|(p, _)| *p != r"C:\tools\git.exe");
        assert_eq!(
            lookup.git(&mut fs, &env).as_deref(),
            Some(r"C:\bin\git.exe")
        );
    }
}
