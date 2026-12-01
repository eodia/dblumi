//! The bits of the JavaScript `Date` the port needs: `Date.parse` (ISO
//! format plus the common legacy forms V8 accepts), `TimeClip`,
//! `toISOString` and `toString`. The server runs in UTC, so "local time"
//! is UTC.

const MS_PER_DAY: i64 = 86_400_000;
pub const MAX_TIME: f64 = 8.64e15;

/// Days since 1970-01-01 of a proleptic Gregorian date (month 1-12).
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// (year, month 1-12, day) of a day count since 1970-01-01.
pub fn civil_from_days(z: i64) -> (i64, i64, i64) {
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

/// `TimeClip`: `None` is an invalid date.
pub fn time_clip(t: f64) -> Option<i64> {
    if !t.is_finite() || t.abs() > MAX_TIME {
        return None;
    }
    Some(t.trunc() as i64)
}

/// `MakeDate(MakeDay(y, m, d), MakeTime(h, mi, s, ms))` with month 1-based
/// and days that may overflow their month (V8 rolls them over).
fn make_date(y: i64, m: i64, d: i64, h: i64, mi: i64, s: i64, ms: i64) -> Option<i64> {
    let ym = y + (m - 1).div_euclid(12);
    let mn = (m - 1).rem_euclid(12) + 1;
    let days = days_from_civil(ym, mn, 1) + d - 1;
    let t = days as f64 * MS_PER_DAY as f64 + (h * 3_600_000 + mi * 60_000 + s * 1000 + ms) as f64;
    time_clip(t)
}

/// `Date.prototype.toISOString`, `None` for an invalid date.
pub fn to_iso(ms: i64) -> Option<String> {
    if (ms as f64).abs() > MAX_TIME {
        return None;
    }
    let days = ms.div_euclid(MS_PER_DAY);
    let rem = ms.rem_euclid(MS_PER_DAY);
    let (y, m, d) = civil_from_days(days);
    let year = if (0..=9999).contains(&y) {
        format!("{y:04}")
    } else if y < 0 {
        format!("-{:06}", -y)
    } else {
        format!("+{y:06}")
    };
    Some(format!(
        "{year}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z",
        rem / 3_600_000,
        rem / 60_000 % 60,
        rem / 1000 % 60,
        rem % 1000
    ))
}

const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// `String(date)` in a UTC process.
pub fn to_js_string(ms: Option<i64>) -> String {
    let Some(ms) = ms.filter(|ms| (*ms as f64).abs() <= MAX_TIME) else { return "Invalid Date".into() };
    let days = ms.div_euclid(MS_PER_DAY);
    let rem = ms.rem_euclid(MS_PER_DAY);
    let (y, m, d) = civil_from_days(days);
    let wd = (days + 4).rem_euclid(7) as usize;
    let year = if y < 0 { format!("-{:06}", -y) } else { format!("{y:04}") };
    format!(
        "{} {} {d:02} {year} {:02}:{:02}:{:02} GMT+0000 (Coordinated Universal Time)",
        WEEKDAYS[wd],
        MONTHS[(m - 1) as usize],
        rem / 3_600_000,
        rem / 60_000 % 60,
        rem / 1000 % 60
    )
}

/// `Date.parse`.
pub fn parse(s: &str) -> Option<i64> {
    parse_iso(s).unwrap_or_else(|| parse_legacy(s))
}

struct Cur<'a> {
    b: &'a [u8],
    i: usize,
}

impl Cur<'_> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }
    fn eat(&mut self, c: u8) -> bool {
        if self.peek() == Some(c) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn digits(&mut self, n: usize) -> Option<i64> {
        let s = self.b.get(self.i..self.i + n)?;
        if !s.iter().all(u8::is_ascii_digit) {
            return None;
        }
        self.i += n;
        Some(s.iter().fold(0i64, |a, d| a * 10 + i64::from(d - b'0')))
    }
}

