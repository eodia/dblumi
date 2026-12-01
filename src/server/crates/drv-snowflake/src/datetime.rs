//! `SfTimestamp` of snowflake-sdk: epoch seconds + nanoseconds rendered with
//! a Snowflake output format (`DATE_OUTPUT_FORMAT`, `TIMESTAMP_*_OUTPUT_FORMAT`,
//! `TIME_OUTPUT_FORMAT`) through moment / moment-timezone.

use chrono::{DateTime, Datelike, NaiveDateTime, Offset, TimeZone, Timelike, Utc};

/// The `timezone` argument of `new SfTimestamp(…)`.
#[derive(Clone, Debug, PartialEq)]
pub enum Zone {
    /// A zone name (`'UTC'`, the session `TIMEZONE` parameter).
    Named(String),
    /// `moment.utcOffset(n)`: minutes, or hours when |n| < 16 (moment's rule).
    Offset(i64),
}

#[derive(Clone, Debug)]
pub struct SfTimestamp {
    pub epoch_seconds: i64,
    pub nano_seconds: i64,
    pub scale: u32,
    pub zone: Zone,
    pub format: String,
}

/// Formatting tags in the order snowflake-sdk tries them (`formatTagsMap`).
const TAGS: [&str; 18] = [
    "YYYY", "YY", "MM", "MON", "DD", "DY", "HH24", "HH12", "HH", "AM", "PM", "MI", "SS", "TZH:TZM", "TZHTZM", "TZH",
    "TZM", "FF",
];
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/// moment's `zeroFill(n, len)`.
fn zero_fill(n: i64, len: usize) -> String {
    let sign = if n < 0 { "-" } else { "" };
    format!("{sign}{:0>len$}", n.unsigned_abs())
}

fn offset_text(minutes: i64, sep: &str) -> String {
    let sign = if minutes < 0 { '-' } else { '+' };
    let m = minutes.abs();
    format!("{sign}{}{sep}{}", zero_fill(m / 60, 2), zero_fill(m % 60, 2))
}

impl SfTimestamp {
    /// What the JS `Date` holds: moment truncates nanoseconds to milliseconds.
    pub fn epoch_ms(&self) -> i64 {
        self.epoch_seconds * 1000 + self.nano_seconds / 1_000_000
    }

    /// UTC offset in seconds at this instant (moment's `utcOffset()`).
    fn offset_seconds(&self) -> i64 {
        match &self.zone {
            Zone::Offset(n) => {
                let minutes = if n.abs() < 16 { n * 60 } else { *n };
                minutes * 60
            }
            Zone::Named(name) => {
                let Ok(tz) = name.parse::<chrono_tz::Tz>() else { return 0 };
                let Some(utc) = DateTime::<Utc>::from_timestamp_millis(self.epoch_ms()) else { return 0 };
                i64::from(tz.offset_from_utc_datetime(&utc.naive_utc()).fix().local_minus_utc())
            }
        }
    }

    /// `SfTimestamp.prototype.toString`.
    pub fn to_text(&self) -> String {
        let offset = self.offset_seconds();
        let Some(local) = DateTime::<Utc>::from_timestamp_millis(self.epoch_ms() + offset * 1000)
            .map(|d| d.naive_utc())
        else {
            return "Invalid date".into();
        };
        if self.format.is_empty() {
            return default_format(&local, offset);
        }
        let minutes = offset.div_euclid(60);
        let chars: Vec<char> = self.format.chars().collect();
        let upper: Vec<char> = chars.iter().map(|c| c.to_ascii_uppercase()).collect();
        let mut scale = self.scale as i64;
        let mut out = String::new();
        let mut pos = 0;
        while pos < chars.len() {
            let Some(tag) = TAGS.iter().find(|t| {
                let t: Vec<char> = t.chars().collect();
                upper[pos..].starts_with(&t)
            }) else {
                out.push(chars[pos]);
                pos += 1;
                continue;
            };
            let hour = i64::from(local.hour());
            match *tag {
                "YYYY" => out += &zero_fill(i64::from(local.year()), 4),
                "YY" => out += &zero_fill(i64::from(local.year() % 100), 2),
                "MM" => out += &zero_fill(i64::from(local.month()), 2),
                "MON" => out += MONTHS[local.month0() as usize],
                "DD" => out += &zero_fill(i64::from(local.day()), 2),
                "DY" => out += DAYS[local.weekday().num_days_from_sunday() as usize],
                "HH24" | "HH" => out += &zero_fill(hour, 2),
                "HH12" => out += &zero_fill(if hour % 12 == 0 { 12 } else { hour % 12 }, 2),
                "AM" | "PM" => out += if hour < 12 { "AM" } else { "PM" },
                "MI" => out += &zero_fill(i64::from(local.minute()), 2),
                "SS" => out += &zero_fill(i64::from(local.second()), 2),
                "TZH:TZM" => out += &offset_text(minutes, ":"),
                "TZHTZM" => out += &offset_text(minutes, ""),
                "TZH" => out += &offset_text(minutes, "")[..3],
                "TZM" => out += &offset_text(minutes, "")[3..],
                _ => {
                    // FF, optionally followed by a digit that overrides the scale.
                    if let Some(d) = chars.get(pos + 2).and_then(|c| c.to_digit(10)) {
                        scale = i64::from(d);
                        pos += 1;
                    }
                    if scale > 0 {
                        let scaled = self.nano_seconds.div_euclid(10_i64.pow(9 - scale as u32));
                        let padded = format!("00000000{scaled}");
                        out += &padded[padded.len().saturating_sub(scale as usize)..];
                    }
                }
            }
            pos += tag.len();
        }
        out
    }
}

