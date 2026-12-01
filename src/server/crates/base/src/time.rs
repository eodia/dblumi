//! Dates as the Node API writes them.

use chrono::{DateTime, NaiveDateTime, SecondsFormat, Utc};

/// `new Date().toISOString()`: `2026-01-31T12:34:56.789Z`.
pub fn iso(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub fn now_iso() -> String {
    iso(Utc::now())
}

/// `Date#toUTCString()`, for cookie `Expires`: `Wed, 14 Jun 2017 07:00:00 GMT`.
pub fn utc_string(t: DateTime<Utc>) -> String {
    t.format("%a, %d %b %Y %H:%M:%S GMT").to_string()
}

/// `new Date(text)` for the dates the catalog holds: ISO strings, or SQLite's
/// `datetime('now')` (`YYYY-MM-DD HH:MM:SS`, UTC).
pub fn parse(text: &str) -> Option<DateTime<Utc>> {
    if let Ok(t) = DateTime::parse_from_rfc3339(text) {
        return Some(t.with_timezone(&Utc));
    }
    NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S%.f")
        .or_else(|_| NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f"))
        .ok()
        .map(|t| t.and_utc())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn formats_like_javascript() {
        let t = Utc.with_ymd_and_hms(2017, 6, 14, 7, 0, 0).unwrap();
        assert_eq!(iso(t), "2017-06-14T07:00:00.000Z");
        assert_eq!(utc_string(t), "Wed, 14 Jun 2017 07:00:00 GMT");
        assert_eq!(parse("2017-06-14T07:00:00.000Z"), Some(t));
        assert_eq!(parse("2017-06-14 07:00:00"), Some(t));
    }
}
