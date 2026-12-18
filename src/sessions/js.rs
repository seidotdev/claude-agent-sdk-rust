//! JavaScript value semantics that the TS session readers rely on, for
//! JSON values: `JSON.parse` / `JSON.stringify`, `===`, `Map` keys
//! (SameValueZero), `String()`, the `<` comparison, `localeCompare` and V8's
//! `Array.prototype.sort`.

use serde_json::{Map, Number, Value};
use std::cmp::Ordering;

/// JS truthiness of a property value (`undefined` is `None`).
pub(crate) fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|n| n != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

/// `typeof v === "object" && v !== null && !Array.isArray(v)` (TS `B`).
pub(crate) fn is_plain_object(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::Object(_)))
}

/// `typeof v === "object" && v !== null` (TS `Ye`): objects and arrays.
pub(crate) fn is_object_like(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::Object(_) | Value::Array(_)))
}

/// `v.key` for any JSON value: only objects have own data properties here.
pub(crate) fn prop<'a>(value: Option<&'a Value>, key: &str) -> Option<&'a Value> {
    value?.as_object()?.get(key)
}

/// A JS `Map` / `Set` key under SameValueZero. Objects and arrays have no
/// key: a parsed object equals only itself, and these readers never look
/// one up by identity.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Key {
    Undefined,
    Null,
    Bool(bool),
    Number(u64),
    String(String),
}

impl Key {
    pub(crate) fn of(value: Option<&Value>) -> Option<Key> {
        Some(match value {
            None => Key::Undefined,
            Some(Value::Null) => Key::Null,
            Some(Value::Bool(flag)) => Key::Bool(*flag),
            Some(Value::Number(number)) => {
                let n = number.as_f64().unwrap_or(f64::NAN);
                // SameValueZero: -0 is 0.
                Key::Number(if n == 0.0 {
                    0f64.to_bits()
                } else {
                    n.to_bits()
                })
            }
            Some(Value::String(text)) => Key::String(text.clone()),
            Some(Value::Array(_) | Value::Object(_)) => return None,
        })
    }

    pub(crate) fn str(text: &str) -> Key {
        Key::String(text.to_string())
    }
}

/// `a === b`. Two objects or arrays are never the same object here.
pub(crate) fn strict_eq(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(Value::Number(x)), Some(Value::Number(y))) => x.as_f64() == y.as_f64(),
        (Some(Value::Array(_) | Value::Object(_)), _)
        | (_, Some(Value::Array(_) | Value::Object(_))) => false,
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

/// JS `Number.prototype.toString()`.
pub(crate) fn number_to_string(n: f64) -> String {
    if n.is_nan() {
        return "NaN".to_string();
    }
    if n == 0.0 {
        return "0".to_string();
    }
    if n.is_infinite() {
        return if n > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    let sign = if n < 0.0 { "-" } else { "" };
    // Rust's `{:e}` prints the shortest round-trip digits, as JS does.
    let formatted = format!("{:e}", n.abs());
    let (mantissa, exponent) = formatted.split_once('e').expect("`{:e}` has an exponent");
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let k = digits.len() as i64;
    let point = exponent
        .parse::<i64>()
        .expect("`{:e}` exponent is an integer")
        + 1;
    let body = if k <= point && point <= 21 {
        format!("{digits}{}", "0".repeat((point - k) as usize))
    } else if 0 < point && point <= 21 {
        format!(
            "{}.{}",
            &digits[..point as usize],
            &digits[point as usize..]
        )
    } else if -6 < point && point <= 0 {
        format!("0.{}{digits}", "0".repeat((-point) as usize))
    } else {
        let exp = point - 1;
        let exp = if exp >= 0 {
            format!("+{exp}")
        } else {
            exp.to_string()
        };
        match digits.len() {
            1 => format!("{digits}e{exp}"),
            _ => format!("{}.{}e{exp}", &digits[..1], &digits[1..]),
        }
    };
    format!("{sign}{body}")
}

/// JS `String(v)` (`undefined` is `None`).
pub(crate) fn to_string(value: Option<&Value>) -> String {
    match value {
        None => "undefined".to_string(),
        Some(Value::Null) => "null".to_string(),
        Some(Value::Bool(flag)) => flag.to_string(),
        Some(Value::Number(number)) => number_to_string(number.as_f64().unwrap_or(f64::NAN)),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| match item {
                Value::Null => String::new(),
                other => to_string(Some(other)),
            })
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Object(_)) => "[object Object]".to_string(),
    }
}

