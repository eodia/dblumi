//! Values and column metadata as the `mssql` package (tedious, `useUTC: true`)
//! hands them to lib/mssql.ts, then `cellValue` (Buffers as `0x…` text).
//!
//! | SQL Server type                  | JSON (Node)                                   |
//! |----------------------------------|-----------------------------------------------|
//! | tinyint, smallint, int           | number                                        |
//! | bigint                           | string (tedious reads it as a string)         |
//! | bit                              | boolean                                       |
//! | real, float                      | number (real widened from f32)                |
//! | decimal, numeric                 | number (`value * sign / 10^scale`)            |
//! | money, smallmoney                | number (`/ 10000`)                            |
//! | date, time, datetime*, datetime2, datetimeoffset | ISO string `…T…sssZ` (UTC instant, ms truncated) |
//! | time                             | `1970-01-01T…Z`                               |
//! | uniqueidentifier                 | UPPERCASE string                              |
//! | char/varchar/nchar/nvarchar/text/ntext/xml | string                              |
//! | binary/varbinary/image           | `0x` + UPPERCASE hex                          |

use dblumi_driver::value::js_num;
use serde_json::Value;
use tiberius::{ColumnData, ColumnType};

/// One cell before JSON: dates are kept apart because the dump renders a JS
/// `Date` as `'iso'` but a string as `N'…'`.
#[derive(Clone, Debug, PartialEq)]
pub enum Cell {
    Json(Value),
    Date(String),
}

impl Cell {
    pub fn into_json(self) -> Value {
        match self {
            Cell::Json(v) => v,
            Cell::Date(s) => Value::String(s),
        }
    }

    pub fn as_json(&self) -> Value {
        self.clone().into_json()
    }
}

const DAY_MS: i64 = 86_400_000;
/// `Date.UTC(1900, 0, 1)`.
const EPOCH_1900_MS: i64 = -2_208_988_800_000;
/// Days from 0001-01-01 to 1970-01-01 (tedious: `Date.UTC(2000, 0, days - 730118)`).
const DAYS_0001_TO_1970: i64 = 719_162;
const THREE_AND_A_THIRD: f64 = 3.0 + 1.0 / 3.0;

/// `Date#toISOString()` of a millisecond timestamp, `None` for an invalid date.
pub fn iso_from_ms(ms: i64) -> Option<String> {
    if ms.abs() > 8_640_000_000_000_000 {
        return None;
    }
    let dt = chrono::DateTime::from_timestamp_millis(ms)?;
    use chrono::Datelike;
    let year = dt.year();
    let body = dt.format("-%m-%dT%H:%M:%S%.3fZ");
    Some(if (0..=9999).contains(&year) {
        format!("{year:04}{body}")
    } else if year < 0 {
        format!("-{:06}{body}", -year)
    } else {
        format!("+{year:06}{body}")
    })
}

/// tedious `readDateTime`: days since 1900-01-01 and 1/300 s ticks.
pub fn datetime_ms(days: i32, three_hundredths: u32) -> i64 {
    let ms = (three_hundredths as f64 * THREE_AND_A_THIRD).round() as i64;
    EPOCH_1900_MS + days as i64 * DAY_MS + ms
}

/// tedious `readSmallDateTime`: days since 1900-01-01 and minutes.
pub fn smalldatetime_ms(days: u16, minutes: u16) -> i64 {
    EPOCH_1900_MS + days as i64 * DAY_MS + minutes as i64 * 60_000
}

/// tedious `readDate`: days since 0001-01-01.
pub fn date_ms(days: u32) -> i64 {
    (days as i64 - DAYS_0001_TO_1970) * DAY_MS
}

/// tedious `readTime`: `increments * 10^(7 - scale)` 100 ns units, as whole ms
/// (the sub-millisecond part only lives in `nanosecondsDelta`, never serialised).
pub fn time_ms(increments: u64, scale: u8) -> i64 {
    let mut value = increments as f64;
    for _ in scale..7 {
        value *= 10.0;
    }
    (value / 10_000.0).trunc() as i64
}

