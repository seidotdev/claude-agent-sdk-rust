//! Secret redaction for text the SDK shows in errors (TS `qu`).

use std::sync::OnceLock;

/// TS `qu`'s list, `[S_.bearer, m$, u$, Kce, ...Wce, ...Vce]`, as
/// `(source, flags, replacement)`: every entry is a global regex, applied
/// in order with `String.prototype.replace`. The sources are the values the
/// bundle's `$A` initializer builds (its `Up`, `Yu` and `HA` helpers already
/// expanded).
const PATTERNS: [(&str, &str, &str); 22] = [
    (
        r#"\bBearer\s+(?=[A-Za-z0-9._~+/=-](?:[A-Za-z0-9._~+/=-]|%[0-9A-Fa-f]{2}){7})[A-Za-z0-9._~+/=-](?:[A-Za-z0-9._~+/=-]+|%[0-9A-Fa-f]{2})*"#,
        "i",
        "Bearer <token>",
    ),
    (
        r#"gh[opusr]_(?:[0-9A-Za-z]{1,20}(?:\.[0-9A-Za-z]{1,20})?_)?eyJ[A-Za-z0-9_-]{16,256}(?:\.[A-Za-z0-9_-]{10}[A-Za-z0-9_-]*\.(?:[A-Za-z0-9]|_(?!arn:)|-(?!----|arn:)){10,1024}|\.eyJ(?:[A-Za-z0-9]|_(?!arn:)|-(?!----|arn:)){10,1024})"#,
        "",
        "<token>",
    ),
    (
        r#"(?:\bsk-ant-[A-Za-z0-9_-]{8,}|sk-ant-(?=[A-Za-z0-9_-]{0,64}?(?=[A-Za-z0-9]{8})(?=[A-Za-z0-9]{0,64}[0-9])(?=[A-Za-z0-9]{0,64}[A-Za-z]))[A-Za-z0-9_-]{8,})"#,
        "",
        "<token>",
    ),
    (
        r#"<token>(?=\.eyJ)(?:\.[A-Za-z0-9_-]{10}[A-Za-z0-9_-]*\.(?:[A-Za-z0-9]|_(?!arn:)|-(?!----|arn:)){10,1024}|\.eyJ(?:[A-Za-z0-9]|_(?!arn:)|-(?!----|arn:)){10,1024})"#,
        "",
        "<token>",
    ),
    (
        r#"\bBearer\s+(?=[A-Za-z0-9._~+/=-](?:[A-Za-z0-9._~+/=-]|%[0-9A-Fa-f]{2}){7})[A-Za-z0-9._~+/=-](?:[A-Za-z0-9._~+/=-]+|%[0-9A-Fa-f]{2})*"#,
        "i",
        "Bearer <token>",
    ),
    (
        r#"(:\s*)Basic\s+[A-Za-z0-9+/=]{8,}"#,
        "i",
        "$1Basic <token>",
    ),
    (
        r#"(?:\bsk-ant-[A-Za-z0-9_-]{8,}|sk-ant-(?=[A-Za-z0-9_-]{0,64}?(?=[A-Za-z0-9]{8})(?=[A-Za-z0-9]{0,64}[0-9])(?=[A-Za-z0-9]{0,64}[A-Za-z]))[A-Za-z0-9_-]{8,})"#,
        "",
        "<token>",
    ),
    (
        r#"(?:\bsk-(?:proj|svcacct|admin)-[A-Za-z0-9_-]{20,}|sk-(?:proj|svcacct|admin)-(?=[A-Za-z0-9_-]{0,64}?(?=[A-Za-z0-9]{20})(?=[A-Za-z0-9]{0,64}[0-9])(?=[A-Za-z0-9]{0,64}[A-Za-z]))[A-Za-z0-9_-]{20,})"#,
        "",
        "<token>",
    ),
    (r#"\bsk-[A-Za-z0-9_-]{20,}"#, "", "<token>"),
    (
        r#"(^|[^A-Za-z0-9+])(?:AKIA|ASIA|ABIA|ACCA|A3T[A-Z0-9])[A-Z0-9]{16}(?![A-Za-z0-9+=])"#,
        "",
        "$1<token>",
    ),
    (
        r#"(?:\bgh[opusr]_[A-Za-z0-9]{20,}|gh[opusr]_(?=[A-Za-z0-9]{0,64}[0-9])[A-Za-z0-9]{20,})"#,
        "",
        "<token>",
    ),
    (r#"github_pat_[A-Za-z0-9_]{82,}"#, "", "<token>"),
    (r#"sq0(?:atp|csp)-[A-Za-z0-9_-]{22,}"#, "", "<token>"),
    (
        r#"(^|[^A-Za-z0-9+/])EAAA[A-Za-z0-9+/=%_-]{56,}"#,
        "",
        "$1<token>",
    ),
    (
        r#"(?:\bgl(?:pat|dt|rt|ft|soat|oas|agent|ptt|cbt|imt|ffct)-[A-Za-z0-9_=-]{20,}(?:\.[0-9a-z]{9})?|gl(?:pat|dt|rt|ft|soat|oas|agent|ptt|cbt|imt|ffct)-(?=[A-Za-z0-9_=-]{0,64}[0-9])[A-Za-z0-9_=-]{20,}(?:\.[0-9a-z]{9})?)"#,
        "",
        "<token>",
    ),
    (
        r#"(?:\b(?:xox[abe-z](?:\.xox[a-z])?|xapp|xwfp)-(?=[A-Za-z0-9+/=%_-]{0,64}[0-9])[A-Za-z0-9+/=%_-]{10,}|(?:xox[abe-z](?:\.xox[a-z])?|xapp|xwfp)-(?=[0-9])[A-Za-z0-9+/=%_-]{10,})"#,
        "i",
        "<token>",
    ),
    (
        r#"(?:\bxox[cd]-[A-Za-z0-9+/=%_-]{10,}|xox[cd]-(?=[A-Za-z0-9+/=%_-]{0,64}[0-9])[A-Za-z0-9+/=%_-]{16,})"#,
        "i",
        "<token>",
    ),
    (
        r#"hooks\.slack\.com\/(?:services|workflows|triggers)\/[A-Za-z0-9/_-]+"#,
        "i",
        "hooks.slack.com/<redacted>",
    ),
    (
        r#"(?<![A-Za-z0-9_-])(?=[A-Za-z0-9_-]+\.[A-Za-z0-9_-]{10}[A-Za-z0-9_-]*\.[A-Za-z0-9_-]{10}[A-Za-z0-9_-]*)((?:[A-Za-z0-9_-]*?-)??)ey[A-Za-z0-9_-]{10}[A-Za-z0-9_-]*\.[A-Za-z0-9_-]{10}[A-Za-z0-9_-]*\.[A-Za-z0-9_-]{10}[A-Za-z0-9_-]*"#,
        "",
        "$1<jwt>",
    ),
    (
        r#"(^|[^A-Za-z0-9+_-])AIza[A-Za-z0-9_-]{35}(?![A-Za-z0-9+=_-])"#,
        "",
        "$1<token>",
    ),
    (
        r#"(^|[^A-Za-z0-9+_-])GOCSPX-[A-Za-z0-9_-]{28}(?![A-Za-z0-9+=_-])"#,
        "",
        "$1<token>",
    ),
    (
        r#"(^|[^A-Za-z0-9+_-])[sr]k_(?:live|test|prod)_(?=[A-Za-z0-9]{0,64}[0-9])[A-Za-z0-9]{24,}(?![A-Za-z0-9+=_-])"#,
        "",
        "$1<token>",
    ),
];

/// TS `qu`: `text` with every token, key and secret URL the patterns know
/// replaced by a placeholder.
pub(crate) fn redact_secrets(text: &str) -> String {
    static COMPILED: OnceLock<Vec<(regress::Regex, &str)>> = OnceLock::new();
    let compiled = COMPILED.get_or_init(|| {
        PATTERNS
            .iter()
            .map(|(source, flags, replacement)| {
                let regex = regress::Regex::with_flags(source, *flags)
                    .expect("TS qu patterns compile as ECMAScript");
                (regex, *replacement)
            })
            .collect()
    });
    compiled
        .iter()
        .fold(text.to_string(), |text, (regex, replacement)| {
            replace_all(regex, &text, replacement)
        })
}

/// JS `text.replace(globalRegex, replacement)` for replacements whose only
/// pattern is `$1`. Matching runs on a copy where U+212A KELVIN SIGN and
/// U+017F LONG S are swapped for characters of the same UTF-8 length that no
/// pattern matches: `regress` folds them to `k` and `s` under `i`, which a
/// non-Unicode JS regex does not (ES2025 §22.2.2.7.3 Canonicalize), and no
/// pattern can match them otherwise.
fn replace_all(regex: &regress::Regex, text: &str, replacement: &str) -> String {
    let masked = text
        .replace('\u{212a}', "\u{2100}")
        .replace('\u{17f}', "\u{d7}");
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for m in regex.find_iter(&masked) {
        out.push_str(&text[last..m.start()]);
        let group = m.group(1).map_or("", |range| &text[range]);
        out.push_str(&replacement.replace("$1", group));
        last = m.end();
    }
    out.push_str(&text[last..]);
    out
}