/// JS `StringToNumber`.
pub(crate) fn string_to_number(text: &str) -> f64 {
    let text = crate::sessions::prompt::js_trim(text);
    if text.is_empty() {
        return 0.0;
    }
    for (prefix, radix) in [
        ("0x", 16),
        ("0X", 16),
        ("0o", 8),
        ("0O", 8),
        ("0b", 2),
        ("0B", 2),
    ] {
        if let Some(digits) = text.strip_prefix(prefix) {
            if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
                return f64::NAN;
            }
            return digits.chars().fold(0f64, |n, c| {
                n * f64::from(radix) + f64::from(c.to_digit(radix).unwrap_or(0))
            });
        }
    }
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    if unsigned == "Infinity" {
        return if text.starts_with('-') {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        };
    }
    let bytes = unsigned.as_bytes();
    let mut at = 0;
    let int_digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
    at += int_digits;
    let mut frac_digits = 0;
    if bytes.get(at) == Some(&b'.') {
        at += 1;
        frac_digits = bytes[at..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        at += frac_digits;
    }
    if int_digits + frac_digits == 0 {
        return f64::NAN;
    }
    if matches!(bytes.get(at), Some(b'e' | b'E')) {
        let mut exp_at = at + 1;
        if matches!(bytes.get(exp_at), Some(b'+' | b'-')) {
            exp_at += 1;
        }
        let exp_digits = bytes[exp_at.min(bytes.len())..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        if exp_digits == 0 {
            return f64::NAN;
        }
        at = exp_at + exp_digits;
    }
    if at != bytes.len() {
        return f64::NAN;
    }
    text.parse().unwrap_or(f64::NAN)
}

/// JS `ToNumber(ToPrimitive(v))`.
fn to_number(value: Option<&Value>) -> f64 {
    match value {
        None => f64::NAN,
        Some(Value::Null) => 0.0,
        Some(Value::Bool(flag)) => f64::from(u8::from(*flag)),
        Some(Value::Number(number)) => number.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(text)) => string_to_number(text),
        Some(other) => string_to_number(&to_string(Some(other))),
    }
}

/// UTF-16 code-unit order, as JS compares strings.
pub(crate) fn utf16_cmp(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// JS `a < b` for JSON values: `None` when the answer is `undefined` (a NaN
/// on either side), which makes `<`, `>`, `<=` and `>=` all false.
pub(crate) fn less_than(a: Option<&Value>, b: Option<&Value>) -> Option<bool> {
    let primitive_string = |value: Option<&Value>| match value {
        Some(Value::String(text)) => Some(text.clone()),
        Some(Value::Array(_) | Value::Object(_)) => Some(to_string(value)),
        _ => None,
    };
    if let (Some(x), Some(y)) = (primitive_string(a), primitive_string(b)) {
        return Some(utf16_cmp(&x, &y) == Ordering::Less);
    }
    let (x, y) = (to_number(a), to_number(b));
    if x.is_nan() || y.is_nan() {
        return None;
    }
    Some(x < y)
}

/// JS `a < b`.
pub(crate) fn lt(a: Option<&Value>, b: Option<&Value>) -> bool {
    less_than(a, b) == Some(true)
}

/// JS `a <= b`.
pub(crate) fn le(a: Option<&Value>, b: Option<&Value>) -> bool {
    less_than(b, a) == Some(false)
}

/// `String.prototype.localeCompare` as node v26 (ICU 78.3) runs it with a
/// root-collating default locale (`en`, `C` or unset): ICU's root collation,
/// Han in radical-stroke order, tertiary strength. The data is ICU 78.3's
/// own, built by `parity/collation_data`. TS passes no locale, so under a
/// default locale with its own tailoring (`da`, `zh`) or another node
/// release, TS itself orders differently.
pub(crate) fn locale_compare(a: &str, b: &str) -> Ordering {
    static ROOT: std::sync::LazyLock<icu_collator::Collator> = std::sync::LazyLock::new(|| {
        let blob = icu_provider_blob::BlobDataProvider::try_new_from_static_blob(include_bytes!(
            "collation_icu78.postcard"
        ))
        .expect("bundled collation data");
        icu_collator::Collator::try_new_with_buffer_provider(
            &blob,
            Default::default(),
            Default::default(),
        )
        .expect("bundled collation data")
    });
    ROOT.as_borrowed().compare(a, b)
}

/// `JSON.parse` (ECMA-262 §25.5.1), for a text whose values reach a caller:
/// the same texts are accepted (any nesting depth, any number), and the
/// values are JS values in [`Value`] form. A number is the double JS reads,
/// written as an integer when it is one and fits (`1.0`, `1e3` and
/// `9007199254740993` are `1`, `1000` and `9007199254740992`); `-0` stays
/// a float; `±Infinity` has no [`Value`] form and is `null`, which is what
/// `JSON.stringify` writes for it. A lone surrogate escape has no Rust
/// string form and is U+FFFD, which is what TS consumers see once the
/// string is UTF-8 (stdout, a file, `Buffer`). Object keys are in JS
/// property order: array indices first.
pub(crate) fn json_parse(text: &str) -> Option<Value> {
    JsonParser::new(text, LoneSurrogates::Replace).parse()
}

/// `JSON.parse` for a text the SDK writes back with
/// [`json_stringify_keeping`], as TS does with `JSON.stringify`: a lone
/// surrogate is kept (see [`LONE_MARK`]), so it is written back as the
/// same `\udxxx` escape. Only strings from this parse (or with no
/// [`LONE_MARK`]) may go into such a value.
pub(crate) fn json_parse_keeping(text: &str) -> Option<Value> {
    JsonParser::new(text, LoneSurrogates::Keep).parse()
}

/// In a value from [`json_parse_keeping`], a string's [`LONE_MARK`] is
/// followed by either itself (a literal U+FFFF) or the character U+E000
/// plus the offset of a lone surrogate from U+D800, which a Rust string
/// cannot hold. Equality, emptiness, case and path rules see such strings
/// as JS sees the originals.
pub(crate) const LONE_MARK: char = '\u{ffff}';

#[derive(Clone, Copy, PartialEq)]
enum LoneSurrogates {
    Replace,
    Keep,
}

/// A string's UTF-16 code units; with `keeping`, [`LONE_MARK`] pairs are
/// read back as the units they stand for.
pub(crate) fn utf16_units(text: &str, keeping: bool) -> Vec<u16> {
    let mut units = Vec::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if keeping && c == LONE_MARK {
            match chars.next() {
                Some(LONE_MARK) | None => units.push(0xffff),
                Some(code) => units.push((code as u32 - 0xe000 + 0xd800) as u16),
            }
        } else {
            let mut buf = [0u16; 2];
            units.extend_from_slice(c.encode_utf16(&mut buf));
        }
    }
    units
}

