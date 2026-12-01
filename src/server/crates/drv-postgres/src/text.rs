//! node-pg's text-format value parsers (`pg-types@2.2.0` `textParsers.js` with
//! `postgres-array@2`, `postgres-date@1`, `postgres-interval@1`,
//! `postgres-bytea@1`), producing the JSON the Node API sent: dates become
//! `JSON.stringify(Date)` strings, int8/numeric stay strings, json is parsed,
//! bytea is a Node Buffer JSON, unregistered types are the raw text.

use std::sync::LazyLock;

use chrono::{Local, LocalResult, TimeZone};
use dblumi_driver::value::{buffer_json, js_num};
use regex::Regex;
use serde_json::{Map, Value};

/// `pgOidToType` of query-executor.ts.
pub fn pg_oid_to_type(oid: u32) -> String {
    match oid {
        16 => "boolean",
        20 => "bigint",
        21 => "smallint",
        23 => "integer",
        25 => "text",
        700 => "float4",
        701 => "float8",
        1043 => "varchar",
        1082 => "date",
        1083 => "time",
        1114 => "timestamp",
        1184 => "timestamptz",
        114 => "json",
        3802 => "jsonb",
        2950 => "uuid",
        1700 => "numeric",
        17 => "bytea",
        26 => "oid",
        _ => return format!("oid({oid})"),
    }
    .to_string()
}

/// The value node-pg hands out for a non-null text-format column of type `oid`.
pub fn parse_text(oid: u32, text: &str) -> Value {
    match oid {
        20 => Value::String(text.to_string()),
        21 | 23 | 26 => js_num(parse_int(text)),
        700 | 701 => js_num(parse_float(text)),
        16 => Value::Bool(parse_bool(text)),
        1082 | 1114 | 1184 => parse_date(text),
        600 => parse_point(text),
        718 => parse_circle(text),
        1000 => array(text, |e| Value::Bool(parse_bool(e))),
        1001 => array(text, |e| buffer_json(&parse_bytea(e))),
        1005 | 1007 | 1028 => array(text, |e| js_num(parse_int(e))),
        1016 => array(text, |e| Value::String(e.trim().to_string())),
        1017 => array(text, parse_point),
        1021 | 1022 | 1231 => array(text, |e| js_num(parse_float(e))),
        651 | 1014 | 1015 | 1008 | 1009 | 1040 | 1041 | 3907 | 2951 | 791 | 1183 | 1270 => {
            array(text, |e| Value::String(e.to_string()))
        }
        1115 | 1182 | 1185 => array(text, parse_date),
        1186 => parse_interval(text),
        1187 => array(text, parse_interval),
        17 => buffer_json(&parse_bytea(text)),
        114 | 3802 => parse_json(text),
        199 | 3807 => array(text, parse_json),
        _ => Value::String(text.to_string()),
    }
}

// ── numbers / booleans ─────────────────────────

/// JS `parseInt(s, 10)` (NaN when no digits).
pub fn parse_int(s: &str) -> f64 {
    let t = s.trim_start();
    let (neg, rest) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let digits: &str = &rest[..rest.bytes().take_while(u8::is_ascii_digit).count()];
    if digits.is_empty() {
        return f64::NAN;
    }
    let n: f64 = digits.parse().unwrap_or(f64::NAN);
    if neg {
        -n
    } else {
        n
    }
}

static FLOAT_PREFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[+-]?(Infinity|(\d+\.?\d*|\.\d+)([eE][+-]?\d+)?)").unwrap());

/// JS `parseFloat` (longest numeric prefix, NaN when none).
pub fn parse_float(s: &str) -> f64 {
    let t = s.trim_start();
    let Some(m) = FLOAT_PREFIX.find(t) else { return f64::NAN };
    let p = m.as_str();
    if p.ends_with("Infinity") {
        return if p.starts_with('-') { f64::NEG_INFINITY } else { f64::INFINITY };
    }
    p.parse().unwrap_or(f64::NAN)
}