/// `moment.format('')`: `YYYY-MM-DDTHH:mm:ssZ`, with a literal `Z` in UTC.
fn default_format(local: &NaiveDateTime, offset: i64) -> String {
    let zone = if offset == 0 { "Z".to_string() } else { offset_text(offset.div_euclid(60), ":") };
    format!(
        "{}-{}-{}T{}:{}:{}{zone}",
        zero_fill(i64::from(local.year()), 4),
        zero_fill(i64::from(local.month()), 2),
        zero_fill(i64::from(local.day()), 2),
        zero_fill(i64::from(local.hour()), 2),
        zero_fill(i64::from(local.minute()), 2),
        zero_fill(i64::from(local.second()), 2),
    )
}

/// `Date.prototype.toISOString`.
pub fn iso_string(epoch_ms: i64) -> String {
    let Some(d) = DateTime::<Utc>::from_timestamp_millis(epoch_ms) else {
        return "Invalid Date".into();
    };
    let y = d.year();
    let year = if (0..=9999).contains(&y) {
        format!("{y:04}")
    } else {
        format!("{}{:06}", if y < 0 { '-' } else { '+' }, y.unsigned_abs())
    };
    format!("{year}-{}", d.format("%m-%dT%H:%M:%S%.3fZ"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts(secs: i64, nanos: i64, scale: u32, zone: Zone, format: &str) -> String {
        SfTimestamp { epoch_seconds: secs, nano_seconds: nanos, scale, zone, format: format.into() }.to_text()
    }

    #[test]
    fn formats_with_snowflake_output_formats() {
        let utc = || Zone::Named("UTC".into());
        assert_eq!(ts(19_723 * 86_400, 0, 0, utc(), "YYYY-MM-DD"), "2024-01-01");
        assert_eq!(
            ts(1_700_000_000, 123_456_789, 9, utc(), "YYYY-MM-DD HH24:MI:SS.FF3"),
            "2023-11-14 22:13:20.123"
        );
        assert_eq!(ts(1_700_000_000, 123_456_789, 9, utc(), "HH24:MI:SS.FF"), "22:13:20.123456789");
        assert_eq!(ts(1_700_000_000, 5_000_000, 3, utc(), "HH24:MI:SS.FF0"), "22:13:20.");
        assert_eq!(ts(1_700_000_000, 0, 0, utc(), "DY DD MON YY HH12:MI AM"), "Tue 14 Nov 23 10:13 PM");
        assert_eq!(ts(1_700_000_000, 0, 0, Zone::Offset(120), "HH24:MI TZHTZM|TZH:TZM|TZH|TZM"), "00:13 +0200|+02:00|+02|00");
        assert_eq!(ts(1_700_000_000, 0, 0, Zone::Offset(-330), "HH24:MI TZHTZM"), "16:43 -0530");
        // moment reads small offsets as hours
        assert_eq!(ts(1_700_000_000, 0, 0, Zone::Offset(2), "HH24 TZHTZM"), "00 +0200");
        assert_eq!(
            ts(1_700_000_000, 0, 0, Zone::Named("Europe/Paris".into()), "YYYY-MM-DD HH24:MI:SS TZHTZM"),
            "2023-11-14 23:13:20 +0100"
        );
        assert_eq!(ts(1_700_000_000, 0, 0, utc(), ""), "2023-11-14T22:13:20Z");
        assert_eq!(ts(-1, 0, 0, utc(), "YYYY-MM-DD HH24:MI:SS"), "1969-12-31 23:59:59");
    }

    #[test]
    fn renders_iso_strings_like_javascript() {
        assert_eq!(iso_string(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso_string(1_700_000_000_123), "2023-11-14T22:13:20.123Z");
    }
}
