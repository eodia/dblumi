//! Row values as mysql2 renders them with its default options (text protocol,
//! `typeCast: true`, `supportBigNumbers: false`, `decimalNumbers: false`,
//! `dateStrings: false`, `jsonStrings: false`, `timezone: 'local'`), then
//! `JSON.stringify` — see `readCodeFor` in mysql2's `lib/parsers/text_parser.js`
//! and the parsers of `lib/packets/packet.js`:
//!
//! | MySQL type | mysql2 value | JSON |
//! |---|---|---|
//! | TINYINT…INT, MEDIUMINT, YEAR | `parseIntNoBigCheck` | number |
//! | BIGINT | `parseInt(len, false)`: `Number(s)` from 14 chars | number (rounded beyond 2^53) |
//! | FLOAT, DOUBLE | `parseFloat` | number |
//! | DECIMAL | string | `"12.50"` |
//! | DATE | `new Date(y, m - 1, d)` (local midnight) | ISO string in UTC |
//! | DATETIME, TIMESTAMP | `new Date("YYYY-MM-DD HH:MM:SS[.f]")` (local time) | ISO string in UTC, `null` if invalid (zero dates) |
//! | TIME | string | `"12:34:56"` |
//! | JSON | `JSON.parse` | the document |
//! | GEOMETRY | `parseGeometryValue` | `{x, y}` / nested arrays |
//! | VECTOR | `parseVector` (float32 list) | array of numbers |
//! | anything else with the binary charset (63): BLOB, BINARY, VARBINARY, BIT | Buffer | `{"type":"Buffer","data":[…]}` |
//! | anything else (CHAR, VARCHAR, TEXT, ENUM, SET…) | string | string |
//!
//! "local" is the timezone of the server process (`TZ`), like Node: the Rust
//! server must run with the same `TZ` as the Node API did to send the same
//! instants (Docker images default to UTC). Local times are resolved like V8:
//! an ambiguous time (DST fall-back) takes the earlier instant, a time inside a
//! DST gap is read with the offset in force before the gap.

use chrono::{Duration, LocalResult, NaiveDate, NaiveDateTime, Offset, TimeZone};
use dblumi_driver::value::{buffer_json, js_num, js_to_number};
use dblumi_driver::DriverError;
use serde_json::{Map, Value};

/// MySQL column type codes (`String(field.type)` is the column `dataType`).
pub mod types {
    pub const DECIMAL: u8 = 0;
    pub const TINY: u8 = 1;
    pub const SHORT: u8 = 2;
    pub const LONG: u8 = 3;
    pub const FLOAT: u8 = 4;
    pub const DOUBLE: u8 = 5;
    pub const NULL: u8 = 6;
    pub const TIMESTAMP: u8 = 7;
    pub const LONGLONG: u8 = 8;
    pub const INT24: u8 = 9;
    pub const DATE: u8 = 10;
    pub const TIME: u8 = 11;
    pub const DATETIME: u8 = 12;
    pub const YEAR: u8 = 13;
    pub const VARCHAR: u8 = 15;
    pub const BIT: u8 = 16;
    pub const VECTOR: u8 = 242;
    pub const JSON: u8 = 245;
    pub const NEWDECIMAL: u8 = 246;
    pub const BLOB: u8 = 252;
    pub const VAR_STRING: u8 = 253;
    pub const STRING: u8 = 254;
    pub const GEOMETRY: u8 = 255;
}

/// The `binary` character set: such columns are read as Buffers.
pub const BINARY_CHARSET: u16 = 63;

const MS_PER_DAY: i64 = 86_400_000;
/// `TimeClip`: ±8.64e15 ms around the epoch.
const MAX_TIME: f64 = 8.64e15;