/// tedious `readNumeric`: the magnitude is rebuilt from 32-bit words with JS
/// float arithmetic, then `value * sign / Math.pow(10, scale)`.
pub fn numeric_to_f64(value: i128, scale: u8) -> f64 {
    let sign = if value < 0 { -1.0 } else { 1.0 };
    let abs = value.unsigned_abs();
    let word = |i: u32| ((abs >> (32 * i)) & 0xffff_ffff) as f64;
    let two32 = 4_294_967_296.0_f64;
    let magnitude = word(0) + two32 * word(1) + two32 * two32 * word(2) + two32 * two32 * two32 * word(3);
    magnitude * sign / pow10(scale)
}

/// `Math.pow(10, n)`: exact for the scales SQL Server uses up to 22, the
/// nearest double beyond.
fn pow10(n: u8) -> f64 {
    format!("1e{n}").parse().unwrap_or(f64::INFINITY)
}

fn hex_upper(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(2 + bytes.len() * 2);
    s.push_str("0x");
    for b in bytes {
        s.push_str(&format!("{b:02X}"));
    }
    s
}

fn date_cell(ms: i64) -> Cell {
    match iso_from_ms(ms) {
        Some(s) => Cell::Date(s),
        None => Cell::Json(Value::Null),
    }
}

/// One tiberius value as tedious + `cellValue` render it.
pub fn cell(data: ColumnData<'static>) -> Cell {
    let json = |v: Option<Value>| Cell::Json(v.unwrap_or(Value::Null));
    match data {
        ColumnData::U8(v) => json(v.map(Value::from)),
        ColumnData::I16(v) => json(v.map(Value::from)),
        ColumnData::I32(v) => json(v.map(Value::from)),
        ColumnData::I64(v) => json(v.map(|n| Value::String(n.to_string()))),
        ColumnData::F32(v) => json(v.map(|f| js_num(f as f64))),
        ColumnData::F64(v) => json(v.map(js_num)),
        ColumnData::Bit(v) => json(v.map(Value::Bool)),
        ColumnData::String(v) => json(v.map(|s| Value::String(s.into_owned()))),
        ColumnData::Guid(v) => json(v.map(|g| Value::String(g.to_string().to_uppercase()))),
        ColumnData::Binary(v) => json(v.map(|b| Value::String(hex_upper(&b)))),
        ColumnData::Numeric(v) => json(v.map(|n| js_num(numeric_to_f64(n.value(), n.scale())))),
        ColumnData::Xml(v) => json(v.map(|x| Value::String(x.into_owned().into_string()))),
        ColumnData::DateTime(v) => match v {
            Some(d) => date_cell(datetime_ms(d.days(), d.seconds_fragments())),
            None => Cell::Json(Value::Null),
        },
        ColumnData::SmallDateTime(v) => match v {
            Some(d) => date_cell(smalldatetime_ms(d.days(), d.seconds_fragments())),
            None => Cell::Json(Value::Null),
        },
        ColumnData::Time(v) => match v {
            Some(t) => date_cell(time_ms(t.increments(), t.scale())),
            None => Cell::Json(Value::Null),
        },
        ColumnData::Date(v) => match v {
            Some(d) => date_cell(date_ms(d.days())),
            None => Cell::Json(Value::Null),
        },
        ColumnData::DateTime2(v) => match v {
            Some(d) => date_cell(date_ms(d.date().days()) + time_ms(d.time().increments(), d.time().scale())),
            None => Cell::Json(Value::Null),
        },
        // The stored instant is UTC; the offset is not part of a JS Date.
        ColumnData::DateTimeOffset(v) => match v {
            Some(d) => {
                let d2 = d.datetime2();
                date_cell(date_ms(d2.date().days()) + time_ms(d2.time().increments(), d2.time().scale()))
            }
            None => Cell::Json(Value::Null),
        },
    }
}