/// The string for UTF-16 `units`, a lone surrogate kept as [`LONE_MARK`]
/// pairs (`keeping`) or replaced with U+FFFD.
pub(crate) fn from_utf16_units(units: &[u16], keeping: bool) -> String {
    let mut out = String::with_capacity(units.len());
    for decoded in char::decode_utf16(units.iter().copied()) {
        match decoded {
            Ok(LONE_MARK) if keeping => {
                out.push(LONE_MARK);
                out.push(LONE_MARK);
            }
            Ok(c) => out.push(c),
            Err(lone) if keeping => {
                out.push(LONE_MARK);
                out.push(
                    char::from_u32(0xe000 + u32::from(lone.unpaired_surrogate()) - 0xd800)
                        .expect("a private-use character"),
                );
            }
            Err(_) => out.push('\u{fffd}'),
        }
    }
    out
}

/// `value` with every [`LONE_MARK`] in its strings doubled, so it can join
/// a value from [`json_parse_keeping`].
pub(crate) fn keeping_from(value: &Value) -> Value {
    let mark = |text: &str| text.replace(LONE_MARK, "\u{ffff}\u{ffff}");
    match value {
        Value::String(text) if text.contains(LONE_MARK) => Value::String(mark(text)),
        Value::Array(items) => Value::Array(items.iter().map(keeping_from).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, item)| (mark(key), keeping_from(item)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// The JS number `JSON.parse` reads as `value`, in [`Value`] form.
fn js_number(value: f64) -> Value {
    const TWO_64: f64 = 18_446_744_073_709_551_616.0;
    if !value.is_finite() {
        return Value::Null;
    }
    if value.fract() == 0.0 && !(value == 0.0 && value.is_sign_negative()) {
        if (0.0..TWO_64).contains(&value) {
            return Value::from(value as u64);
        }
        if (-TWO_64 / 2.0..0.0).contains(&value) {
            return Value::from(value as i64);
        }
    }
    Number::from_f64(value).map_or(Value::Null, Value::Number)
}

/// An open array or object while [`JsonParser`] reads its members.
enum Open {
    Array(Vec<Value>),
    /// The members so far and the key of the one being read.
    Object(Map<String, Value>, String),
}

/// A `JSON.parse` that keeps its own stack, so nesting depth is bounded by
/// memory only, as in V8.
struct JsonParser<'a> {
    bytes: &'a [u8],
    text: &'a str,
    at: usize,
    lone: LoneSurrogates,
}

impl<'a> JsonParser<'a> {
    fn new(text: &'a str, lone: LoneSurrogates) -> Self {
        Self {
            bytes: text.as_bytes(),
            text,
            at: 0,
            lone,
        }
    }

    fn parse(mut self) -> Option<Value> {
        let value = self.value()?;
        self.ws();
        (self.at == self.bytes.len()).then_some(value)
    }

    fn ws(&mut self) {
        while matches!(self.bytes.get(self.at), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    fn eat(&mut self, byte: u8) -> bool {
        self.ws();
        let found = self.bytes.get(self.at) == Some(&byte);
        if found {
            self.at += 1;
        }
        found
    }

    fn literal(&mut self, word: &str, value: Value) -> Option<Value> {
        self.text[self.at..].starts_with(word).then(|| {
            self.at += word.len();
            value
        })
    }

    /// An object key and its `:`.
    fn key(&mut self) -> Option<String> {
        self.ws();
        if self.bytes.get(self.at) != Some(&b'"') {
            return None;
        }
        let key = self.string()?;
        self.eat(b':').then_some(key)
    }

    fn value(&mut self) -> Option<Value> {
        let mut open: Vec<Open> = Vec::new();
        loop {
            self.ws();
            let mut value = match *self.bytes.get(self.at)? {
                b'[' => {
                    self.at += 1;
                    if self.eat(b']') {
                        Value::Array(Vec::new())
                    } else {
                        open.push(Open::Array(Vec::new()));
                        continue;
                    }
                }
                b'{' => {
                    self.at += 1;
                    if self.eat(b'}') {
                        Value::Object(Map::new())
                    } else {
                        let key = self.key()?;
                        open.push(Open::Object(Map::new(), key));
                        continue;
                    }
                }
                b'"' => Value::String(self.string()?),
                b't' => self.literal("true", Value::Bool(true))?,
                b'f' => self.literal("false", Value::Bool(false))?,
                b'n' => self.literal("null", Value::Null)?,
                _ => self.number()?,
            };
            // Hand the value to the innermost open value, closing those
            // that end here.
            loop {
                match open.last_mut() {
                    None => return Some(value),
                    Some(Open::Array(items)) => {
                        items.push(value);
                        if self.eat(b',') {
                            break;
                        }
                        if !self.eat(b']') {
                            return None;
                        }
                        value = Value::Array(std::mem::take(items));
                    }
                    Some(Open::Object(map, key)) => {
                        // A repeated key keeps its first place, with the
                        // last value (`CreateDataProperty`).
                        map.insert(std::mem::take(key), value);
                        if self.eat(b',') {
                            *key = self.key()?;
                            break;
                        }
                        if !self.eat(b'}') {
                            return None;
                        }
                        let map = std::mem::take(map);
                        value = Value::Object(if map.keys().any(|key| is_array_index(key)) {
                            js_key_order(map)
                        } else {
                            map
                        });
                    }
                }
                open.pop();
            }
        }
    }

    fn number(&mut self) -> Option<Value> {
        let start = self.at;
        let digits = |parser: &mut Self| {
            let from = parser.at;
            while parser.bytes.get(parser.at).is_some_and(u8::is_ascii_digit) {
                parser.at += 1;
            }
            parser.at - from
        };
        if self.bytes.get(self.at) == Some(&b'-') {
            self.at += 1;
        }
        match self.bytes.get(self.at)? {
            b'0' => self.at += 1,
            b'1'..=b'9' => {
                digits(self);
            }
            _ => return None,
        }
        let integer = self.at;
        if self.bytes.get(self.at) == Some(&b'.') {
            self.at += 1;
            if digits(self) == 0 {
                return None;
            }
        }
        if matches!(self.bytes.get(self.at), Some(b'e' | b'E')) {
            self.at += 1;
            if matches!(self.bytes.get(self.at), Some(b'+' | b'-')) {
                self.at += 1;
            }
            if digits(self) == 0 {
                return None;
            }
        }
        let text = &self.text[start..self.at];
        // Up to 15 digits an integer is exact in a double.
        if integer == self.at && integer - start <= 15 {
            if let Ok(n) = text.parse::<i64>() {
                return Some(if text == "-0" {
                    js_number(-0.0)
                } else {
                    Value::from(n)
                });
            }
        }
        // Rust rounds a decimal to the nearest double as JS does, and to
        // ±Infinity or ±0 past the double range.
        Some(js_number(text.parse().ok()?))
    }

    fn string(&mut self) -> Option<String> {
        self.at += 1;
        let start = self.at;
        // Unescaped text is valid UTF-8 already: copy it in runs.
        loop {
            match *self.bytes.get(self.at)? {
                b'"' => {
                    let text = self.text[start..self.at].to_string();
                    self.at += 1;
                    return Some(self.mark_literal(text));
                }
                b'\\' => break,
                0..=0x1f => return None,
                _ => self.at += 1,
            }
        }
        let mut units: Vec<u16> = self.text[start..self.at].encode_utf16().collect();
        loop {
            let run = self.at;
            loop {
                match *self.bytes.get(self.at)? {
                    b'"' | b'\\' => break,
                    0..=0x1f => return None,
                    _ => self.at += 1,
                }
            }
            units.extend(self.text[run..self.at].encode_utf16());
            if self.bytes[self.at] == b'"' {
                self.at += 1;
                return Some(from_utf16_units(&units, self.lone == LoneSurrogates::Keep));
            }
            let escape = *self.bytes.get(self.at + 1)?;
            self.at += 2;
            units.push(match escape {
                b'"' => 0x22,
                b'\\' => 0x5c,
                b'/' => 0x2f,
                b'b' => 0x08,
                b'f' => 0x0c,
                b'n' => 0x0a,
                b'r' => 0x0d,
                b't' => 0x09,
                b'u' => {
                    let hex = self.text.get(self.at..self.at + 4)?;
                    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return None;
                    }
                    self.at += 4;
                    u16::from_str_radix(hex, 16).ok()?
                }
                _ => return None,
            });
        }
    }

    /// An unescaped string, with a literal [`LONE_MARK`] doubled when
    /// keeping.
    fn mark_literal(&self, text: String) -> String {
        if self.lone == LoneSurrogates::Keep && text.contains(LONE_MARK) {
            text.replace(LONE_MARK, "\u{ffff}\u{ffff}")
        } else {
            text
        }
    }
}

/// An array index key (`"0"` up to `"4294967294"`), which JS orders first.
fn is_array_index(key: &str) -> bool {
    key == "0"
        || (!key.starts_with('0')
            && key.bytes().all(|b| b.is_ascii_digit())
            && key.parse::<u64>().is_ok_and(|n| n < u64::from(u32::MAX)))
}

/// The keys of `map` in JS property order: array indices ascending, then
/// the rest in insertion order.
pub(crate) fn js_key_order(map: Map<String, Value>) -> Map<String, Value> {
    let (mut indices, rest): (Vec<_>, Vec<_>) =
        map.into_iter().partition(|(key, _)| is_array_index(key));
    indices.sort_by_key(|(key, _)| key.parse::<u64>().unwrap_or(0));
    indices.into_iter().chain(rest).collect()
}

/// `JSON.stringify(v)` for a JSON value.
pub(crate) fn json_stringify(value: &Value) -> String {
    let mut out = String::new();
    stringify_into(value, &mut out, false);
    out
}

/// `JSON.stringify(v)` for a value from [`json_parse_keeping`]: a kept
/// lone surrogate is written as its `\udxxx` escape.
pub(crate) fn json_stringify_keeping(value: &Value) -> String {
    let mut out = String::new();
    stringify_into(value, &mut out, true);
    out
}

fn stringify_into(value: &Value, out: &mut String, keeping: bool) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Number(number) => out.push_str(&number_to_string(number.as_f64().unwrap_or(0.0))),
        Value::String(text) => {
            out.push('"');
            let mut chars = text.chars();
            while let Some(ch) = chars.next() {
                match ch {
                    LONE_MARK if keeping => match chars.next() {
                        Some(LONE_MARK) | None => out.push(LONE_MARK),
                        Some(code) => {
                            out.push_str(&format!("\\u{:04x}", code as u32 - 0xe000 + 0xd800))
                        }
                    },
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '\u{8}' => out.push_str("\\b"),
                    '\u{c}' => out.push_str("\\f"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
                    c => out.push(c),
                }
            }
            out.push('"');
        }
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                stringify_into(item, out, keeping);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            let ordered = js_key_order(map.clone());
            for (i, (key, item)) in ordered.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                stringify_into(&Value::String(key.clone()), out, keeping);
                out.push(':');
                stringify_into(item, out, keeping);
            }
            out.push('}');
        }
    }
}