/// One text-protocol value (`raw` is `None` for SQL NULL) as mysql2 renders it.
pub fn convert<Tz: TimeZone>(column_type: u8, charset: u16, raw: Option<&[u8]>, tz: &Tz) -> Result<Value, DriverError> {
    use types::*;
    if column_type == VECTOR {
        // `readLengthCodedNumber()` of a NULL is null, so the loop never runs: `[]`.
        return Ok(Value::Array(raw.map(parse_vector).unwrap_or_default()));
    }
    let Some(bytes) = raw else { return Ok(Value::Null) };
    Ok(match column_type {
        TINY | SHORT | LONG | INT24 | YEAR => js_num(parse_int_no_big_check(bytes)),
        LONGLONG => js_num(parse_int(bytes)),
        FLOAT | DOUBLE => js_num(parse_float(bytes)),
        // `readLengthCodedNumber()` on a value: never sent by servers for NULL columns.
        NULL => Value::Null,
        DECIMAL | NEWDECIMAL | TIME => Value::String(String::from_utf8_lossy(bytes).into_owned()),
        DATE => date_json(parse_date(bytes, tz)),
        DATETIME | TIMESTAMP => date_json(parse_date_time(&latin1(bytes), tz)),
        GEOMETRY => parse_geometry(bytes),
        JSON => {
            let text = String::from_utf8_lossy(bytes);
            let doc: Value = serde_json::from_str(&text).map_err(|e| DriverError::new(json_parse_message(&text, &e)))?;
            normalize_json(doc)
        }
        _ if charset == BINARY_CHARSET => buffer_json(bytes),
        _ => Value::String(String::from_utf8_lossy(bytes).into_owned()),
    })
}

fn json_parse_message(text: &str, e: &serde_json::Error) -> String {
    let short: String = text.chars().take(32).collect();
    format!("Unexpected token in JSON \"{short}\": {e}")
}

/// A JSON document as `JSON.parse` returns it: every number is a JS double.
pub fn normalize_json(v: Value) -> Value {
    match v {
        Value::Number(n) => js_num(n.as_f64().unwrap_or(f64::NAN)),
        Value::Array(a) => Value::Array(a.into_iter().map(normalize_json).collect()),
        Value::Object(o) => Value::Object(o.into_iter().map(|(k, v)| (k, normalize_json(v))).collect::<Map<_, _>>()),
        other => other,
    }
}

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| b as char).collect()
}

/// `parseIntNoBigCheck`: digits accumulated in a double, no validation.
pub fn parse_int_no_big_check(bytes: &[u8]) -> f64 {
    if bytes.is_empty() {
        return 0.0;
    }
    let mut i = 0;
    let mut sign = 1.0;
    if bytes[0] == b'-' {
        i += 1;
        sign = -1.0;
    }
    if bytes.get(i) == Some(&b'+') {
        i += 1;
    }
    let mut result = 0.0f64;
    for &b in &bytes[i..] {
        result = result * 10.0 + (f64::from(b) - 48.0);
    }
    result * sign
}

/// `parseInt(len, supportBigNumbers = false)` (BIGINT).
pub fn parse_int(bytes: &[u8]) -> f64 {
    if bytes.len() >= 14 {
        return js_to_number(&Value::String(latin1(bytes)));
    }
    parse_int_no_big_check(bytes)
}

/// `parseFloat(len)` (FLOAT, DOUBLE): short values are accumulated digit by
/// digit and divided by a power of ten, long ones and exponents use `parseFloat`.
pub fn parse_float(bytes: &[u8]) -> f64 {
    if bytes.is_empty() {
        return 0.0;
    }
    if bytes.len() > 17 {
        return js_parse_float(&String::from_utf8_lossy(bytes));
    }
    let mut i = 0;
    let mut result = 0.0f64;
    let mut factor = 1.0f64;
    let mut past_dot = false;
    if bytes[0] == b'-' {
        i += 1;
        factor = -1.0;
    }
    if bytes.get(i) == Some(&b'+') {
        i += 1;
    }
    while i < bytes.len() {
        let c = bytes[i];
        if c == b'.' {
            past_dot = true;
        } else if c == b'e' || c == b'E' {
            return js_parse_float(&String::from_utf8_lossy(bytes));
        } else {
            result = result * 10.0 + (f64::from(c) - 48.0);
            if past_dot {
                factor *= 10.0;
            }
        }
        i += 1;
    }
    result / factor
}

