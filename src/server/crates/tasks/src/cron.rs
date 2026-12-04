//! Five-field cron expressions (`minute hour day-of-month month day-of-week`)
//! with `*`, lists, ranges, steps, month/day names and the `@hourly`,
//! `@daily`, `@weekly`, `@monthly`, `@yearly` shortcuts, evaluated in an IANA
//! time zone.
//!
//! As in Vixie cron, when both the day of month and the day of week are
//! restricted a day matching either runs the task. Local times skipped by a
//! daylight-saving change never run; repeated ones run once (the first).

use chrono::{DateTime, Datelike, Duration, LocalResult, NaiveDate, TimeZone, Timelike, Utc};
use chrono_tz::Tz;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cron {
    minutes: u64,
    hours: u32,
    days: u32,
    months: u16,
    weekdays: u8,
    any_day: bool,
    any_weekday: bool,
}

const MONTHS: [&str; 12] = ["JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC"];
const WEEKDAYS: [&str; 7] = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];

fn value(text: &str, names: &[&str], first: u32) -> Result<u32, String> {
    if let Ok(n) = text.parse::<u32>() {
        return Ok(n);
    }
    let upper = text.to_ascii_uppercase();
    names
        .iter()
        .position(|n| *n == upper)
        .map(|i| i as u32 + first)
        .ok_or_else(|| format!("invalid value '{text}'"))
}

/// The bits `min..=max` set by one field.
fn field(text: &str, min: u32, max: u32, names: &[&str], name_base: u32) -> Result<u64, String> {
    let mut bits = 0u64;
    for item in text.split(',') {
        if item.is_empty() {
            return Err("empty list item".into());
        }
        let (range, step) = match item.split_once('/') {
            Some((r, s)) => {
                let step: u32 = s.parse().map_err(|_| format!("invalid step '{s}'"))?;
                if step == 0 {
                    return Err("step must be positive".into());
                }
                (r, Some(step))
            }
            None => (item, None),
        };
        let (lo, hi) = if range == "*" {
            (min, max)
        } else if let Some((a, b)) = range.split_once('-') {
            (value(a, names, name_base)?, value(b, names, name_base)?)
        } else {
            let v = value(range, names, name_base)?;
            // `5/15` means from 5 to the end, every 15.
            (v, if step.is_some() { max } else { v })
        };
        if lo < min || hi > max || lo > hi {
            return Err(format!("'{item}' is out of range {min}-{max}"));
        }
        let mut v = lo;
        while v <= hi {
            bits |= 1 << v;
            v += step.unwrap_or(1);
        }
    }
    Ok(bits)
}

impl Cron {
    pub fn parse(expr: &str) -> Result<Self, String> {
        let expr = expr.trim();
        let expanded = match expr.to_ascii_lowercase().as_str() {
            "@hourly" => "0 * * * *",
            "@daily" | "@midnight" => "0 0 * * *",
            "@weekly" => "0 0 * * 0",
            "@monthly" => "0 0 1 * *",
            "@yearly" | "@annually" => "0 0 1 1 *",
            _ if expr.starts_with('@') => return Err(format!("unknown shortcut '{expr}'")),
            _ => expr,
        };
        let parts: Vec<&str> = expanded.split_whitespace().collect();
        if parts.len() != 5 {
            return Err("a cron expression has 5 fields: minute hour day-of-month month day-of-week".into());
        }
        let minutes = field(parts[0], 0, 59, &[], 0).map_err(|e| format!("minute: {e}"))?;
        let hours = field(parts[1], 0, 23, &[], 0).map_err(|e| format!("hour: {e}"))? as u32;
        let days = field(parts[2], 1, 31, &[], 0).map_err(|e| format!("day of month: {e}"))? as u32;
        let months = field(parts[3], 1, 12, &MONTHS, 1).map_err(|e| format!("month: {e}"))? as u16;
        let mut weekdays = field(parts[4], 0, 7, &WEEKDAYS, 0).map_err(|e| format!("day of week: {e}"))?;
        if weekdays & (1 << 7) != 0 {
            weekdays = (weekdays | 1) & 0x7f;
        }
        let cron = Cron {
            minutes,
            hours,
            days,
            months,
            weekdays: weekdays as u8,
            any_day: parts[2].starts_with('*'),
            any_weekday: parts[4].starts_with('*'),
        };
        if cron.next_after(Utc::now(), Tz::UTC).is_none() {
            return Err("this schedule never runs".into());
        }
        Ok(cron)
    }

    fn day_matches(&self, date: NaiveDate) -> bool {
        let dom = self.days & (1 << date.day()) != 0;
        let dow = self.weekdays & (1 << date.weekday().num_days_from_sunday()) != 0;
        match (self.any_day, self.any_weekday) {
            (true, true) => true,
            (true, false) => dow,
            (false, true) => dom,
            (false, false) => dom || dow,
        }
    }

