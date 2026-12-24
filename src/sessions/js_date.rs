//! JS `Date.parse` as V8 14.6 (node) runs it: a port of `DateParser::Parse`
//! (`src/date/dateparser*`), which reads the ES date-time format and falls
//! back to the legacy (Safari-compatible) rules, and of `ParseDateTimeString`.

use crate::sessions::prompt::is_js_space;
use chrono::TimeZone;

const MS_PER_DAY: i64 = 86_400_000;
/// ES time clip: the largest magnitude of a time value.
const MAX_TIME_MS: i64 = 8_640_000_000_000_000;

/// JS `Date.parse`: epoch milliseconds, or `None` for NaN.
pub(crate) fn js_date_parse(text: &str) -> Option<i64> {
    let ([year, month, day, hour, minute, second, millis], offset) = parse(text)?;
    let time = ((i64::from(hour) * 60 + i64::from(minute)) * 60 + i64::from(second)) * 1000
        + i64::from(millis);
    let date = make_day(year, month, day)? * MS_PER_DAY + time;
    let utc = match offset {
        Some(seconds) => date - i64::from(seconds) * 1000,
        None if date.abs() <= MAX_TIME_MS + 30 * MS_PER_DAY => local_to_utc(date)?,
        None => return None,
    };
    (utc.abs() <= MAX_TIME_MS).then_some(utc)
}