/// ES `Date Time String Format`. `None` when the text is not in that format
/// (the legacy parser then tries), `Some(None)` when it is but out of range.
fn parse_iso(s: &str) -> Option<Option<i64>> {
    let mut c = Cur { b: s.as_bytes(), i: 0 };
    let year = match c.peek()? {
        b'+' | b'-' => {
            let neg = c.peek() == Some(b'-');
            c.i += 1;
            let y = c.digits(6)?;
            if neg && y == 0 {
                return Some(None);
            }
            if neg {
                -y
            } else {
                y
            }
        }
        _ => c.digits(4)?,
    };
    let (mut month, mut day) = (1, 1);
    if c.eat(b'-') {
        month = c.digits(2)?;
        if c.eat(b'-') {
            day = c.digits(2)?;
        }
    }
    let (mut h, mut mi, mut sec, mut ms) = (0, 0, 0, 0);
    let mut offset_min: i64 = 0;
    if c.peek() == Some(b'T') || c.peek() == Some(b't') {
        c.i += 1;
        h = c.digits(2)?;
        if !c.eat(b':') {
            return None;
        }
        mi = c.digits(2)?;
        if c.eat(b':') {
            sec = c.digits(2)?;
            if c.eat(b'.') {
                let start = c.i;
                while c.peek().is_some_and(|d| d.is_ascii_digit()) {
                    c.i += 1;
                }
                if c.i == start {
                    return None;
                }
                let frac = &s[start..c.i];
                let three = format!("{frac:0<3}");
                ms = three[..3].parse().ok()?;
            }
        }
        match c.peek() {
            Some(b'Z') | Some(b'z') => c.i += 1,
            Some(sign @ (b'+' | b'-')) => {
                c.i += 1;
                let oh = c.digits(2)?;
                if !c.eat(b':') {
                    return None;
                }
                let om = c.digits(2)?;
                if oh > 23 || om > 59 {
                    return Some(None);
                }
                offset_min = (oh * 60 + om) * if sign == b'-' { -1 } else { 1 };
            }
            _ => {}
        }
    } else if matches!(c.peek(), Some(b'Z') | Some(b'z')) {
        c.i += 1;
    }
    if c.i != c.b.len() {
        return None;
    }
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || h > 24 || mi > 59 || sec > 59 {
        return Some(None);
    }
    if h == 24 && (mi != 0 || sec != 0 || ms != 0) {
        return Some(None);
    }
    Some(make_date(year, month, day, h, mi, sec, ms).and_then(|t| time_clip(t as f64 - (offset_min * 60_000) as f64)))
}

fn month_of(word: &str) -> Option<i64> {
    let w = word.to_ascii_lowercase();
    if w.len() < 3 {
        return None;
    }
    MONTHS.iter().position(|m| w.starts_with(&m.to_ascii_lowercase())).map(|i| i as i64 + 1)
}