    /// The first run strictly after `after`, `None` when there is none in the
    /// next five years (`0 0 30 2 *`).
    pub fn next_after(&self, after: DateTime<Utc>, tz: Tz) -> Option<DateTime<Utc>> {
        let local = after.with_timezone(&tz).naive_local();
        let mut t = local.with_second(0)?.with_nanosecond(0)? + Duration::minutes(1);
        let limit = local + Duration::days(5 * 366);
        while t <= limit {
            if self.months & (1 << t.month()) == 0 {
                let (y, m) = if t.month() == 12 { (t.year() + 1, 1) } else { (t.year(), t.month() + 1) };
                t = NaiveDate::from_ymd_opt(y, m, 1)?.and_hms_opt(0, 0, 0)?;
                continue;
            }
            if !self.day_matches(t.date()) {
                t = (t.date() + Duration::days(1)).and_hms_opt(0, 0, 0)?;
                continue;
            }
            if self.hours & (1 << t.hour()) == 0 {
                t = t.with_minute(0)? + Duration::hours(1);
                continue;
            }
            if self.minutes & (1 << t.minute()) == 0 {
                t += Duration::minutes(1);
                continue;
            }
            let instant = match tz.from_local_datetime(&t) {
                LocalResult::Single(x) => Some(x),
                LocalResult::Ambiguous(first, _) => Some(first),
                LocalResult::None => None,
            };
            if let Some(x) = instant.map(|x| x.with_timezone(&Utc)).filter(|x| *x > after) {
                return Some(x);
            }
            t += Duration::minutes(1);
        }
        None
    }

    /// The next `count` runs after `after`.
    pub fn upcoming(&self, after: DateTime<Utc>, tz: Tz, count: usize) -> Vec<DateTime<Utc>> {
        let mut out = Vec::with_capacity(count);
        let mut t = after;
        while out.len() < count {
            match self.next_after(t, tz) {
                Some(n) => {
                    out.push(n);
                    t = n;
                }
                None => break,
            }
        }
        out
    }
}

/// An IANA time zone name (`Europe/Paris`, `UTC`).
pub fn parse_timezone(name: &str) -> Result<Tz, String> {
    name.trim().parse::<Tz>().map_err(|_| format!("unknown time zone '{name}'"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDateTime;

    fn utc(s: &str) -> DateTime<Utc> {
        NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap().and_utc()
    }

    fn next(expr: &str, after: &str) -> String {
        let c = Cron::parse(expr).unwrap();
        c.next_after(utc(after), Tz::UTC).unwrap().format("%Y-%m-%d %H:%M").to_string()
    }

    #[test]
    fn parses_fields() {
        assert!(Cron::parse("* * * * *").is_ok());
        assert!(Cron::parse("*/15 0-6,22 1,15 JAN-mar mon-fri").is_ok());
        assert!(Cron::parse("@daily").is_ok());
        for bad in ["", "* * * *", "60 * * * *", "* 24 * * *", "* * 0 * *", "* * * 13 *", "* * * * 8", "*/0 * * * *", "5-1 * * * *", "a * * * *", "@sometimes", "0 0 30 2 *", "1,,2 * * * *"] {
            assert!(Cron::parse(bad).is_err(), "{bad} should be refused");
        }
    }

    #[test]
    fn next_runs() {
        assert_eq!(next("* * * * *", "2026-03-01 10:00"), "2026-03-01 10:01");
        assert_eq!(next("0 2 * * *", "2026-03-01 10:00"), "2026-03-02 02:00");
        assert_eq!(next("0 2 * * *", "2026-03-01 01:59"), "2026-03-01 02:00");
        assert_eq!(next("@hourly", "2026-03-01 10:00"), "2026-03-01 11:00");
        assert_eq!(next("*/20 * * * *", "2026-03-01 10:41"), "2026-03-01 11:00");
        assert_eq!(next("5/20 * * * *", "2026-03-01 10:26"), "2026-03-01 10:45");
        // 2026-03-01 is a Sunday.
        assert_eq!(next("30 8 * * 1", "2026-03-01 10:00"), "2026-03-02 08:30");
        assert_eq!(next("0 0 * * 7", "2026-03-02 00:00"), "2026-03-08 00:00");
        assert_eq!(next("@monthly", "2026-12-15 00:00"), "2027-01-01 00:00");
        assert_eq!(next("0 0 29 2 *", "2026-03-01 00:00"), "2028-02-29 00:00");
        assert_eq!(next("0 12 31 * *", "2026-04-01 00:00"), "2026-05-31 12:00");
        // Day of month OR day of week when both are restricted: the 10th or a Monday.
        assert_eq!(next("0 0 10 * 1", "2026-03-03 00:00"), "2026-03-09 00:00");
        assert_eq!(next("0 0 10 * 1", "2026-03-09 00:00"), "2026-03-10 00:00");
    }

    #[test]
    fn time_zones_and_daylight_saving() {
        let paris = parse_timezone("Europe/Paris").unwrap();
        assert!(parse_timezone("Mars/Olympus").is_err());
        let c = Cron::parse("0 2 * * *").unwrap();
        // Winter: Paris is UTC+1.
        assert_eq!(c.next_after(utc("2026-01-10 12:00"), paris), Some(utc("2026-01-11 01:00")));
        // 2026-03-29 02:00 does not exist in Paris: that day is skipped.
        assert_eq!(c.next_after(utc("2026-03-28 12:00"), paris), Some(utc("2026-03-30 00:00")));
        // 2026-10-25 02:30 happens twice: one run, the first.
        let c = Cron::parse("30 2 * * *").unwrap();
        let first = c.next_after(utc("2026-10-24 12:00"), paris).unwrap();
        assert_eq!(first, utc("2026-10-25 00:30"));
        assert_eq!(c.next_after(first, paris), Some(utc("2026-10-26 01:30")));
    }

    #[test]
    fn upcoming_runs() {
        let c = Cron::parse("0 */6 * * *").unwrap();
        let runs = c.upcoming(utc("2026-03-01 05:00"), Tz::UTC, 3);
        assert_eq!(runs, vec![utc("2026-03-01 06:00"), utc("2026-03-01 12:00"), utc("2026-03-01 18:00")]);
    }
}