/// `Number.parseFloat`: the longest numeric prefix, NaN when there is none.
fn js_parse_float(s: &str) -> f64 {
    let t = s.trim_start();
    for prefix in ["Infinity", "+Infinity"] {
        if t.starts_with(prefix) {
            return f64::INFINITY;
        }
    }
    if t.starts_with("-Infinity") {
        return f64::NEG_INFINITY;
    }
    let b = t.as_bytes();
    let mut end = 0;
    if matches!(b.first(), Some(b'+' | b'-')) {
        end = 1;
    }
    let digits_start = end;
    while end < b.len() && b[end].is_ascii_digit() {
        end += 1;
    }
    if end < b.len() && b[end] == b'.' {
        end += 1;
        while end < b.len() && b[end].is_ascii_digit() {
            end += 1;
        }
    }
    if end == digits_start || (end == digits_start + 1 && b[digits_start] == b'.') {
        return f64::NAN;
    }
    if end < b.len() && (b[end] == b'e' || b[end] == b'E') {
        let mut e = end + 1;
        if e < b.len() && matches!(b[e], b'+' | b'-') {
            e += 1;
        }
        let exp_digits = e;
        while e < b.len() && b[e].is_ascii_digit() {
            e += 1;
        }
        if e > exp_digits {
            end = e;
        }
    }
    t[..end].parse::<f64>().unwrap_or(f64::NAN)
}

/// Days from 1970-01-01 to a proleptic Gregorian date (month 1-12).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// `MakeDate(MakeDay(year, month0, day), MakeTime(h, min, s, ms))`: months and
/// days overflow into the next ones like in JS.
pub fn make_local_ms(year: i64, month0: i64, day: i64, h: i64, mi: i64, s: i64, ms: i64) -> i64 {
    let ym = year + month0.div_euclid(12);
    let mn = month0.rem_euclid(12);
    let days = days_from_civil(ym, mn + 1, 1) + day - 1;
    days * MS_PER_DAY + h * 3_600_000 + mi * 60_000 + s * 1000 + ms
}

/// `UTC(localTime)` as V8 computes it: the earlier instant of an ambiguous
/// local time, the pre-transition offset inside a gap. `None` = Invalid Date.
pub fn local_to_utc_ms<Tz: TimeZone>(local_ms: i64, tz: &Tz) -> Option<i64> {
    if (local_ms as f64).abs() > MAX_TIME + MS_PER_DAY as f64 {
        return None;
    }
    let epoch = NaiveDate::from_ymd_opt(1970, 1, 1)?.and_hms_opt(0, 0, 0)?;
    let naive: NaiveDateTime = epoch.checked_add_signed(Duration::milliseconds(local_ms))?;
    let offset_secs = |r: LocalResult<Tz::Offset>| -> Option<i64> {
        match r {
            LocalResult::Single(o) => Some(i64::from(o.fix().local_minus_utc())),
            LocalResult::Ambiguous(a, b) => {
                // Earlier instant = larger offset.
                Some(i64::from(a.fix().local_minus_utc().max(b.fix().local_minus_utc())))
            }
            LocalResult::None => None,
        }
    };
    let offset = match offset_secs(tz.offset_from_local_datetime(&naive)) {
        Some(o) => o,
        None => (1..=48)
            .find_map(|half_hours| {
                let before = naive.checked_sub_signed(Duration::minutes(30 * half_hours))?;
                offset_secs(tz.offset_from_local_datetime(&before))
            })
            .unwrap_or(0),
    };
    let utc = local_ms - offset * 1000;
    ((utc as f64).abs() <= MAX_TIME).then_some(utc)
}

/// `Date#toISOString()` of a time value.
pub fn iso_string(utc_ms: i64) -> String {
    let days = utc_ms.div_euclid(MS_PER_DAY);
    let rem = utc_ms.rem_euclid(MS_PER_DAY);
    let (y, m, d) = civil_from_days(days);
    let (h, mi, s, ms) = (rem / 3_600_000, rem / 60_000 % 60, rem / 1000 % 60, rem % 1000);
    let year = if (0..=9999).contains(&y) {
        format!("{y:04}")
    } else if y < 0 {
        format!("-{:06}", -y)
    } else {
        format!("+{y:06}")
    };
    format!("{year}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{ms:03}Z")
}

fn date_json(utc_ms: Option<i64>) -> Value {
    utc_ms.map(|t| Value::String(iso_string(t))).unwrap_or(Value::Null)
}