/// V8's `Array.prototype.sort` (TimSort, `third_party/v8/builtins/array-sort.tq`),
/// step for step, so that a comparator that is not a consistent order (JS
/// `<` across mixed types) puts elements where node does.
pub(crate) fn v8_sort_by<T: Clone>(items: &mut [T], mut compare: impl FnMut(&T, &T) -> Ordering) {
    let length = items.len();
    if length < 2 {
        return;
    }
    // V8 14 sorts an array shorter than 8 by binary insertion alone.
    if length < 8 {
        binary_insertion_sort(items, 0, 1, length, &mut compare);
        return;
    }
    let mut state = SortState {
        min_gallop: MIN_GALLOP,
        runs: Vec::new(),
    };
    let mut remaining = length;
    let mut low = 0;
    let min_run = min_run_length(remaining);
    while remaining != 0 {
        let mut run = count_and_make_run(items, low, low + remaining, &mut compare);
        if run < min_run {
            let forced = min_run.min(remaining);
            binary_insertion_sort(items, low, low + run, low + forced, &mut compare);
            run = forced;
        }
        state.runs.push((low, run));
        merge_collapse(items, &mut state, &mut compare);
        low += run;
        remaining -= run;
    }
    while state.runs.len() > 1 {
        let mut n = state.runs.len() - 2;
        if n > 0 && state.runs[n - 1].1 < state.runs[n + 1].1 {
            n -= 1;
        }
        merge_at(items, &mut state, n, &mut compare);
    }
}