/// `type.declaration` of the mssql type tedious reports for a column, or
/// `unknown`. `Datetimen` is refined from the values (see [`refine_declaration`]):
/// tiberius does not expose the column length that tells `datetime` from
/// `smalldatetime`, nor `money` from `smallmoney` for nullable columns.
pub fn declaration(ty: ColumnType) -> &'static str {
    match ty {
        ColumnType::Null => "unknown",
        ColumnType::Bit | ColumnType::Bitn => "bit",
        ColumnType::Int1 | ColumnType::Intn => "tinyint",
        ColumnType::Int2 => "smallint",
        ColumnType::Int4 => "int",
        ColumnType::Int8 => "bigint",
        ColumnType::Datetime4 => "smalldatetime",
        ColumnType::Datetime | ColumnType::Datetimen => "datetime",
        ColumnType::Float4 | ColumnType::Floatn => "real",
        ColumnType::Float8 => "float",
        ColumnType::Money => "money",
        ColumnType::Money4 => "smallmoney",
        ColumnType::Guid => "uniqueidentifier",
        ColumnType::Decimaln => "decimal",
        ColumnType::Numericn => "numeric",
        ColumnType::Daten => "date",
        ColumnType::Timen => "time",
        ColumnType::Datetime2 => "datetime2",
        ColumnType::DatetimeOffsetn => "datetimeoffset",
        ColumnType::BigVarBin => "varbinary",
        ColumnType::BigVarChar => "varchar",
        ColumnType::BigBinary => "binary",
        ColumnType::BigChar => "char",
        ColumnType::NVarchar => "nvarchar",
        ColumnType::NChar => "nchar",
        ColumnType::Xml => "xml",
        ColumnType::Udt => "udt",
        ColumnType::Text => "text",
        ColumnType::Image => "image",
        ColumnType::NText => "ntext",
        ColumnType::SSVariant => "variant",
    }
}