/// `parseDate('local')`: `new Date(y, m - 1, d)` from `YYYY-MM-DD`. Years
/// 0-99 are 1900-1999 (Date constructor rule): `0000-00-00` is 1899-11-30.
pub fn parse_date<Tz: TimeZone>(bytes: &[u8], tz: &Tz) -> Option<i64> {
    if bytes.len() != 10 {
        return None;
    }
    let num = |r: std::ops::Range<usize>| parse_int_no_big_check(&bytes[r]) as i64;
    let (mut y, m, d) = (num(0..4), num(5..7), num(8..10));
    if (0..=99).contains(&y) {
        y += 1900;
    }
    local_to_utc_ms(make_local_ms(y, m - 1, d, 0, 0, 0, 0), tz)
}

/// `new Date("YYYY-MM-DD HH:MM[:SS[.fff…]]")` as V8's legacy parser reads it:
/// local time, years 0-49 → 20xx and 50-99 → 19xx, day 1-31 (overflowing into
/// the next month), `24:00:00` is the next midnight, milliseconds truncated.
/// Anything else (zero dates…) is an Invalid Date.
pub fn parse_date_time<Tz: TimeZone>(s: &str, tz: &Tz) -> Option<i64> {
    let b = s.as_bytes();
    let digits = |r: std::ops::Range<usize>| -> Option<i64> {
        let part = b.get(r)?;
        part.iter().all(u8::is_ascii_digit).then(|| part.iter().fold(0i64, |acc, d| acc * 10 + i64::from(d - b'0')))
    };
    if b.len() < 16 || b[4] != b'-' || b[7] != b'-' || b[10] != b' ' || b[13] != b':' {
        return None;
    }
    let (mut y, m, d, h, mi) = (digits(0..4)?, digits(5..7)?, digits(8..10)?, digits(11..13)?, digits(14..16)?);
    let mut sec = 0;
    let mut ms = 0;
    let rest = &b[16..];
    if !rest.is_empty() {
        if rest[0] != b':' {
            return None;
        }
        sec = digits(17..19)?;
        let frac = &b[19..];
        if !frac.is_empty() {
            if frac[0] != b'.' || frac.len() < 2 || !frac[1..].iter().all(u8::is_ascii_digit) {
                return None;
            }
            let mut padded: Vec<u8> = frac[1..].iter().take(3).copied().collect();
            padded.resize(3, b'0');
            ms = padded.iter().fold(0i64, |acc, d| acc * 10 + i64::from(d - b'0'));
        }
    }
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || mi > 59 || sec > 59 {
        return None;
    }
    if h > 24 || (h == 24 && (mi > 0 || sec > 0 || ms > 0)) {
        return None;
    }
    if y < 50 {
        y += 2000;
    } else if y < 100 {
        y += 1900;
    }
    local_to_utc_ms(make_local_ms(y, m - 1, d, h, mi, sec, ms), tz)
}

/// `parseGeometryValue`: the WKB after the 4-byte SRID.
pub fn parse_geometry(buffer: &[u8]) -> Value {
    if buffer.is_empty() {
        return Value::Null;
    }
    let mut offset = 4usize;
    parse_wkb(buffer, &mut offset)
}