const MIN_GALLOP: usize = 7;

struct SortState {
    min_gallop: usize,
    runs: Vec<(usize, usize)>,
}

fn min_run_length(mut n: usize) -> usize {
    let mut r = 0;
    while n >= 64 {
        r |= n & 1;
        n >>= 1;
    }
    n + r
}

fn count_and_make_run<T>(
    items: &mut [T],
    low_arg: usize,
    high: usize,
    compare: &mut impl FnMut(&T, &T) -> Ordering,
) -> usize {
    let low = low_arg + 1;
    if low == high {
        return 1;
    }
    let mut run = 2;
    let descending = compare(&items[low], &items[low - 1]) == Ordering::Less;
    let mut previous = low;
    for idx in low + 1..high {
        let order = compare(&items[idx], &items[previous]);
        if descending {
            if order != Ordering::Less {
                break;
            }
        } else if order == Ordering::Less {
            break;
        }
        previous = idx;
        run += 1;
    }
    if descending {
        items[low_arg..low_arg + run].reverse();
    }
    run
}

fn binary_insertion_sort<T: Clone>(
    items: &mut [T],
    low: usize,
    start_arg: usize,
    high: usize,
    compare: &mut impl FnMut(&T, &T) -> Ordering,
) {
    let mut start = if low == start_arg {
        start_arg + 1
    } else {
        start_arg
    };
    while start < high {
        let (mut left, mut right) = (low, start);
        let pivot = items[start].clone();
        while left < right {
            let mid = left + ((right - left) >> 1);
            if compare(&pivot, &items[mid]) == Ordering::Less {
                right = mid;
            } else {
                left = mid + 1;
            }
        }
        for p in (left + 1..=start).rev() {
            items[p] = items[p - 1].clone();
        }
        items[left] = pivot;
        start += 1;
    }
}

fn merge_collapse<T: Clone>(
    items: &mut [T],
    state: &mut SortState,
    compare: &mut impl FnMut(&T, &T) -> Ordering,
) {
    let established =
        |runs: &[(usize, usize)], n: usize| n < 2 || runs[n - 2].1 > runs[n - 1].1 + runs[n].1;
    while state.runs.len() > 1 {
        let mut n = state.runs.len() - 2;
        if !established(&state.runs, n + 1) || !established(&state.runs, n) {
            if state.runs[n - 1].1 < state.runs[n + 1].1 {
                n -= 1;
            }
            merge_at(items, state, n, compare);
        } else if state.runs[n].1 <= state.runs[n + 1].1 {
            merge_at(items, state, n, compare);
        } else {
            break;
        }
    }
}