fn parse_bool(s: &str) -> bool {
    matches!(s, "TRUE" | "t" | "true" | "y" | "yes" | "on" | "1")
}

/// `JSON.parse`, numbers as JS doubles.
fn parse_json(s: &str) -> Value {
    match serde_json::from_str::<Value>(s) {
        Ok(v) => js_numbers(v),
        // node-pg would throw while parsing the row; PostgreSQL only sends valid JSON.
        Err(_) => Value::String(s.to_string()),
    }
}

fn js_numbers(v: Value) -> Value {
    match v {
        Value::Number(n) => {
            let small = n.as_i64().map(|i| i.unsigned_abs() <= 1 << 53).unwrap_or(false);
            if small {
                Value::Number(n)
            } else {
                js_num(n.as_f64().unwrap_or(f64::NAN))
            }
        }
        Value::Array(a) => Value::Array(a.into_iter().map(js_numbers).collect()),
        Value::Object(o) => Value::Object(o.into_iter().map(|(k, v)| (k, js_numbers(v))).collect()),
        other => other,
    }
}

// ── geometry ───────────────────────────────────

fn point_parts(s: &str) -> Option<(f64, f64)> {
    if !s.starts_with('(') {
        return None;
    }
    let inner = s.get(1..s.len().saturating_sub(1)).unwrap_or("");
    let mut parts = inner.split(',');
    let x = parse_float(parts.next().unwrap_or(""));
    let y = parts.next().map(parse_float).unwrap_or(f64::NAN);
    Some((x, y))
}

fn parse_point(s: &str) -> Value {
    match point_parts(s) {
        Some((x, y)) => {
            let mut m = Map::new();
            m.insert("x".into(), js_num(x));
            m.insert("y".into(), js_num(y));
            Value::Object(m)
        }
        None => Value::Null,
    }
}

fn parse_circle(s: &str) -> Value {
    let c: Vec<char> = s.chars().collect();
    if c.first() != Some(&'<') && c.get(1) != Some(&'(') {
        return Value::Null;
    }
    let mut point = String::from("(");
    let mut radius = String::new();
    let mut point_parsed = false;
    let end = c.len().saturating_sub(1);
    for &ch in c.iter().take(end).skip(2) {
        if !point_parsed {
            point.push(ch);
        }
        if ch == ')' {
            point_parsed = true;
            continue;
        } else if !point_parsed {
            continue;
        }
        if ch == ',' {
            continue;
        }
        radius.push(ch);
    }
    let mut v = parse_point(&point);
    // parsePoint(...) returning null made Node throw here; keep a null instead.
    if let Value::Object(m) = &mut v {
        m.insert("radius".into(), js_num(parse_float(&radius)));
    }
    v
}

// ── bytea ──────────────────────────────────────

/// `postgres-bytea`: hex (`\x…`) or escape format.
pub fn parse_bytea(s: &str) -> Vec<u8> {
    if let Some(hex) = s.strip_prefix("\\x") {
        // Buffer.from(hex, 'hex') stops at the first invalid pair.
        let b = hex.as_bytes();
        let mut out = Vec::with_capacity(b.len() / 2);
        for [h, l] in b.as_chunks::<2>().0 {
            let hi = (*h as char).to_digit(16);
            let lo = (*l as char).to_digit(16);
            match (hi, lo) {
                (Some(h), Some(l)) => out.push((h * 16 + l) as u8),
                _ => break,
            }
        }
        return out;
    }
    // Escape format: chars are UTF-16 code units truncated to bytes ('binary').
    let units: Vec<u16> = s.encode_utf16().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let is_octal = |u: Option<&u16>| matches!(u, Some(c) if (b'0' as u16..=b'7' as u16).contains(c));
    while i < units.len() {
        if units[i] != b'\\' as u16 {
            out.push(units[i] as u8);
            i += 1;
        } else if is_octal(units.get(i + 1)) && is_octal(units.get(i + 2)) && is_octal(units.get(i + 3)) {
            let v = units[i + 1..i + 4].iter().fold(0u32, |acc, d| acc * 8 + (*d as u32 - '0' as u32));
            out.push(v as u8);
            i += 4;
        } else {
            let mut backslashes = 1;
            while i + backslashes < units.len() && units[i + backslashes] == b'\\' as u16 {
                backslashes += 1;
            }
            out.extend(std::iter::repeat_n(b'\\', backslashes / 2));
            i += (backslashes / 2) * 2;
            if backslashes / 2 == 0 {
                // A lone trailing backslash: Node loops forever; stop instead.
                break;
            }
        }
    }
    out
}