fn parse_wkb(buf: &[u8], offset: &mut usize) -> Value {
    let len = buf.len();
    if *offset + 5 > len {
        return Value::Null;
    }
    let le = buf[*offset] != 0;
    *offset += 1;
    let u32_at = |o: usize| -> u32 {
        let a = [buf[o], buf[o + 1], buf[o + 2], buf[o + 3]];
        if le { u32::from_le_bytes(a) } else { u32::from_be_bytes(a) }
    };
    let f64_at = |o: usize| -> f64 {
        let mut a = [0u8; 8];
        a.copy_from_slice(&buf[o..o + 8]);
        if le { f64::from_le_bytes(a) } else { f64::from_be_bytes(a) }
    };
    let point = |o: &mut usize| -> Value {
        let x = f64_at(*o);
        let y = f64_at(*o + 8);
        *o += 16;
        let mut m = Map::new();
        m.insert("x".into(), js_num(x));
        m.insert("y".into(), js_num(y));
        Value::Object(m)
    };
    let wkb_type = u32_at(*offset);
    *offset += 4;
    match wkb_type {
        1 => {
            if *offset + 16 > len {
                return Value::Null;
            }
            point(offset)
        }
        2 => {
            if *offset + 4 > len {
                return Value::Null;
            }
            let n = u32_at(*offset) as usize;
            *offset += 4;
            if n as f64 > (len - *offset) as f64 / 16.0 {
                return Value::Null;
            }
            let mut out = Vec::new();
            for _ in 0..n {
                if *offset + 16 > len {
                    break;
                }
                out.push(point(offset));
            }
            Value::Array(out)
        }
        3 => {
            if *offset + 4 > len {
                return Value::Null;
            }
            let rings = u32_at(*offset) as usize;
            *offset += 4;
            if rings as f64 > (len - *offset) as f64 / 4.0 {
                return Value::Null;
            }
            let mut out = Vec::new();
            for _ in 0..rings {
                if *offset + 4 > len {
                    break;
                }
                let n = u32_at(*offset) as usize;
                *offset += 4;
                let mut line = Vec::new();
                for _ in 0..n {
                    if *offset + 16 > len {
                        break;
                    }
                    line.push(point(offset));
                }
                out.push(Value::Array(line));
            }
            Value::Array(out)
        }
        4..=7 => {
            if *offset + 4 > len {
                return Value::Null;
            }
            let n = u32_at(*offset) as usize;
            *offset += 4;
            if n as f64 > (len - *offset) as f64 / 9.0 {
                return Value::Null;
            }
            Value::Array((0..n).map(|_| parse_wkb(buf, offset)).collect())
        }
        _ => Value::Null,
    }
}