fn merge_at<T: Clone>(
    items: &mut [T],
    state: &mut SortState,
    i: usize,
    compare: &mut impl FnMut(&T, &T) -> Ordering,
) {
    let (mut base_a, mut length_a) = state.runs[i];
    let (base_b, mut length_b) = state.runs[i + 1];
    state.runs[i].1 = length_a + length_b;
    state.runs.remove(i + 1);
    let key_right = items[base_b].clone();
    let k = gallop_right(items, &key_right, base_a, length_a, 0, compare);
    base_a += k;
    length_a -= k;
    if length_a == 0 {
        return;
    }
    let key_left = items[base_a + length_a - 1].clone();
    length_b = gallop_left(items, &key_left, base_b, length_b, length_b - 1, compare);
    if length_b == 0 {
        return;
    }
    if length_a <= length_b {
        merge_low(items, state, base_a, length_a, base_b, length_b, compare);
    } else {
        merge_high(items, state, base_a, length_a, base_b, length_b, compare);
    }
}

fn gallop_left<T>(
    array: &[T],
    key: &T,
    base: usize,
    length: usize,
    hint: usize,
    compare: &mut impl FnMut(&T, &T) -> Ordering,
) -> usize {
    let (mut last_ofs, mut offset): (usize, usize) = (0, 1);
    if compare(&array[base + hint], key) == Ordering::Less {
        let max_ofs = length - hint;
        while offset < max_ofs {
            if compare(&array[base + hint + offset], key) != Ordering::Less {
                break;
            }
            last_ofs = offset;
            offset = (offset << 1) + 1;
        }
        offset = offset.min(max_ofs);
        last_ofs += hint;
        offset += hint;
    } else {
        let max_ofs = hint + 1;
        while offset < max_ofs {
            if compare(&array[base + hint - offset], key) == Ordering::Less {
                break;
            }
            last_ofs = offset;
            offset = (offset << 1) + 1;
        }
        offset = offset.min(max_ofs);
        let tmp = last_ofs;
        // `hint - offset` is -1 when the gallop ran off the start.
        last_ofs = (hint + 1) - offset;
        offset = hint - tmp;
        return binary_search_left(array, key, base, last_ofs, offset, compare);
    }
    binary_search_left(array, key, base, last_ofs + 1, offset, compare)
}

fn binary_search_left<T>(
    array: &[T],
    key: &T,
    base: usize,
    mut last_ofs: usize,
    mut offset: usize,
    compare: &mut impl FnMut(&T, &T) -> Ordering,
) -> usize {
    while last_ofs < offset {
        let m = last_ofs + ((offset - last_ofs) >> 1);
        if compare(&array[base + m], key) == Ordering::Less {
            last_ofs = m + 1;
        } else {
            offset = m;
        }
    }
    offset
}

fn gallop_right<T>(
    array: &[T],
    key: &T,
    base: usize,
    length: usize,
    hint: usize,
    compare: &mut impl FnMut(&T, &T) -> Ordering,
) -> usize {
    let (mut last_ofs, mut offset): (usize, usize) = (0, 1);
    if compare(key, &array[base + hint]) == Ordering::Less {
        let max_ofs = hint + 1;
        while offset < max_ofs {
            if compare(key, &array[base + hint - offset]) != Ordering::Less {
                break;
            }
            last_ofs = offset;
            offset = (offset << 1) + 1;
        }
        offset = offset.min(max_ofs);
        let tmp = last_ofs;
        last_ofs = (hint + 1) - offset;
        offset = hint - tmp;
        return binary_search_right(array, key, base, last_ofs, offset, compare);
    }
    let max_ofs = length - hint;
    while offset < max_ofs {
        if compare(key, &array[base + hint + offset]) == Ordering::Less {
            break;
        }
        last_ofs = offset;
        offset = (offset << 1) + 1;
    }
    offset = offset.min(max_ofs);
    last_ofs += hint;
    offset += hint;
    binary_search_right(array, key, base, last_ofs + 1, offset, compare)
}

fn binary_search_right<T>(
    array: &[T],
    key: &T,
    base: usize,
    mut last_ofs: usize,
    mut offset: usize,
    compare: &mut impl FnMut(&T, &T) -> Ordering,
) -> usize {
    while last_ofs < offset {
        let m = last_ofs + ((offset - last_ofs) >> 1);
        if compare(key, &array[base + m]) == Ordering::Less {
            offset = m;
        } else {
            last_ofs = m + 1;
        }
    }
    offset
}