// ── arrays ─────────────────────────────────────

/// `postgres-array` `parse(source, transform)`; `null` for an empty source.
fn array(source: &str, transform: impl Fn(&str) -> Value + Copy) -> Value {
    if source.is_empty() {
        return Value::Null;
    }
    let chars: Vec<char> = source.chars().collect();
    match ArrayParser::new(&chars, transform).parse(false) {
        Some(entries) => Value::Array(entries),
        // "array dimension not balanced": Node threw; keep the raw text.
        None => Value::String(source.to_string()),
    }
}

struct ArrayParser<'a, F> {
    source: &'a [char],
    transform: F,
    position: usize,
    entries: Vec<Value>,
    recorded: String,
    dimension: i32,
}

impl<'a, F: Fn(&str) -> Value + Copy> ArrayParser<'a, F> {
    fn new(source: &'a [char], transform: F) -> Self {
        Self { source, transform, position: 0, entries: vec![], recorded: String::new(), dimension: 0 }
    }

    fn is_eof(&self) -> bool {
        self.position >= self.source.len()
    }

    fn next_character(&mut self) -> (Option<char>, bool) {
        let c = self.source.get(self.position).copied();
        self.position += 1;
        if c == Some('\\') {
            let v = self.source.get(self.position).copied();
            self.position += 1;
            return (v, true);
        }
        (c, false)
    }

    fn new_entry(&mut self, include_empty: bool) {
        if !self.recorded.is_empty() || include_empty {
            let entry = std::mem::take(&mut self.recorded);
            if entry == "NULL" && !include_empty {
                self.entries.push(Value::Null);
            } else {
                self.entries.push((self.transform)(&entry));
            }
        }
    }

    fn consume_dimensions(&mut self) {
        if self.source.first() == Some(&'[') {
            while !self.is_eof() {
                if self.next_character().0 == Some('=') {
                    break;
                }
            }
        }
    }

    fn parse(mut self, nested: bool) -> Option<Vec<Value>> {
        self.parse_inner(nested).map(|(entries, _)| entries)
    }

    fn parse_inner(&mut self, nested: bool) -> Option<(Vec<Value>, usize)> {
        let mut quote = false;
        self.consume_dimensions();
        while !self.is_eof() {
            let (c, escaped) = self.next_character();
            match c {
                Some('{') if !quote => {
                    self.dimension += 1;
                    if self.dimension > 1 {
                        let start = self.position - 1;
                        let mut parser = ArrayParser::new(&self.source[start..], self.transform);
                        let (entries, pos) = parser.parse_inner(true)?;
                        self.entries.push(Value::Array(entries));
                        self.position = (self.position + pos).saturating_sub(2);
                    }
                }
                Some('}') if !quote => {
                    self.dimension -= 1;
                    if self.dimension == 0 {
                        self.new_entry(false);
                        if nested {
                            return Some((std::mem::take(&mut self.entries), self.position));
                        }
                    }
                }
                Some('"') if !escaped => {
                    if quote {
                        self.new_entry(true);
                    }
                    quote = !quote;
                }
                Some(',') if !quote => self.new_entry(false),
                Some(ch) => self.recorded.push(ch),
                // `undefined` pushed by a trailing backslash: joined as ''.
                None => {}
            }
        }
        if self.dimension != 0 {
            return None;
        }
        Some((std::mem::take(&mut self.entries), self.position))
    }
}

// ── dates ──────────────────────────────────────