/// `parseVector`: little-endian float32 values.
pub fn parse_vector(bytes: &[u8]) -> Vec<Value> {
    bytes.as_chunks::<4>().0.iter().map(|c| js_num(f64::from(f32::from_le_bytes(*c)))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{FixedOffset, Utc};
    use serde_json::json;

    fn conv(t: u8, cs: u16, raw: &str) -> Value {
        convert(t, cs, Some(raw.as_bytes()), &Utc).unwrap()
    }

    #[test]
    fn numbers() {
        assert_eq!(conv(types::LONG, 63, "-42"), json!(-42));
        assert_eq!(conv(types::YEAR, 63, "2024"), json!(2024));
        assert_eq!(conv(types::TINY, 63, "007"), json!(7));
        assert_eq!(conv(types::LONGLONG, 63, "9007199254740993").to_string(), json!(9007199254740992.0f64).to_string());
        assert_eq!(conv(types::LONGLONG, 63, "123"), json!(123));
        assert_eq!(conv(types::DOUBLE, 63, "1.5"), json!(1.5));
        assert_eq!(conv(types::DOUBLE, 63, "0.1"), json!(0.1));
        assert_eq!(conv(types::DOUBLE, 63, "-2.50"), json!(-2.5));
        assert_eq!(conv(types::DOUBLE, 63, "1e300"), json!(1e300));
        assert_eq!(conv(types::FLOAT, 63, "3"), json!(3));
        assert_eq!(conv(types::NEWDECIMAL, 63, "12.50"), json!("12.50"));
        assert_eq!(convert(types::LONG, 63, None, &Utc).unwrap(), Value::Null);
    }

    #[test]
    fn strings_and_buffers() {
        assert_eq!(conv(types::VAR_STRING, 255, "héllo"), json!("héllo"));
        assert_eq!(conv(types::BLOB, 63, "hi"), json!({"type":"Buffer","data":[104,105]}));
        assert_eq!(conv(types::BLOB, 33, "text"), json!("text"));
        assert_eq!(convert(types::BIT, 63, Some(&[1]), &Utc).unwrap(), json!({"type":"Buffer","data":[1]}));
        assert_eq!(conv(types::TIME, 63, "-12:34:56"), json!("-12:34:56"));
    }

    #[test]
    fn json_columns_are_parsed_as_js_numbers() {
        assert_eq!(conv(types::JSON, 63, r#"{"a": 1.0, "b": [9007199254740993, "x"], "c": null}"#).to_string(),
            r#"{"a":1,"b":[9007199254740992.0,"x"],"c":null}"#.replace("9007199254740992.0", &json!(9007199254740992.0f64).to_string()));
        assert!(convert(types::JSON, 63, Some(b"{oops"), &Utc).is_err());
    }

    #[test]
    fn dates_in_utc() {
        assert_eq!(conv(types::DATETIME, 63, "2024-01-02 03:04:05"), json!("2024-01-02T03:04:05.000Z"));
        assert_eq!(conv(types::TIMESTAMP, 63, "2024-01-02 03:04:05.123456"), json!("2024-01-02T03:04:05.123Z"));
        assert_eq!(conv(types::DATETIME, 63, "2024-01-02 03:04:05.5"), json!("2024-01-02T03:04:05.500Z"));
        assert_eq!(conv(types::DATETIME, 63, "0000-00-00 00:00:00"), Value::Null);
        assert_eq!(conv(types::DATETIME, 63, "2023-02-31 00:00:00"), json!("2023-03-03T00:00:00.000Z"));
        assert_eq!(conv(types::DATETIME, 63, "0049-03-01 10:00:00"), json!("2049-03-01T10:00:00.000Z"));
        assert_eq!(conv(types::DATETIME, 63, "0050-01-01 00:00:00"), json!("1950-01-01T00:00:00.000Z"));
        assert_eq!(conv(types::DATETIME, 63, "0100-01-01 00:00:00"), json!("0100-01-01T00:00:00.000Z"));
        assert_eq!(conv(types::DATETIME, 63, "2024-01-02 24:00:00"), json!("2024-01-03T00:00:00.000Z"));
        assert_eq!(conv(types::DATETIME, 63, "2024-01-32 00:00:00"), Value::Null);
        assert_eq!(conv(types::DATETIME, 63, "9999-12-31 23:59:59.999999"), json!("9999-12-31T23:59:59.999Z"));
        assert_eq!(conv(types::DATE, 63, "2024-02-29"), json!("2024-02-29T00:00:00.000Z"));
        // new Date(0, -1, 0) and new Date(49, 0, 1): the Date constructor maps 0-99 to 19xx.
        assert_eq!(conv(types::DATE, 63, "0000-00-00"), json!("1899-11-30T00:00:00.000Z"));
        assert_eq!(conv(types::DATE, 63, "0049-01-01"), json!("1949-01-01T00:00:00.000Z"));
        assert_eq!(iso_string(make_local_ms(10000, 0, 1, 0, 0, 0, 0)), "+010000-01-01T00:00:00.000Z");
    }

    #[test]
    fn dates_in_local_time() {
        let paris = FixedOffset::east_opt(3600).unwrap();
        let v = convert(types::DATETIME, 63, Some(b"2024-01-02 03:04:05"), &paris).unwrap();
        assert_eq!(v, json!("2024-01-02T02:04:05.000Z"));
        let v = convert(types::DATE, 63, Some(b"2024-01-02"), &paris).unwrap();
        assert_eq!(v, json!("2024-01-01T23:00:00.000Z"));
    }

    #[test]
    fn geometry_and_vector() {
        let mut wkb = vec![0, 0, 0, 0, 1, 1, 0, 0, 0];
        wkb.extend(1.5f64.to_le_bytes());
        wkb.extend(2.0f64.to_le_bytes());
        assert_eq!(convert(types::GEOMETRY, 63, Some(&wkb), &Utc).unwrap(), json!({"x":1.5,"y":2}));
        let mut line = vec![0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 1];
        line.extend(3.0f64.to_be_bytes());
        line.extend(4.0f64.to_be_bytes());
        assert_eq!(convert(types::GEOMETRY, 63, Some(&line), &Utc).unwrap(), json!([{"x":3,"y":4}]));
        let mut v = Vec::new();
        v.extend(1.0f32.to_le_bytes());
        v.extend(0.5f32.to_le_bytes());
        assert_eq!(convert(types::VECTOR, 63, Some(&v), &Utc).unwrap(), json!([1, 0.5]));
        assert_eq!(convert(types::VECTOR, 63, None, &Utc).unwrap(), json!([]));
    }
}