#[allow(clippy::too_many_arguments)]
fn merge_low<T: Clone>(
    items: &mut [T],
    state: &mut SortState,
    base_a: usize,
    mut length_a: usize,
    base_b: usize,
    mut length_b: usize,
    compare: &mut impl FnMut(&T, &T) -> Ordering,
) {
    let temp: Vec<T> = items[base_a..base_a + length_a].to_vec();
    let mut dest = base_a;
    let mut cursor_temp = 0;
    let mut cursor_b = base_b;
    items[dest] = items[cursor_b].clone();
    dest += 1;
    cursor_b += 1;
    // `Some(true)`: copy B's rest and A's last; `Some(false)`: copy A's rest.
    let finish = 'merge: {
        length_b -= 1;
        if length_b == 0 {
            break 'merge false;
        }
        if length_a == 1 {
            break 'merge true;
        }
        let mut min_gallop = state.min_gallop;
        loop {
            let mut wins_a = 0;
            let mut wins_b = 0;
            loop {
                if compare(&items[cursor_b], &temp[cursor_temp]) == Ordering::Less {
                    items[dest] = items[cursor_b].clone();
                    dest += 1;
                    cursor_b += 1;
                    wins_b += 1;
                    length_b -= 1;
                    wins_a = 0;
                    if length_b == 0 {
                        break 'merge false;
                    }
                    if wins_b >= min_gallop {
                        break;
                    }
                } else {
                    items[dest] = temp[cursor_temp].clone();
                    dest += 1;
                    cursor_temp += 1;
                    wins_a += 1;
                    length_a -= 1;
                    wins_b = 0;
                    if length_a == 1 {
                        break 'merge true;
                    }
                    if wins_a >= min_gallop {
                        break;
                    }
                }
            }
            min_gallop += 1;
            let mut first = true;
            while wins_a >= MIN_GALLOP || wins_b >= MIN_GALLOP || first {
                first = false;
                min_gallop = min_gallop.saturating_sub(1).max(1);
                state.min_gallop = min_gallop;
                let key = items[cursor_b].clone();
                wins_a = gallop_right(&temp, &key, cursor_temp, length_a, 0, compare);
                if wins_a > 0 {
                    items[dest..dest + wins_a]
                        .clone_from_slice(&temp[cursor_temp..cursor_temp + wins_a]);
                    dest += wins_a;
                    cursor_temp += wins_a;
                    length_a -= wins_a;
                    if length_a == 1 {
                        break 'merge true;
                    }
                    if length_a == 0 {
                        break 'merge false;
                    }
                }
                items[dest] = items[cursor_b].clone();
                dest += 1;
                cursor_b += 1;
                length_b -= 1;
                if length_b == 0 {
                    break 'merge false;
                }
                let key = temp[cursor_temp].clone();
                wins_b = gallop_left(items, &key, cursor_b, length_b, 0, compare);
                if wins_b > 0 {
                    for k in 0..wins_b {
                        items[dest + k] = items[cursor_b + k].clone();
                    }
                    dest += wins_b;
                    cursor_b += wins_b;
                    length_b -= wins_b;
                    if length_b == 0 {
                        break 'merge false;
                    }
                }
                items[dest] = temp[cursor_temp].clone();
                dest += 1;
                cursor_temp += 1;
                length_a -= 1;
                if length_a == 1 {
                    break 'merge true;
                }
            }
            min_gallop += 1;
            state.min_gallop = min_gallop;
        }
    };
    if finish {
        for k in 0..length_b {
            items[dest + k] = items[cursor_b + k].clone();
        }
        items[dest + length_b] = temp[cursor_temp].clone();
    } else {
        items[dest..dest + length_a].clone_from_slice(&temp[cursor_temp..cursor_temp + length_a]);
    }
}