/// A reasonable subset of V8's legacy date parser: numeric dates
/// (`2024-01-15 10:00`, `2024/01/15`, `01/15/2024`), month names
/// (`Jan 15 2024`, `15 January 2024`), weekday names, `hh:mm[:ss[.mmm]]`,
/// AM/PM, `Z`/`UTC`/`GMT` and `±hh[:]mm` offsets.
fn parse_legacy(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    let mut i = 0;
    let mut nums: Vec<(i64, usize)> = Vec::new();
    let mut month_name: Option<i64> = None;
    let mut time: Option<(i64, i64, i64, i64)> = None;
    let mut offset: Option<i64> = None;
    let mut pm: Option<bool> = None;
    while i < b.len() {
        let ch = b[i];
        if ch.is_ascii_digit() {
            let start = i;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            let n: i64 = s[start..i].parse().ok()?;
            if i < b.len() && b[i] == b':' && time.is_none() {
                // hh:mm[:ss[.mmm]]
                i += 1;
                let ms_start = i;
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
                let mi: i64 = s.get(ms_start..i)?.parse().ok()?;
                let mut sec = 0;
                let mut ms = 0;
                if i < b.len() && b[i] == b':' {
                    i += 1;
                    let st = i;
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                    sec = s.get(st..i)?.parse().ok()?;
                    if i < b.len() && b[i] == b'.' {
                        i += 1;
                        let st = i;
                        while i < b.len() && b[i].is_ascii_digit() {
                            i += 1;
                        }
                        let frac = s.get(st..i)?;
                        if !frac.is_empty() {
                            ms = format!("{frac:0<3}")[..3].parse().ok()?;
                        }
                    }
                }
                time = Some((n, mi, sec, ms));
            } else {
                nums.push((n, i - start));
            }
        } else if ch.is_ascii_alphabetic() {
            let start = i;
            while i < b.len() && b[i].is_ascii_alphabetic() {
                i += 1;
            }
            let w = &s[start..i];
            let lw = w.to_ascii_lowercase();
            if lw == "am" || lw == "pm" {
                pm = Some(lw == "pm");
            } else if lw == "z" || lw == "utc" || lw == "gmt" || lw == "ut" {
                offset.get_or_insert(0);
            } else if lw == "t" && time.is_none() {
            } else if let Some(m) = month_of(w) {
                month_name = Some(m);
            } else if WEEKDAYS.iter().any(|d| lw.starts_with(&d.to_ascii_lowercase())) {
            } else {
                return None;
            }
        } else if (ch == b'+' || ch == b'-') && time.is_some() && i + 1 < b.len() && b[i + 1].is_ascii_digit() {
            let sign = if ch == b'-' { -1 } else { 1 };
            i += 1;
            let st = i;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            let digits = &s[st..i];
            let (hh, mm): (i64, i64) = if i < b.len() && b[i] == b':' {
                i += 1;
                let st2 = i;
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
                (digits.parse().ok()?, s[st2..i].parse().ok()?)
            } else if digits.len() <= 2 {
                (digits.parse().ok()?, 0)
            } else {
                let v: i64 = digits.parse().ok()?;
                (v / 100, v % 100)
            };
            offset = Some(sign * (hh * 60 + mm));
        } else if matches!(ch, b' ' | b',' | b'-' | b'/' | b'.' | b'(' | b')' | b'\t') {
            if ch == b'(' {
                while i < b.len() && b[i] != b')' {
                    i += 1;
                }
            }
            i += 1;
        } else {
            return None;
        }
    }
    let (y, m, d) = match (month_name, nums.as_slice()) {
        (Some(m), [(a, _), (b, _)]) => {
            if *a > 31 {
                (*a, m, *b)
            } else {
                (*b, m, *a)
            }
        }
        (Some(m), [(a, _)]) => (2001, m, *a),
        (None, [(a, la), (b, _), (c, _)]) => {
            if *la >= 3 || *a > 31 {
                (*a, *b, *c)
            } else {
                (*c, *a, *b)
            }
        }
        _ => return None,
    };
    let y = if (0..50).contains(&y) && nums.iter().all(|(_, l)| *l <= 2) {
        y + 2000
    } else if (50..100).contains(&y) {
        y + 1900
    } else {
        y
    };
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let (mut h, mi, sec, ms) = time.unwrap_or((0, 0, 0, 0));
    if let Some(pm) = pm {
        if h > 12 {
            return None;
        }
        if h == 12 {
            h = 0;
        }
        if pm {
            h += 12;
        }
    }
    if h > 24 || mi > 59 || sec > 59 || (h == 24 && (mi > 0 || sec > 0 || ms > 0)) {
        return None;
    }
    let t = make_date(y, m, d, h, mi, sec, ms)?;
    time_clip(t as f64 - (offset.unwrap_or(0) * 60_000) as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_round_trip() {
        assert_eq!(parse("2024-01-02T03:04:05Z"), Some(1_704_164_645_000));
        assert_eq!(parse("2024-01-01"), Some(1_704_067_200_000));
        assert_eq!(to_iso(0).unwrap(), "1970-01-01T00:00:00.000Z");
        assert_eq!(to_iso(1_704_164_645_123).unwrap(), "2024-01-02T03:04:05.123Z");
        assert_eq!(to_iso(-62_198_755_200_000).unwrap(), "-000001-01-01T00:00:00.000Z");
        assert_eq!(parse("+275760-09-13T00:00:00.000Z"), Some(8_640_000_000_000_000));
        assert_eq!(parse("+275760-09-13T00:00:00.001Z"), None);
        assert_eq!(parse("2024-01-01T10:00:00+02:00"), Some(1_704_067_200_000 + 8 * 3_600_000));
        assert_eq!(parse("2024-01-01T00:00:00.5Z"), Some(1_704_067_200_500));
    }

    #[test]
    fn legacy_and_invalid() {
        assert_eq!(parse("not a date"), None);
        assert_eq!(parse("2024-01-15 10:00:00"), parse("2024-01-15T10:00:00Z"));
        assert_eq!(parse("Jan 15 2024"), parse("2024-01-15"));
        assert_eq!(parse("Tue, 02 Jan 2024 03:04:05 GMT"), parse("2024-01-02T03:04:05Z"));
        assert_eq!(parse("2024-13-01"), None);
        assert_eq!(to_js_string(Some(0)), "Thu Jan 01 1970 00:00:00 GMT+0000 (Coordinated Universal Time)");
    }

    #[test]
    fn clip() {
        assert_eq!(time_clip(1.9), Some(1));
        assert_eq!(time_clip(f64::NAN), None);
        assert_eq!(time_clip(8.64e15 + 1.0), None);
    }
}