/// A nullable `smalldatetime` arrives as `Datetimen` like `datetime`; its
/// values tell them apart.
pub fn refine_declaration(ty: ColumnType, data: &ColumnData<'static>) -> Option<&'static str> {
    match (ty, data) {
        (ColumnType::Datetimen, ColumnData::SmallDateTime(Some(_))) => Some("smalldatetime"),
        _ => None,
    }
}

/// `columnNames`: unique, non-empty names (`SELECT a.id, b.id`, `SELECT COUNT(*)`).
pub fn column_names<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    names
        .into_iter()
        .map(|name| {
            let base = if name.is_empty() { "(No column name)" } else { name };
            let n = seen.get(base).copied().unwrap_or(0);
            seen.insert(base.to_string(), n + 1);
            if n == 0 {
                base.to_string()
            } else {
                format!("{base}_{n}")
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::borrow::Cow;
    use tiberius::numeric::Numeric;
    use tiberius::time::{Date, DateTime, DateTime2, DateTimeOffset, SmallDateTime, Time};

    fn j(data: ColumnData<'static>) -> Value {
        cell(data).into_json()
    }

    #[test]
    fn scalars_match_tedious() {
        assert_eq!(j(ColumnData::U8(Some(7))), json!(7));
        assert_eq!(j(ColumnData::I16(Some(-3))), json!(-3));
        assert_eq!(j(ColumnData::I32(Some(42))), json!(42));
        assert_eq!(j(ColumnData::I64(Some(9_007_199_254_740_993))), json!("9007199254740993"));
        assert_eq!(j(ColumnData::Bit(Some(true))), json!(true));
        assert_eq!(j(ColumnData::F32(Some(1.1))), json!(1.100000023841858));
        assert_eq!(j(ColumnData::F64(Some(2.0))), json!(2));
        assert_eq!(j(ColumnData::F64(Some(12.3456))), json!(12.3456));
        assert_eq!(j(ColumnData::I32(None)), Value::Null);
        assert_eq!(j(ColumnData::String(Some(Cow::Borrowed("é")))), json!("é"));
        assert_eq!(j(ColumnData::Binary(Some(Cow::Owned(vec![0xde, 0xad, 0x01])))), json!("0xDEAD01"));
        assert_eq!(j(ColumnData::Binary(Some(Cow::Owned(vec![])))), json!("0x"));
        let g = tiberius::Uuid::parse_str("6f9619ff-8b86-d011-b42d-00c04fc964ff").unwrap();
        assert_eq!(j(ColumnData::Guid(Some(g))), json!("6F9619FF-8B86-D011-B42D-00C04FC964FF"));
        assert_eq!(j(ColumnData::Xml(Some(Cow::Owned(tiberius::xml::XmlData::new("<a/>"))))), json!("<a/>"));
    }

    #[test]
    fn numerics_are_js_numbers() {
        assert_eq!(j(ColumnData::Numeric(Some(Numeric::new_with_scale(150, 2)))), json!(1.5));
        assert_eq!(j(ColumnData::Numeric(Some(Numeric::new_with_scale(-12345, 3)))), json!(-12.345));
        assert_eq!(j(ColumnData::Numeric(Some(Numeric::new_with_scale(100, 2)))), json!(1));
        assert_eq!(j(ColumnData::Numeric(Some(Numeric::new_with_scale(0, 4)))), json!(0));
        // 0.1 + 0.2 style rounding: 123456789012345678 / 100 in doubles.
        assert_eq!(numeric_to_f64(123_456_789_012_345_678, 2), 1_234_567_890_123_456.8);
        // 38 digits: rebuilt from four 32-bit words like tedious.
        let big = 99_999_999_999_999_999_999_999_999_999_999_999_999i128;
        assert_eq!(numeric_to_f64(big, 0), 1e38);
    }

    #[test]
    fn dates_follow_tedious_utc() {
        // 2024-01-02 03:04:05.678 as datetime: 45291 days, ticks of 1/300 s.
        let ticks = ((3 * 3600 + 4 * 60 + 5) * 300) + 203; // .677 rounds from 203 * 3.333…
        assert_eq!(
            j(ColumnData::DateTime(Some(DateTime::new(45_291, ticks)))),
            json!("2024-01-02T03:04:05.677Z")
        );
        assert_eq!(j(ColumnData::DateTime(Some(DateTime::new(0, 0)))), json!("1900-01-01T00:00:00.000Z"));
        assert_eq!(j(ColumnData::DateTime(Some(DateTime::new(-53_690, 0)))), json!("1753-01-01T00:00:00.000Z"));
        assert_eq!(
            j(ColumnData::SmallDateTime(Some(SmallDateTime::new(45_291, 184)))),
            json!("2024-01-02T03:04:00.000Z")
        );
        // date: days since 0001-01-01.
        assert_eq!(j(ColumnData::Date(Some(Date::new(0)))), json!("0001-01-01T00:00:00.000Z"));
        assert_eq!(j(ColumnData::Date(Some(Date::new(738_886)))), json!("2024-01-02T00:00:00.000Z"));
        // time(7): 03:04:05.6789999 → ms truncated.
        let t = Time::new(110_456_789_999, 7);
        assert_eq!(j(ColumnData::Time(Some(t))), json!("1970-01-01T03:04:05.678Z"));
        let t3 = Time::new(11_045_678, 3);
        assert_eq!(j(ColumnData::Time(Some(t3))), json!("1970-01-01T03:04:05.678Z"));
        let dt2 = DateTime2::new(Date::new(738_886), t);
        assert_eq!(j(ColumnData::DateTime2(Some(dt2))), json!("2024-01-02T03:04:05.678Z"));
        assert_eq!(
            j(ColumnData::DateTime2(Some(DateTime2::new(Date::new(3_652_058), Time::new(863_999_999_999, 7))))),
            json!("9999-12-31T23:59:59.999Z")
        );
        // datetimeoffset: the UTC instant, offset dropped.
        let dto = DateTimeOffset::new(dt2, 120);
        assert_eq!(j(ColumnData::DateTimeOffset(Some(dto))), json!("2024-01-02T03:04:05.678Z"));
        assert!(matches!(cell(ColumnData::Date(Some(Date::new(0)))), Cell::Date(_)));
        assert_eq!(j(ColumnData::Date(None)), Value::Null);
    }

    #[test]
    fn names_are_unique_and_non_empty() {
        assert_eq!(column_names(["id", "id", "", "", "id"]), ["id", "id_1", "(No column name)", "(No column name)_1", "id_2"]);
        // Same collision as the JS code: a later literal `a_1` is not renamed.
        assert_eq!(column_names(["a", "a", "a_1"]), ["a", "a_1", "a_1"]);
    }

    #[test]
    fn declarations() {
        assert_eq!(declaration(ColumnType::Int4), "int");
        assert_eq!(declaration(ColumnType::Null), "unknown");
        assert_eq!(declaration(ColumnType::NVarchar), "nvarchar");
        assert_eq!(declaration(ColumnType::Datetimen), "datetime");
        assert_eq!(
            refine_declaration(ColumnType::Datetimen, &ColumnData::SmallDateTime(Some(SmallDateTime::new(1, 1)))),
            Some("smalldatetime")
        );
        assert_eq!(refine_declaration(ColumnType::Datetimen, &ColumnData::DateTime(None)), None);
    }
}