#[allow(clippy::too_many_arguments)]
fn merge_high<T: Clone>(
    items: &mut [T],
    state: &mut SortState,
    base_a: usize,
    length_a: usize,
    base_b: usize,
    length_b: usize,
    compare: &mut impl FnMut(&T, &T) -> Ordering,
) {
    // Signed, as V8's Smi cursors, which step to -1 below a run.
    let at = |i: isize| i as usize;
    let (base_a, mut length_a, mut length_b) =
        (base_a as isize, length_a as isize, length_b as isize);
    let temp: Vec<T> = items[base_b..base_b + length_b as usize].to_vec();
    let mut dest = base_b as isize + length_b - 1;
    let mut cursor_temp = length_b - 1;
    let mut cursor_a = base_a + length_a - 1;
    items[at(dest)] = items[at(cursor_a)].clone();
    dest -= 1;
    cursor_a -= 1;
    // `true`: label CopyA; `false`: label Succeed.
    let copy_a = 'merge: {
        length_a -= 1;
        if length_a == 0 {
            break 'merge false;
        }
        if length_b == 1 {
            break 'merge true;
        }
        let mut min_gallop = state.min_gallop;
        loop {
            let mut wins_a = 0;
            let mut wins_b = 0;
            loop {
                if compare(&temp[at(cursor_temp)], &items[at(cursor_a)]) == Ordering::Less {
                    items[at(dest)] = items[at(cursor_a)].clone();
                    dest -= 1;
                    cursor_a -= 1;
                    wins_a += 1;
                    length_a -= 1;
                    wins_b = 0;
                    if length_a == 0 {
                        break 'merge false;
                    }
                    if wins_a >= min_gallop {
                        break;
                    }
                } else {
                    items[at(dest)] = temp[at(cursor_temp)].clone();
                    dest -= 1;
                    cursor_temp -= 1;
                    wins_b += 1;
                    length_b -= 1;
                    wins_a = 0;
                    if length_b == 1 {
                        break 'merge true;
                    }
                    if wins_b >= min_gallop {
                        break;
                    }
                }
            }
            min_gallop += 1;
            let mut first = true;
            while wins_a >= MIN_GALLOP || wins_b >= MIN_GALLOP || first {
                first = false;
                min_gallop = min_gallop.saturating_sub(1).max(1);
                state.min_gallop = min_gallop;
                let key = temp[at(cursor_temp)].clone();
                let k = gallop_right(
                    items,
                    &key,
                    at(base_a),
                    at(length_a),
                    at(length_a - 1),
                    compare,
                );
                wins_a = at(length_a) - k;
                if wins_a > 0 {
                    dest -= wins_a as isize;
                    cursor_a -= wins_a as isize;
                    for j in (0..wins_a as isize).rev() {
                        items[at(dest + 1 + j)] = items[at(cursor_a + 1 + j)].clone();
                    }
                    length_a -= wins_a as isize;
                    if length_a == 0 {
                        break 'merge false;
                    }
                }
                items[at(dest)] = temp[at(cursor_temp)].clone();
                dest -= 1;
                cursor_temp -= 1;
                length_b -= 1;
                if length_b == 1 {
                    break 'merge true;
                }
                let key = items[at(cursor_a)].clone();
                let k = gallop_left(&temp, &key, 0, at(length_b), at(length_b - 1), compare);
                wins_b = at(length_b) - k;
                if wins_b > 0 {
                    dest -= wins_b as isize;
                    cursor_temp -= wins_b as isize;
                    for j in 0..wins_b as isize {
                        items[at(dest + 1 + j)] = temp[at(cursor_temp + 1 + j)].clone();
                    }
                    length_b -= wins_b as isize;
                    if length_b == 1 {
                        break 'merge true;
                    }
                    if length_b == 0 {
                        break 'merge false;
                    }
                }
                items[at(dest)] = items[at(cursor_a)].clone();
                dest -= 1;
                cursor_a -= 1;
                length_a -= 1;
                if length_a == 0 {
                    break 'merge false;
                }
            }
            min_gallop += 1;
            state.min_gallop = min_gallop;
        }
    };
    if copy_a {
        dest -= length_a;
        cursor_a -= length_a;
        for j in (0..length_a).rev() {
            items[at(dest + 1 + j)] = items[at(cursor_a + 1 + j)].clone();
        }
        items[at(dest)] = temp[at(cursor_temp)].clone();
    } else {
        for j in 0..length_b {
            items[at(dest - (length_b - 1) + j)] = temp[at(j)].clone();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{json_parse, json_parse_keeping, json_stringify_keeping, locale_compare};
    use std::cmp::Ordering::{self, Equal, Greater, Less};

    /// Expected values from node v26.15.0 (ICU 78.3, `LANG=en_US.UTF-8`)
    /// `a.localeCompare(b)`. The Han rows and U+208F fail with ICU4X's
    /// compiled data (implicit Han order, Unicode 18).
    #[test]
    fn locale_compare_matches_node() {
        let cases: [(&str, &str, Ordering); 12] = [
            ("a", "B", Less),
            ("a", "A", Less),
            ("a-b", "ab", Less),
            ("T10:00", "T09:59", Greater),
            ("c\u{f4}te", "cot\u{e9}", Greater),
            ("\u{c5}", "A\u{30a}", Equal),
            ("\u{0}a", "a", Equal),
            ("\u{1f600}", "a", Less),
            ("\u{3400}", "\u{9fff}", Less),
            ("\u{4d6d}", "\u{27353}", Greater),
            ("\u{24cd8}", "\u{4300}", Less),
            ("\u{208f}", "a", Greater),
        ];
        for (a, b, expected) in cases {
            assert_eq!(locale_compare(a, b), expected, "{a:?} vs {b:?}");
        }
    }

    /// `JSON.parse` values in `Value` form, expected from node v26: numbers
    /// as the double JS reads (integers in integer form, `±Infinity` as
    /// `null`, `-0` kept), keys in JS property order with a repeated key in
    /// its first place, lone surrogates as U+FFFD, nesting past serde_json's
    /// 128 levels.
    #[test]
    fn json_parse_reads_values_as_node() {
        let value = json_parse(
            r#"{"n":1.0,"m":1e3,"b":9007199254740993,"i":-1e400,"z":-0,"f":0.5,"1":["\ud800x","😀"],"b":5,"0":0}"#,
        )
        .unwrap();
        let keys: Vec<&str> = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys, ["0", "1", "n", "m", "b", "i", "z", "f"]);
        assert_eq!(
            value,
            serde_json::json!({"0": 0, "1": ["\u{fffd}x", "😀"], "n": 1, "m": 1000, "b": 5, "i": null, "z": -0.0, "f": 0.5})
        );
        assert!(value["z"].as_f64().unwrap().is_sign_negative());
        assert_eq!(
            json_parse("9007199254740993"),
            Some(9007199254740992u64.into())
        );
        let deep = format!("{}{}", "[".repeat(1000), "]".repeat(1000));
        assert!(json_parse(&deep).is_some());
        for rejected in ["", "1 2", "[1,]", "01", "\u{feff}1", "\"\\x\"", "\"\t\""] {
            assert_eq!(json_parse(rejected), None, "{rejected:?}");
        }
    }

    /// TS `JSON.stringify(JSON.parse(text))`, from node v26: lone
    /// surrogates come back as their escapes, a literal U+FFFF stays.
    #[test]
    fn keeping_parse_round_trips_lone_surrogates() {
        let text = r#"{"k\udc00":"\ud800￿","x":[1.50,-0,1e400,12345678901234567891],"2":{"1":true,"b":null,"0":"é"}}"#;
        assert_eq!(
            json_stringify_keeping(&json_parse_keeping(text).unwrap()),
            r#"{"2":{"0":"é","1":true,"b":null},"k\udc00":"\ud800￿","x":[1.5,0,null,12345678901234567000]}"#
        );
    }
}