static DATE_TIME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(\d{1,})-(\d{2})-(\d{2}) (\d{2}):(\d{2}):(\d{2})(\.\d{1,})?.*?( BC)?$").unwrap()
});
static DATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\d{1,})-(\d{2})-(\d{2})( BC)?$").unwrap());
static TIME_ZONE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([Z+-])(\d{2})?:?(\d{2})?:?(\d{2})?").unwrap());
static INFINITY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^-?infinity$").unwrap());

const MS_PER_DAY: f64 = 86_400_000.0;

/// Days since 1970-01-01 of a proleptic Gregorian date (month 1..12).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `Date.UTC(year, month0, day, h, m, s, ms)` for in-range components.
fn utc_ms(year: i64, month0: i64, day: i64, h: i64, mi: i64, s: i64, ms: f64) -> f64 {
    let days = days_from_civil(year, month0 + 1, 1) + day - 1;
    days as f64 * MS_PER_DAY + ((h * 60 + mi) * 60 + s) as f64 * 1000.0 + ms.trunc()
}

/// `new Date(year, month0, day, h, m, s, ms)`: the process' local time zone.
fn local_ms(year: i64, month0: i64, day: i64, h: i64, mi: i64, s: i64, ms: f64) -> f64 {
    let as_utc = utc_ms(year, month0, day, h, mi, s, ms);
    let Some(naive) = chrono::DateTime::from_timestamp_millis(as_utc as i64).map(|dt| dt.naive_utc()) else {
        return as_utc;
    };
    let offset_ms = |n: chrono::NaiveDateTime| match Local.from_local_datetime(&n) {
        LocalResult::Single(dt) => Some(dt.offset().local_minus_utc()),
        LocalResult::Ambiguous(a, _) => Some(a.offset().local_minus_utc()),
        LocalResult::None => None,
    };
    // A local time skipped by a DST jump is read with the offset before the jump.
    let offset = offset_ms(naive)
        .or_else(|| offset_ms(naive - chrono::Duration::hours(3)))
        .unwrap_or(0);
    as_utc - offset as f64 * 1000.0
}