/// ES `MakeDay` for a parsed date (`month` 0-based); `None` past V8's year
/// range of ±1,000,000.
fn make_day(year: i32, month: i32, day: i32) -> Option<i64> {
    const DAYS_BEFORE_MONTH: [i64; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    let year = i64::from(year);
    if year.abs() > 1_000_000 {
        return None;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days_before_year = 365 * (year - 1970) + (year - 1969).div_euclid(4)
        - (year - 1901).div_euclid(100)
        + (year - 1601).div_euclid(400);
    let month = month as usize;
    Some(
        days_before_year + DAYS_BEFORE_MONTH[month] + i64::from(leap && month > 1) + i64::from(day)
            - 1,
    )
}

/// V8 `DateCache::ToUTC` with ICU (`UCAL_TZ_LOCAL_FORMER`): a local time
/// takes the offset after a transition only from the later of the two wall
/// times at the transition on, so a gap is read with the offset before it and
/// an overlap as its earlier instant.
///
/// Zone rules come from the OS tz database (approved, DECISIONS Q38). TS
/// has no single answer here:
/// its result follows the tz data of whatever runtime loads `sdk.mjs`. With
/// `TZ=America/Sao_Paulo`, `Date.parse("1965-03-31T00:30:00")` is
/// -150064200000 in node v26.15.0 (bundled tz 2026e) and -150067800000 in
/// bun 1.4.5 (macOS tz 2026f, which moved Brazil's 1965-66 DST ends); this
/// port gives bun's answer on that host.
pub(crate) fn local_to_utc(local_ms: i64) -> Option<i64> {
    // chrono's calendar ends near year ±262,000; the calendar, and so the time
    // zone rules this far from the tz data, repeat every 400 years.
    const FORTY_K_YEARS_MS: i64 = 100 * 146_097 * MS_PER_DAY;
    let shift = if local_ms.abs() > 4_000_000_000_000_000 {
        local_ms.signum() * FORTY_K_YEARS_MS
    } else {
        0
    };
    let local = local_ms - shift;
    let offset_at = |utc_ms: i64| {
        let utc = chrono::DateTime::from_timestamp_millis(utc_ms)?.naive_utc();
        let offset = chrono::Local.offset_from_utc_datetime(&utc);
        Some(i64::from(offset.local_minus_utc()) * 1000)
    };
    // No zone has two offset changes within two days, so the offsets a day
    // either side are those on both sides of any transition near `local`.
    let before = offset_at(local - MS_PER_DAY)?;
    let after = offset_at(local + MS_PER_DAY)?;
    let offset = if offset_at(local - before.max(after))? == after {
        after
    } else {
        before
    };
    Some(local_ms - offset)
}

/// `DateParser::Parse`: `[year, month (0-based), day, hour, minute, second,
/// ms]` and the UTC offset in seconds (`None`: local time).
fn parse(text: &str) -> Option<([i32; 7], Option<i32>)> {
    let mut scanner = Scanner::new(text);
    let mut day = DayComposer::default();
    let mut time = TimeComposer::default();
    let mut tz = TimeZoneComposer::default();
    let mut token = parse_es5(&mut scanner, &mut day, &mut time, &mut tz);
    if token == Token::Invalid {
        return None;
    }
    let mut has_read_number = day.index > 0;
    while token != Token::EndOfInput {
        match token {
            Token::Number(n, _) => {
                has_read_number = true;
                if scanner.skip_symbol(':') {
                    if scanner.skip_symbol(':') {
                        // n + "::"
                        if time.index > 0 {
                            return None;
                        }
                        time.add(n);
                        time.add(0);
                    } else {
                        // n + ":"
                        if !time.add(n) {
                            return None;
                        }
                        if scanner.peek() == Token::Symbol('.') {
                            scanner.next();
                        }
                    }
                } else if scanner.skip_symbol('.') && time.is_expecting(n) {
                    time.add(n);
                    let Token::Number(ms, length) = scanner.next() else {
                        return None;
                    };
                    time.add_final(read_milliseconds(ms, length));
                } else if tz.is_expecting(n) {
                    tz.minute = Some(n);
                } else if time.is_expecting(n) {
                    time.add_final(n);
                    // Require end, white space, "Z", "+" or "-" right after the time.
                    let peek = scanner.peek();
                    if !matches!(peek, Token::EndOfInput | Token::WhiteSpace)
                        && !peek.is_keyword_z()
                        && !peek.is_sign()
                    {
                        return None;
                    }
                } else {
                    if !day.add(n) {
                        return None;
                    }
                    scanner.skip_symbol('-');
                }
            }
            Token::Keyword(kind, value, _) => {
                if kind == Keyword::AmPm && time.index > 0 {
                    time.hour_offset = Some(value);
                } else if kind == Keyword::MonthName {
                    day.named_month = Some(value);
                    scanner.skip_symbol('-');
                } else if kind == Keyword::TimeZoneName && has_read_number {
                    tz.set(value);
                } else {
                    // Garbage words are illegal after a number, and the first
                    // number must be apart from them.
                    if has_read_number || matches!(scanner.peek(), Token::Number(..)) {
                        return None;
                    }
                }
            }
            Token::Symbol(sign @ ('+' | '-')) if tz.is_utc() || time.index > 0 => {
                // A UTC offset, only after UTC or a time; its number may be empty.
                tz.sign = Some(if sign == '-' { -1 } else { 1 });
                let (n, length) = match scanner.peek() {
                    Token::Number(n, length) => {
                        scanner.next();
                        (n, length)
                    }
                    _ => (0, 0),
                };
                has_read_number = true;
                if scanner.peek() == Token::Symbol(':') {
                    tz.hour = Some(n);
                    tz.minute = None;
                } else if length == 1 || length == 2 {
                    tz.hour = Some(n);
                    tz.minute = Some(0);
                } else if length == 3 || length == 4 {
                    tz.hour = Some(n / 100);
                    tz.minute = Some(n % 100);
                } else {
                    return None;
                }
            }
            Token::Symbol('+' | '-' | ')') if has_read_number => return None,
            _ => {}
        }
        token = scanner.next();
    }
    let (year, month, date) = day.write()?;
    let [hour, minute, second, millis] = time.write()?;
    let offset = tz.write()?;
    Some(([year, month, date, hour, minute, second, millis], offset))
}

/// `ParseES5DateTime`: reads as much of the ES format as matches and returns
/// the token the legacy rules go on from; `EndOfInput` when all of `text` is
/// the ES format, `Invalid` when it fails after the `T`.
fn parse_es5(
    scanner: &mut Scanner,
    day: &mut DayComposer,
    time: &mut TimeComposer,
    tz: &mut TimeZoneComposer,
) -> Token {
    if scanner.peek().is_sign() {
        let sign_token = scanner.next();
        let Some(year) = scanner.peek().fixed_number(6) else {
            return sign_token;
        };
        scanner.next();
        if sign_token == Token::Symbol('-') {
            if year == 0 {
                return sign_token;
            }
            day.add(-year);
        } else {
            day.add(year);
        }
    } else if let Some(year) = scanner.peek().fixed_number(4) {
        scanner.next();
        day.add(year);
    } else {
        return scanner.next();
    }
    if scanner.skip_symbol('-') {
        let Some(month) = scanner
            .peek()
            .fixed_number(2)
            .filter(|n| (1..=12).contains(n))
        else {
            return scanner.next();
        };
        scanner.next();
        day.add(month);
        if scanner.skip_symbol('-') {
            let Some(date) = scanner
                .peek()
                .fixed_number(2)
                .filter(|n| (1..=31).contains(n))
            else {
                return scanner.next();
            };
            scanner.next();
            day.add(date);
        }
    }
    if !matches!(scanner.peek(), Token::Keyword(Keyword::TimeSeparator, ..)) {
        if scanner.peek() != Token::EndOfInput {
            return scanner.next();
        }
    } else if parse_es5_time(scanner, time, tz).is_none() {
        return Token::Invalid;
    }
    // A date alone is UTC, a date and time without an offset local time.
    if tz.hour.is_none() && time.index == 0 {
        tz.set(0);
    }
    day.iso = true;
    Token::EndOfInput
}

/// The ES time after the `T`: `HH:mm[:ss[.s+]][Z|(+|-)hh[:]mm]` up to the
/// end; `None` when it does not match.
fn parse_es5_time(
    scanner: &mut Scanner,
    time: &mut TimeComposer,
    tz: &mut TimeZoneComposer,
) -> Option<()> {
    scanner.next(); // the `T`
    let hour = scanner.next().fixed_number(2).filter(|n| *n <= 24)?;
    // 24:00[:00[.000]] is the only time starting with 24.
    let in_range = |n: &i32| *n <= 59 && (hour < 24 || *n == 0);
    time.add(hour);
    scanner.skip_symbol(':').then_some(())?;
    time.add(scanner.next().fixed_number(2).filter(in_range)?);
    if scanner.skip_symbol(':') {
        time.add(scanner.next().fixed_number(2).filter(in_range)?);
        if scanner.skip_symbol('.') {
            match scanner.next() {
                Token::Number(n, length) if hour < 24 || n == 0 => {
                    time.add(read_milliseconds(n, length));
                }
                _ => return None,
            }
        }
    }
    if scanner.peek().is_keyword_z() {
        scanner.next();
        tz.set(0);
    } else if scanner.peek().is_sign() {
        tz.sign = Some(if scanner.next() == Token::Symbol('-') {
            -1
        } else {
            1
        });
        let (hour, minute) = match scanner.next() {
            // The hhmm extension.
            Token::Number(n, 4) => (n / 100, n % 100),
            Token::Number(hour, 2) => {
                scanner.skip_symbol(':').then_some(())?;
                (hour, scanner.next().fixed_number(2)?)
            }
            _ => return None,
        };
        if hour > 23 || minute > 59 {
            return None;
        }
        tz.hour = Some(hour);
        tz.minute = Some(minute);
    }
    (scanner.peek() == Token::EndOfInput).then_some(())
}

/// `ReadMilliseconds`: the first three digits of a fraction, as V8 infers
/// them from the numeral's value and length.
fn read_milliseconds(number: i32, length: usize) -> i32 {
    match length {
        1 => number * 100,
        2 => number * 10,
        3 => number,
        _ => number / 10i32.pow(length.min(MAX_SIGNIFICANT_DIGITS) as u32 - 3),
    }
}

/// Digits of a numeral that count; the rest are skipped.
const MAX_SIGNIFICANT_DIGITS: usize = 9;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Keyword {
    Invalid,
    MonthName,
    TimeZoneName,
    TimeSeparator,
    AmPm,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Token {
    Invalid,
    Unknown,
    WhiteSpace,
    EndOfInput,
    /// Value (of at most 9 significant digits) and length in chars.
    Number(i32, usize),
    Symbol(char),
    /// Kind, value and length in chars.
    Keyword(Keyword, i32, usize),
}

impl Token {
    fn fixed_number(self, length: usize) -> Option<i32> {
        match self {
            Token::Number(n, len) if len == length => Some(n),
            _ => None,
        }
    }

    fn is_sign(self) -> bool {
        matches!(self, Token::Symbol('+' | '-'))
    }

    fn is_keyword_z(self) -> bool {
        self == Token::Keyword(Keyword::TimeZoneName, 0, 1)
    }
}

/// Words matched by their first three letters, lowercased (`KeywordTable`);
/// only month names may be longer.
const KEYWORDS: [(&[u8; 3], Keyword, i32); 27] = [
    (b"jan", Keyword::MonthName, 1),
    (b"feb", Keyword::MonthName, 2),
    (b"mar", Keyword::MonthName, 3),
    (b"apr", Keyword::MonthName, 4),
    (b"may", Keyword::MonthName, 5),
    (b"jun", Keyword::MonthName, 6),
    (b"jul", Keyword::MonthName, 7),
    (b"aug", Keyword::MonthName, 8),
    (b"sep", Keyword::MonthName, 9),
    (b"oct", Keyword::MonthName, 10),
    (b"nov", Keyword::MonthName, 11),
    (b"dec", Keyword::MonthName, 12),
    (b"am\0", Keyword::AmPm, 0),
    (b"pm\0", Keyword::AmPm, 12),
    (b"ut\0", Keyword::TimeZoneName, 0),
    (b"utc", Keyword::TimeZoneName, 0),
    (b"z\0\0", Keyword::TimeZoneName, 0),
    (b"gmt", Keyword::TimeZoneName, 0),
    (b"cdt", Keyword::TimeZoneName, -5),
    (b"cst", Keyword::TimeZoneName, -6),
    (b"edt", Keyword::TimeZoneName, -4),
    (b"est", Keyword::TimeZoneName, -5),
    (b"mdt", Keyword::TimeZoneName, -6),
    (b"mst", Keyword::TimeZoneName, -7),
    (b"pdt", Keyword::TimeZoneName, -7),
    (b"pst", Keyword::TimeZoneName, -8),
    (b"t\0\0", Keyword::TimeSeparator, 0),
];

/// `DateStringTokenizer` over V8's `InputReader`, which ends at a NUL.
struct Scanner<'a> {
    chars: std::str::Chars<'a>,
    ch: char,
    next: Token,
}

impl<'a> Scanner<'a> {
    fn new(text: &'a str) -> Self {
        let mut scanner = Scanner {
            chars: text.chars(),
            ch: '\0',
            next: Token::EndOfInput,
        };
        scanner.advance();
        scanner.next = scanner.scan();
        scanner
    }

    fn advance(&mut self) {
        self.ch = self.chars.next().unwrap_or('\0');
    }

    fn peek(&self) -> Token {
        self.next
    }

    fn next(&mut self) -> Token {
        let next = self.scan();
        std::mem::replace(&mut self.next, next)
    }

    fn skip_symbol(&mut self, symbol: char) -> bool {
        let found = self.next == Token::Symbol(symbol);
        if found {
            self.next = self.scan();
        }
        found
    }

    fn scan(&mut self) -> Token {
        let ch = self.ch;
        if ch == '\0' {
            return Token::EndOfInput;
        }
        if ch.is_ascii_digit() {
            let (mut n, mut length, mut significant) = (0, 0, 0);
            while self.ch == '0' {
                length += 1;
                self.advance();
            }
            while let Some(digit) = self.ch.to_digit(10) {
                if significant < MAX_SIGNIFICANT_DIGITS {
                    n = n * 10 + digit as i32;
                }
                significant += 1;
                length += 1;
                self.advance();
            }
            return Token::Number(n, length);
        }
        if matches!(ch, ':' | '-' | '+' | '.' | ')') {
            self.advance();
            return Token::Symbol(ch);
        }
        // A word: chars from 'A' up that are not WhiteSpace (line
        // terminators past 'A' are word chars).
        let is_white_space =
            |c: char| is_js_space(c) && !matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}');
        if ch >= 'A' && !is_white_space(ch) {
            let mut prefix = [0u32; 3];
            let mut length = 0;
            while self.ch >= 'A' && !is_white_space(self.ch) {
                if let Some(slot) = prefix.get_mut(length) {
                    *slot = self.ch as u32 | 0x20;
                }
                length += 1;
                self.advance();
            }
            let (kind, value) = KEYWORDS
                .iter()
                .find(|(word, kind, _)| {
                    word.iter().zip(prefix).all(|(&w, p)| u32::from(w) == p)
                        && (length <= 3 || *kind == Keyword::MonthName)
                })
                .map_or((Keyword::Invalid, 0), |&(_, kind, value)| (kind, value));
            return Token::Keyword(kind, value, length);
        }
        self.advance();
        if is_js_space(ch) {
            return Token::WhiteSpace;
        }
        if ch == '(' {
            let mut balance = 1;
            while balance > 0 && self.ch != '\0' {
                match self.ch {
                    ')' => balance -= 1,
                    '(' => balance += 1,
                    _ => {}
                }
                self.advance();
            }
        }
        Token::Unknown
    }
}

/// `DayComposer`: up to three date numbers and a named month.
#[derive(Default)]
struct DayComposer {
    comp: [i32; 3],
    index: usize,
    named_month: Option<i32>,
    /// Read as the ES format: year, month, day, with no 2-digit years.
    iso: bool,
}

impl DayComposer {
    fn add(&mut self, n: i32) -> bool {
        let Some(slot) = self.comp.get_mut(self.index) else {
            return false;
        };
        *slot = n;
        self.index += 1;
        true
    }

    /// `(year, 0-based month, day)`.
    fn write(&mut self) -> Option<(i32, i32, i32)> {
        if self.index < 1 {
            return None;
        }
        // Day and month default to 1, and so does the year (=> 2001).
        self.comp[self.index..].fill(1);
        let is_day = |n: i32| (1..=31).contains(&n);
        let [first, second, third] = self.comp;
        let (mut year, month, day) = match self.named_month {
            None if self.iso || !is_day(first) => (first, second, third),
            None => (third, first, second),
            Some(month) if !is_day(first) => (first, month, second),
            Some(month) => (second, month, first),
        };
        if !self.iso {
            match year {
                0..=49 => year += 2000,
                50..=99 => year += 1900,
                _ => {}
            }
        }
        if !(1..=12).contains(&month) || !is_day(day) {
            return None;
        }
        Some((year, month - 1, day))
    }
}

/// `TimeComposer`: hour, minute, second and ms, and an AM/PM hour offset.
#[derive(Default)]
struct TimeComposer {
    comp: [i32; 4],
    index: usize,
    hour_offset: Option<i32>,
}

impl TimeComposer {
    fn is_expecting(&self, n: i32) -> bool {
        match self.index {
            1 | 2 => (0..=59).contains(&n),
            3 => (0..=999).contains(&n),
            _ => false,
        }
    }

    fn add(&mut self, n: i32) -> bool {
        let Some(slot) = self.comp.get_mut(self.index) else {
            return false;
        };
        *slot = n;
        self.index += 1;
        true
    }

    fn add_final(&mut self, n: i32) {
        if self.add(n) {
            self.comp[self.index..].fill(0);
            self.index = self.comp.len();
        }
    }

    fn write(&mut self) -> Option<[i32; 4]> {
        self.comp[self.index..].fill(0);
        let [mut hour, minute, second, millis] = self.comp;
        if let Some(offset) = self.hour_offset {
            if !(0..=12).contains(&hour) {
                return None;
            }
            hour = hour % 12 + offset;
        }
        let valid = (0..=23).contains(&hour)
            && (0..=59).contains(&minute)
            && (0..=59).contains(&second)
            && (0..=999).contains(&millis);
        if !valid && (hour != 24 || minute != 0 || second != 0 || millis != 0) {
            return None;
        }
        Some([hour, minute, second, millis])
    }
}

/// `TimeZoneComposer`: a UTC offset as sign, hours and minutes.
#[derive(Default)]
struct TimeZoneComposer {
    sign: Option<i32>,
    hour: Option<i32>,
    minute: Option<i32>,
}

impl TimeZoneComposer {
    fn set(&mut self, offset_hours: i32) {
        let sign = if offset_hours < 0 { -1 } else { 1 };
        self.sign = Some(sign);
        self.hour = Some(offset_hours * sign);
        self.minute = Some(0);
    }

    fn is_expecting(&self, n: i32) -> bool {
        self.hour.is_some() && self.minute.is_none() && (0..=59).contains(&n)
    }

    fn is_utc(&self) -> bool {
        self.hour == Some(0) && self.minute == Some(0)
    }

    /// The offset in seconds (`Some(None)`: none given); `None` when it
    /// overflows V8's 32-bit arithmetic.
    fn write(&self) -> Option<Option<i32>> {
        let Some(sign) = self.sign else {
            return Some(None);
        };
        // V8 sums in wrapping unsigned 32-bit arithmetic.
        let seconds = (self.hour.unwrap_or(0) as u32)
            .wrapping_mul(3600)
            .wrapping_add((self.minute.unwrap_or(0) as u32).wrapping_mul(60));
        let seconds = i32::try_from(seconds).ok()?;
        Some(Some(seconds * sign))
    }
}

#[cfg(test)]
mod tests {
    use super::js_date_parse;

    /// Expected values from node v26.15.0 (V8 14.6) `Date.parse`; every input
    /// names its offset, so they hold in any TZ (checked under UTC and
    /// Asia/Kolkata).
    #[test]
    fn matches_node_date_parse() {
        let cases = [
            // ES format: fractions keep V8's first 9 significant digits.
            ("2026-12-18T08:00:00.000Z", Some(1_797_580_800_000)),
            ("2026-12-18T08:00:00.123456+08:00", Some(1_797_552_000_123)),
            ("2026-12-18t08:00z", Some(1_797_580_800_000)),
            (
                "2026-12-18T08:00:00.0001234567890Z",
                Some(1_797_580_800_123),
            ),
            // A date alone is UTC.
            ("2026-12-18", Some(1_797_552_000_000)),
            ("2026", Some(1_767_225_600_000)),
            ("2026-12-18T24:00Z", Some(1_797_638_400_000)),
            ("2026-12-18T24:00:01Z", None),
            ("2026-12-18T08:00:00Z ", None),
            ("2026-13-01", None),
            ("2026-02-30", Some(1_772_409_600_000)),
            ("-000000-01-01T00:00:00Z", None),
            // Time clip.
            ("+275760-09-13T00:00:00.000Z", Some(8_640_000_000_000_000)),
            ("+275760-09-13T00:00:00.001Z", None),
            ("-271821-04-20T00:00:00.000Z", Some(-8_640_000_000_000_000)),
            ("Sat, 13 Sep 275760 00:00:01 GMT", None),
            // Legacy fallbacks.
            ("2026-12-18 08:00:00Z", Some(1_797_580_800_000)),
            ("2026-12-18 08:00:00 +05:30", Some(1_797_561_000_000)),
            ("Fri, 18 Dec 2026 08:00:00 GMT", Some(1_797_580_800_000)),
            (
                "Fri Dec 18 2026 13:30:00 GMT+0530 (India Standard Time)",
                Some(1_797_580_800_000),
            ),
            ("Dec 18 2026 08:00 GMT-8", Some(1_797_609_600_000)),
            (
                "dECEMBER 18, 2026, 8:00:00.5 PM UTC",
                Some(1_797_624_000_500),
            ),
            ("12/18/2026 12:30 AM UTC", Some(1_797_553_800_000)),
            ("12/18/2026 12:30 PM PST", Some(1_797_625_800_000)),
            ("12/18/2026 13:30 PM UTC", None),
            ("1/1/49 UTC", Some(2_493_072_000_000)),
            ("1/1/50 UTC", Some(-631_152_000_000)),
            // A missing year is 2001.
            ("Dec 18 UTC", Some(1_008_633_600_000)),
            // Words before the first number and parenthesized text are skipped.
            (
                "xyz Dec 18 2026 (a (nested) comment) 08:00 UTC",
                Some(1_797_580_800_000),
            ),
            ("Dec 18 2026 08:00 UTC xyz", None),
            ("Dec 18 2026 08:00 UTC)", None),
            ("Dec 18 2026 08:00 +596524:", None),
            // V8 reads up to a NUL.
            ("2026-12-18T08:00:00Z\0junk", Some(1_797_580_800_000)),
            ("", None),
        ];
        for (text, expected) in cases {
            assert_eq!(js_date_parse(text), expected, "{text:?}");
        }
    }
}