/// `Date.prototype.toJSON`: ISO string, `null` for an invalid date.
pub fn date_json(ms: f64) -> Value {
    if !ms.is_finite() || ms.abs() > 8.64e15 {
        return Value::Null;
    }
    let ms = ms as i64;
    let days = ms.div_euclid(86_400_000);
    let in_day = ms.rem_euclid(86_400_000);
    let (y, m, d) = civil_from_days(days);
    let (h, mi, s, milli) = (in_day / 3_600_000, in_day / 60_000 % 60, in_day / 1000 % 60, in_day % 1000);
    let year = if (0..=9999).contains(&y) {
        format!("{y:04}")
    } else if y < 0 {
        format!("-{:06}", -y)
    } else {
        format!("+{y:06}")
    };
    Value::String(format!("{year}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{milli:03}Z"))
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn bc_year(year: i64) -> i64 {
    -(year - 1)
}

/// `timeZoneOffset` of postgres-date, in milliseconds.
fn time_zone_offset(iso: &str) -> Option<f64> {
    if iso.ends_with("+00") {
        return Some(0.0);
    }
    let part = iso.split(' ').nth(1)?;
    let zone = TIME_ZONE.captures(part)?;
    if &zone[1] == "Z" {
        return Some(0.0);
    }
    let sign = if &zone[1] == "-" { -1.0 } else { 1.0 };
    let n = |i: usize| zone.get(i).map(|m| parse_int(m.as_str())).unwrap_or(0.0);
    let hours = zone.get(2).map(|m| parse_int(m.as_str())).unwrap_or(f64::NAN);
    Some((hours * 3600.0 + n(3) * 60.0 + n(4)) * sign * 1000.0)
}

/// `postgres-date` then `JSON.stringify`.
pub fn parse_date(iso: &str) -> Value {
    if INFINITY.is_match(iso) {
        // ±Infinity serialises as null.
        return Value::Null;
    }
    let Some(m) = DATE_TIME.captures(iso) else {
        let Some(d) = DATE.captures(iso) else { return Value::Null };
        let mut year = parse_int(&d[1]) as i64;
        if d.get(4).is_some() {
            year = bc_year(year);
        }
        let month0 = parse_int(&d[2]) as i64 - 1;
        let day = parse_int(&d[3]) as i64;
        return date_json(local_ms(year, month0, day, 0, 0, 0, 0.0));
    };
    let mut year = parse_int(&m[1]) as i64;
    if m.get(8).is_some() {
        year = bc_year(year);
    }
    let month0 = parse_int(&m[2]) as i64 - 1;
    let day = parse_int(&m[3]) as i64;
    let (h, mi, s) = (parse_int(&m[4]) as i64, parse_int(&m[5]) as i64, parse_int(&m[6]) as i64);
    let ms = m.get(7).map(|f| 1000.0 * parse_float(f.as_str())).unwrap_or(0.0);
    match time_zone_offset(iso) {
        Some(offset) => date_json(utc_ms(year, month0, day, h, mi, s, ms) - offset),
        None => date_json(local_ms(year, month0, day, h, mi, s, ms)),
    }
}

// ── intervals ──────────────────────────────────

static INTERVAL: LazyLock<Regex> = LazyLock::new(|| {
    let number = r"([+-]?\d+)";
    let parts = [
        format!(r"{number}\s+years?"),
        format!(r"{number}\s+mons?"),
        format!(r"{number}\s+days?"),
        r"([+-])?([\d]*):(\d\d):(\d\d)\.?(\d{1,6})?".to_string(),
    ];
    Regex::new(&parts.iter().map(|p| format!("({p})?")).collect::<Vec<_>>().join(r"\s*")).unwrap()
});

/// `postgres-interval` (own enumerable properties, zeros omitted).
pub fn parse_interval(s: &str) -> Value {
    let mut out = Map::new();
    if s.is_empty() {
        return Value::Object(out);
    }
    let Some(m) = INTERVAL.captures(s) else { return Value::Object(out) };
    let negative = m.get(8).map(|g| g.as_str()) == Some("-");
    let positions = [
        ("years", 2),
        ("months", 4),
        ("days", 6),
        ("hours", 9),
        ("minutes", 10),
        ("seconds", 11),
        ("milliseconds", 12),
    ];
    for (property, pos) in positions {
        let Some(raw) = m.get(pos).map(|g| g.as_str()).filter(|v| !v.is_empty()) else { continue };
        let mut value = if property == "milliseconds" {
            let micro = format!("{raw}{}", &"000000"[raw.len().min(6)..]);
            parse_int(&micro) / 1000.0
        } else {
            parse_int(raw)
        };
        if value == 0.0 || value.is_nan() {
            continue;
        }
        if negative && matches!(property, "hours" | "minutes" | "seconds" | "milliseconds") {
            value = -value;
        }
        out.insert(property.into(), js_num(value));
    }
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn scalars() {
        assert_eq!(parse_text(20, "9007199254740993"), json!("9007199254740993"));
        assert_eq!(parse_text(23, "-42"), json!(-42));
        assert_eq!(parse_text(701, "1.5"), json!(1.5));
        assert_eq!(parse_text(701, "NaN"), Value::Null);
        assert_eq!(parse_text(701, "Infinity"), Value::Null);
        assert_eq!(parse_text(1700, "12.50"), json!("12.50"));
        assert_eq!(parse_text(16, "t"), json!(true));
        assert_eq!(parse_text(16, "f"), json!(false));
        assert_eq!(parse_text(2950, "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11"), json!("a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11"));
        assert_eq!(parse_text(3802, r#"{"a": [1, 2.5, 12345678901234567890]}"#), json!({"a": [1, 2.5, 12345678901234567000.0]}));
        assert_eq!(parse_text(17, "\\x68690a"), json!({"type": "Buffer", "data": [104, 105, 10]}));
        assert_eq!(parse_text(600, "(1.5,2)"), json!({"x": 1.5, "y": 2}));
        assert_eq!(parse_text(718, "<(1,2),3>"), json!({"x": 1, "y": 2, "radius": 3}));
    }

    #[test]
    fn bytea_escape_format() {
        assert_eq!(parse_bytea("ab\\001\\\\c"), vec![b'a', b'b', 1, b'\\', b'c']);
    }

    #[test]
    fn arrays() {
        assert_eq!(parse_text(1007, "{1,2,NULL}"), json!([1, 2, null]));
        assert_eq!(parse_text(1016, "{1,-2}"), json!(["1", "-2"]));
        assert_eq!(parse_text(1009, r#"{a,"b,c","NULL",NULL,"q\"x"}"#), json!(["a", "b,c", "NULL", null, "q\"x"]));
        assert_eq!(parse_text(1007, "{{1,2},{3,4}}"), json!([[1, 2], [3, 4]]));
        assert_eq!(parse_text(1009, "{}"), json!([]));
        assert_eq!(parse_text(1007, "[0:1]={5,6}"), json!([5, 6]));
        assert_eq!(parse_text(3807, r#"{"{\"a\":1}",NULL}"#), json!([{"a": 1}, null]));
        assert_eq!(parse_text(1231, "{1.5,2}"), json!([1.5, 2]));
        // Unregistered array types stay raw text.
        assert_eq!(parse_text(1561, "{1,0}"), json!("{1,0}"));
    }

    #[test]
    fn dates_with_offsets() {
        assert_eq!(parse_text(1184, "2024-01-02 03:04:05.123456+01"), json!("2024-01-02T02:04:05.123Z"));
        assert_eq!(parse_text(1184, "2024-01-02 03:04:05+00"), json!("2024-01-02T03:04:05.000Z"));
        assert_eq!(parse_text(1184, "2024-01-02 03:04:05-05:30"), json!("2024-01-02T08:34:05.000Z"));
        assert_eq!(parse_text(1184, "0044-03-15 10:00:00+00 BC"), json!("-000043-03-15T10:00:00.000Z"));
        assert_eq!(parse_text(1184, "12345-01-01 00:00:00+00"), json!("+012345-01-01T00:00:00.000Z"));
        assert_eq!(parse_text(1184, "infinity"), Value::Null);
        assert_eq!(parse_text(1185, "{\"2024-01-02 03:04:05+00\",NULL}"), json!(["2024-01-02T03:04:05.000Z", null]));
    }

    #[test]
    fn local_dates_follow_the_process_time_zone() {
        let expected = |y, m, d, h| {
            let naive = chrono::NaiveDate::from_ymd_opt(y, m, d).unwrap().and_hms_opt(h, 0, 0).unwrap();
            let dt = Local.from_local_datetime(&naive).earliest().unwrap();
            date_json(dt.timestamp_millis() as f64)
        };
        assert_eq!(parse_text(1082, "2024-06-15"), expected(2024, 6, 15, 0));
        assert_eq!(parse_text(1114, "2024-06-15 13:00:00"), expected(2024, 6, 15, 13));
    }

    #[test]
    fn intervals() {
        assert_eq!(
            parse_text(1186, "1 year 2 mons 3 days 04:05:06.789"),
            json!({"years": 1, "months": 2, "days": 3, "hours": 4, "minutes": 5, "seconds": 6, "milliseconds": 789})
        );
        assert_eq!(parse_text(1186, "-1 days -02:00:00"), json!({"days": -1, "hours": -2}));
        assert_eq!(parse_text(1186, "00:00:00"), json!({}));
        assert_eq!(parse_text(1186, "00:00:00.000123"), json!({"milliseconds": 0.123}));
    }

    #[test]
    fn js_number_parsing() {
        assert_eq!(parse_int("12abc"), 12.0);
        assert!(parse_int("x").is_nan());
        assert_eq!(parse_float("1e+20"), 1e20);
        assert_eq!(parse_float("-Infinity"), f64::NEG_INFINITY);
        assert_eq!(pg_oid_to_type(1184), "timestamptz");
        assert_eq!(pg_oid_to_type(1186), "oid(1186)");
    }
}
