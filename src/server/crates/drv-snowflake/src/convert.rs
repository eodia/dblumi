//! Result values the way snowflake-sdk 3.3.0 converts the JSON result format
//! (`connection/result/column.js`), and the column/row shape `runSnowflake` returns.

use std::collections::{HashMap, HashSet};

use dblumi_driver::value::{buffer_json, js_num, js_string};
use dblumi_driver::{DriverError, DriverResult, QueryColumn, Row};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::datetime::{SfTimestamp, Zone};

/// One entry of `rowtype`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct RowType {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: String,
    pub precision: Option<Value>,
    pub scale: Option<i64>,
    pub fields: Option<Vec<RowType>>,
}

impl RowType {
    fn scale(&self) -> u32 {
        self.scale.unwrap_or(0).clamp(0, 9) as u32
    }

    /// `columnType(c)` of `snowflake.ts`.
    pub fn data_type(&self) -> String {
        match self.ty.to_uppercase().as_str() {
            "FIXED" => {
                let p = self.precision.as_ref().map(js_string).unwrap_or_else(|| "undefined".into());
                let s = self.scale.map(|s| s.to_string()).unwrap_or_else(|| "undefined".into());
                format!("NUMBER({p},{s})")
            }
            "REAL" => "FLOAT".into(),
            "TEXT" => "VARCHAR".into(),
            other => other.to_string(),
        }
    }
}

/// A converted cell, before JSON serialisation.
#[derive(Clone, Debug, PartialEq)]
pub enum SfValue {
    /// `undefined` (an empty VARIANT): the key disappears from the JSON row.
    Undefined,
    Json(Value),
    /// A JS `Date` whose `toJSON()` is the Snowflake-formatted text.
    Date { text: String, epoch_ms: i64 },
}

impl SfValue {
    pub fn to_json(&self) -> Option<Value> {
        match self {
            SfValue::Undefined => None,
            SfValue::Json(v) => Some(v.clone()),
            SfValue::Date { text, .. } => Some(Value::String(text.clone())),
        }
    }
}

/// Statement parameters (`data.parameters`) and result version of a response.
#[derive(Clone, Debug, Default)]
pub struct Context {
    pub parameters: HashMap<String, Value>,
    /// `String(data.version)`.
    pub version: String,
}

impl Context {
    fn param(&self, name: &str) -> Option<&Value> {
        self.parameters.get(name).filter(|v| !v.is_null())
    }

    fn format(&self, name: &str) -> String {
        self.param(name).and_then(Value::as_str).unwrap_or("").to_string()
    }

    /// The output format of a column, empty timestamp formats falling back to
    /// `TIMESTAMP_OUTPUT_FORMAT`.
    fn column_format(&self, ty: &str) -> String {
        let f = match ty {
            "date" => return self.format("DATE_OUTPUT_FORMAT"),
            "time" => return self.format("TIME_OUTPUT_FORMAT"),
            "timestamp_ltz" => self.format("TIMESTAMP_LTZ_OUTPUT_FORMAT"),
            "timestamp_ntz" => self.format("TIMESTAMP_NTZ_OUTPUT_FORMAT"),
            "timestamp_tz" => self.format("TIMESTAMP_TZ_OUTPUT_FORMAT"),
            _ => return String::new(),
        };
        if f.is_empty() {
            self.format("TIMESTAMP_OUTPUT_FORMAT")
        } else {
            f
        }
    }

    /// The session `TIMEZONE` (moment falls back to UTC for an unknown zone).
    fn timezone(&self) -> Zone {
        Zone::Named(self.param("TIMEZONE").and_then(Value::as_str).unwrap_or("UTC").to_string())
    }
}

/// `Number(s)` for the numeric strings Snowflake sends.
fn js_number(s: &str) -> f64 {
    let t = s.trim();
    if t.is_empty() {
        return 0.0;
    }
    match t {
        "Infinity" | "+Infinity" | "inf" => f64::INFINITY,
        "-Infinity" | "-inf" => f64::NEG_INFINITY,
        _ => t.parse::<f64>().unwrap_or(f64::NAN),
    }
}

/// A decimal string as exact nanoseconds (BigNumber arithmetic of
/// `convertRawTimestampHelper`: floor seconds + the fraction in nanoseconds).
fn decimal_nanos(raw: &str) -> Option<i128> {
    let t = raw.trim();
    let (neg, digits) = match t.strip_prefix('-') {
        Some(d) => (true, d),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    let (int, frac) = digits.split_once('.').unwrap_or((digits, ""));
    if (int.is_empty() && frac.is_empty()) || !int.chars().chain(frac.chars()).all(|c| c.is_ascii_digit()) {
        return None;
    }
    let secs: i128 = if int.is_empty() { 0 } else { int.parse().ok()? };
    let f: String = frac.chars().chain(std::iter::repeat('0')).take(9).collect();
    let mut total = secs * 1_000_000_000 + f.parse::<i128>().ok()?;
    // Digits beyond nanoseconds only matter for the floor of negative values.
    if neg {
        total = -total - i128::from(frac.chars().skip(9).any(|c| c != '0'));
    }
    Some(total)
}

fn split_nanos(total: i128) -> Option<(i64, i64)> {
    let secs = i64::try_from(total.div_euclid(1_000_000_000)).ok()?;
    Some((secs, total.rem_euclid(1_000_000_000) as i64))
}
fn timestamp(raw: &str, scale: u32, zone: Zone, format: String) -> DriverResult<SfValue> {
    let (secs, nanos) = decimal_nanos(raw).and_then(split_nanos).ok_or_else(|| bad_value(raw))?;
    let ts = SfTimestamp { epoch_seconds: secs, nano_seconds: nanos, scale, zone, format };
    Ok(SfValue::Date { text: ts.to_text(), epoch_ms: ts.epoch_ms() })
}

/// TIMESTAMP_TZ: "seconds tzIndex", or (result version 0) raw × 10^scale with
/// the zone index in its lowest 14 bits.
fn timestamp_tz(raw: &str, scale: u32, ctx: &Context, format: String) -> DriverResult<SfValue> {
    let (nanos, index) = if ctx.version == "0" {
        let unit = 10_i128.pow(9 - scale);
        let packed = decimal_nanos(raw).ok_or_else(|| bad_value(raw))?.div_euclid(unit);
        (packed.div_euclid(16384) * unit, packed.rem_euclid(16384) as i64)
    } else {
        let mut parts = raw.split(' ');
        let nanos = parts.next().and_then(decimal_nanos).ok_or_else(|| bad_value(raw))?;
        let index = parts.next().and_then(|s| s.trim().parse::<i64>().ok()).ok_or_else(|| bad_value(raw))?;
        (nanos, index)
    };
    if !(0..=2880).contains(&index) {
        return Err(bad_value(raw));
    }
    let (secs, nanos) = split_nanos(nanos).ok_or_else(|| bad_value(raw))?;
    let ts = SfTimestamp { epoch_seconds: secs, nano_seconds: nanos, scale, zone: Zone::Offset(index - 1440), format };
    Ok(SfValue::Date { text: ts.to_text(), epoch_ms: ts.epoch_ms() })
}
fn bad_value(raw: &str) -> DriverError {
    DriverError::new(format!("Invalid value received from Snowflake: {raw}"))
}

fn boolean(raw: &str) -> DriverResult<bool> {
    if raw == "1" || raw.eq_ignore_ascii_case("true") {
        Ok(true)
    } else if raw == "0" || raw.eq_ignore_ascii_case("false") {
        Ok(false)
    } else {
        Err(DriverError::new(format!("Value could not be converted to boolean: {raw}")))
    }
}

fn hex_bytes(raw: &str) -> Vec<u8> {
    // Buffer.from(s, 'hex') stops at the first invalid pair.
    raw.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map_while(|p| u8::from_str_radix(std::str::from_utf8(p).ok()?, 16).ok())
        .collect()
}

/// `JSON.parse`, then the SDK's eval fallback for the non-strict JSON Snowflake
/// prints without STRICT_JSON_OUTPUT (bare `undefined`, `NaN`, `Infinity`).
fn parse_variant(raw: &str) -> SfValue {
    if let Ok(v) = serde_json::from_str::<Value>(raw) {
        return SfValue::Json(v);
    }
    let lenient = replace_bare_words(raw);
    match serde_json::from_str::<Value>(&lenient) {
        Ok(Value::Null) if raw.trim() == "undefined" => SfValue::Undefined,
        Ok(v) => SfValue::Json(v),
        // eval would fail too; the SDK then tries XML. Keep the text.
        Err(_) => SfValue::Json(Value::String(raw.to_string())),
    }
}

fn replace_bare_words(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_str = false;
    let mut escaped = false;
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        if !word.is_empty() {
            let w = word.trim_start_matches(['-', '+']);
            if matches!(w, "NaN" | "Infinity" | "undefined") {
                out.push_str("null");
            } else {
                out.push_str(word);
            }
            word.clear();
        }
    };
    for c in raw.chars() {
        if in_str {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_str = false;
            }
        } else if c.is_alphanumeric() || matches!(c, '_' | '$' | '.' | '-' | '+') {
            word.push(c);
        } else {
            flush(&mut word, &mut out);
            if c == '"' {
                in_str = true;
            }
            out.push(c);
        }
    }
    flush(&mut word, &mut out);
    out
}

/// `mapStructuredTypeValue`: the fields of a structured OBJECT/ARRAY/MAP.
fn structured_field(v: &Value, meta: Option<&RowType>) -> DriverResult<Value> {
    let Some(meta) = meta else {
        return Err(DriverError::new("Column type not supported: undefined"));
    };
    let text = || match v {
        Value::String(s) => s.clone(),
        other => js_string(other),
    };
    Ok(match meta.ty.as_str() {
        "text" | "date" | "time" | "timestamp_ltz" | "timestamp_ntz" | "timestamp_tz" => v.clone(),
        "real" | "fixed" => match v {
            Value::Null => js_num(0.0),
            Value::Number(_) => v.clone(),
            _ => js_num(js_number(&text())),
        },
        "boolean" => match v {
            Value::Bool(_) | Value::Null => v.clone(),
            _ => Value::Bool(boolean(&text())?),
        },
        "binary" => Value::Array(hex_bytes(&text()).into_iter().map(Value::from).collect()),
        "object" => structured(v.clone(), "object", meta.fields.as_deref())?,
        "array" => structured(v.clone(), "array", meta.fields.as_deref())?,
        // A JS Map: JSON.stringify gives {}.
        "map" if meta.fields.as_ref().is_some_and(|f| f.len() == 2) => Value::Object(Map::new()),
        "map" => v.clone(),
        other => return Err(DriverError::new(format!("Column type not supported: {other}"))),
    })
}

fn structured(json: Value, ty: &str, fields: Option<&[RowType]>) -> DriverResult<Value> {
    let Some(fields) = fields else { return Ok(json) };
    Ok(match (ty, json) {
        ("object", Value::Object(m)) => {
            let mut out = Map::new();
            for (k, v) in m {
                let meta = fields.iter().find(|f| f.name == k);
                out.insert(k, structured_field(&v, meta)?);
            }
            Value::Object(out)
        }
        ("array", Value::Array(items)) => {
            Value::Array(items.iter().map(|v| structured_field(v, fields.first())).collect::<DriverResult<_>>()?)
        }
        ("map", Value::Object(_)) if fields.len() == 2 => Value::Object(Map::new()),
        (_, json) => json,
    })
}

/// Value of one cell (`Column.getRowValue`).
pub fn convert(raw: Option<&str>, col: &RowType, ctx: &Context) -> DriverResult<SfValue> {
    let Some(raw) = raw else { return Ok(SfValue::Json(Value::Null)) };
    let ty = col.ty.as_str();
    let scale = col.scale();
    Ok(match ty {
        "fixed" | "real" => SfValue::Json(js_num(js_number(raw))),
        "boolean" => SfValue::Json(Value::Bool(boolean(raw)?)),
        "date" => {
            let days = js_number(raw);
            if !days.is_finite() {
                return Err(bad_value(raw));
            }
            let ts = SfTimestamp {
                epoch_seconds: days as i64 * 86_400,
                nano_seconds: 0,
                scale: 0,
                zone: Zone::Named("UTC".into()),
                format: ctx.column_format(ty),
            };
            SfValue::Date { text: ts.to_text(), epoch_ms: ts.epoch_ms() }
        }
        // SfTime: its value is the formatted string.
        "time" => match timestamp(raw, scale, Zone::Named("UTC".into()), ctx.column_format(ty))? {
            SfValue::Date { text, .. } => SfValue::Json(Value::String(text)),
            other => other,
        },
        "timestamp_ntz" => timestamp(raw, scale, Zone::Named("UTC".into()), ctx.column_format(ty))?,
        "timestamp_ltz" => timestamp(raw, scale, ctx.timezone(), ctx.column_format(ty))?,
        "timestamp_tz" => timestamp_tz(raw, scale, ctx, ctx.column_format(ty))?,
        "binary" => SfValue::Json(buffer_json(&hex_bytes(raw))),
        "variant" => {
            if raw.is_empty() {
                SfValue::Undefined
            } else {
                parse_variant(raw)
            }
        }
        "object" | "array" | "map" => {
            if raw.is_empty() {
                return Err(DriverError::new(format!("Column {} raw value is null or empty ", col.name)));
            }
            match &col.fields {
                // Semi-structured OBJECT/ARRAY: parsed like a VARIANT.
                None if ty != "map" => parse_variant(raw),
                _ => {
                    let json = serde_json::from_str::<Value>(raw).map_err(|e| {
                        DriverError::new(format!("Column [{}] raw value cannot be parsed as JSON: {e} ", col.name))
                    })?;
                    SfValue::Json(structured(json, ty, col.fields.as_deref())?)
                }
            }
        }
        _ => SfValue::Json(Value::String(raw.to_string())),
    })
}

/// Row keys of `rowMode: 'object_with_renamed_duplicated_columns'`: the second
/// `X` becomes `X_2`, skipping names that already exist.
pub fn renamed_columns(names: &[String]) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut counts: HashMap<String, u32> = HashMap::new();
    let all: HashSet<&str> = names.iter().map(String::as_str).collect();
    names
        .iter()
        .map(|name| {
            if name.is_empty() || seen.insert(name.clone()) {
                return name.clone();
            }
            let times = counts.entry(name.clone()).or_insert(1);
            loop {
                *times += 1;
                let candidate = format!("{name}_{times}");
                if !all.contains(candidate.as_str()) && seen.insert(candidate.clone()) {
                    return candidate;
                }
            }
        })
        .collect()
}

pub fn columns(rowtype: &[RowType]) -> Vec<QueryColumn> {
    rowtype.iter().map(|c| QueryColumn::new(c.name.clone(), c.data_type())).collect()
}

/// Converts raw rows into the cells of each column (renamed keys order kept).
pub fn convert_rows(rows: &[Vec<Option<String>>], rowtype: &[RowType], ctx: &Context) -> DriverResult<Vec<Vec<SfValue>>> {
    rows.iter()
        .map(|r| {
            rowtype
                .iter()
                .enumerate()
                .map(|(i, c)| convert(r.get(i).and_then(|v| v.as_deref()), c, ctx))
                .collect()
        })
        .collect()
}

pub fn to_row(keys: &[String], cells: &[SfValue]) -> Row {
    let mut row = Row::new();
    for (k, v) in keys.iter().zip(cells) {
        if let Some(v) = v.to_json() {
            row.insert(k.clone(), v);
        }
    }
    row
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn col(ty: &str, scale: i64) -> RowType {
        RowType { name: "C".into(), ty: ty.into(), scale: Some(scale), ..Default::default() }
    }

    fn ctx() -> Context {
        let p = [
            ("DATE_OUTPUT_FORMAT", "YYYY-MM-DD"),
            ("TIME_OUTPUT_FORMAT", "HH24:MI:SS"),
            ("TIMESTAMP_OUTPUT_FORMAT", "YYYY-MM-DD HH24:MI:SS.FF3 TZHTZM"),
            ("TIMESTAMP_NTZ_OUTPUT_FORMAT", "YYYY-MM-DD HH24:MI:SS.FF3"),
            ("TIMESTAMP_LTZ_OUTPUT_FORMAT", ""),
            ("TIMESTAMP_TZ_OUTPUT_FORMAT", ""),
            ("TIMEZONE", "America/Los_Angeles"),
        ];
        Context {
            parameters: p.iter().map(|(k, v)| (k.to_string(), json!(v))).collect(),
            version: "1".into(),
        }
    }

    fn json_of(raw: &str, c: RowType) -> Option<Value> {
        convert(Some(raw), &c, &ctx()).unwrap().to_json()
    }

    #[test]
    fn converts_scalars_like_the_sdk() {
        assert_eq!(json_of("42", col("fixed", 0)), Some(json!(42)));
        assert_eq!(json_of("12.50", col("fixed", 2)), Some(json!(12.5)));
        assert_eq!(json_of("1.5e3", col("real", 0)), Some(json!(1500)));
        assert_eq!(json_of("NaN", col("real", 0)), Some(Value::Null));
        assert_eq!(json_of("1", col("boolean", 0)), Some(json!(true)));
        assert_eq!(json_of("FALSE", col("boolean", 0)), Some(json!(false)));
        assert!(convert(Some("x"), &col("boolean", 0), &ctx()).is_err());
        assert_eq!(json_of("hi", col("text", 0)), Some(json!("hi")));
        assert_eq!(json_of("CAFE", col("binary", 0)), Some(json!({"type": "Buffer", "data": [202, 254]})));
        assert_eq!(convert(None, &col("fixed", 0), &ctx()).unwrap(), SfValue::Json(Value::Null));
    }

    #[test]
    fn converts_dates_times_and_timestamps() {
        assert_eq!(json_of("19723", col("date", 0)), Some(json!("2024-01-01")));
        assert_eq!(json_of("-1", col("date", 0)), Some(json!("1969-12-31")));
        assert_eq!(json_of("3723.500", col("time", 3)), Some(json!("01:02:03")));
        assert_eq!(json_of("1700000000.123456789", col("timestamp_ntz", 9)), Some(json!("2023-11-14 22:13:20.123")));
        assert_eq!(json_of("-0.5", col("timestamp_ntz", 3)), Some(json!("1969-12-31 23:59:59.500")));
        assert_eq!(
            json_of("1700000000.000", col("timestamp_ltz", 3)),
            Some(json!("2023-11-14 14:13:20.000 -0800"))
        );
        assert_eq!(
            json_of("1700000000.000 1560", col("timestamp_tz", 3)),
            Some(json!("2023-11-15 00:13:20.000 +0200"))
        );
        let mut v0 = ctx();
        v0.version = "0".into();
        // (1700000000 * 16384 + 1560) packed with the zone index
        let packed = (1_700_000_000_i64 * 16384 + 1560).to_string();
        assert_eq!(
            convert(Some(&packed), &col("timestamp_tz", 0), &v0).unwrap().to_json(),
            Some(json!("2023-11-15 00:13:20.000 +0200"))
        );
        let SfValue::Date { epoch_ms, .. } = convert(Some("1700000000.123"), &col("timestamp_ntz", 3), &ctx()).unwrap()
        else {
            panic!("date expected")
        };
        assert_eq!(epoch_ms, 1_700_000_000_123);
    }

    #[test]
    fn parses_variants_and_structured_types() {
        assert_eq!(json_of(r#"{"a":[1,2]}"#, col("variant", 0)), Some(json!({"a": [1, 2]})));
        assert_eq!(json_of("", col("variant", 0)), None);
        assert_eq!(json_of(r#"{"a": NaN, "b": "NaN"}"#, col("variant", 0)), Some(json!({"a": null, "b": "NaN"})));
        assert_eq!(json_of("[1,2]", col("array", 0)), Some(json!([1, 2])));
        let mut obj = col("object", 0);
        obj.fields = Some(vec![
            RowType { name: "n".into(), ty: "fixed".into(), ..Default::default() },
            RowType { name: "b".into(), ty: "binary".into(), ..Default::default() },
        ]);
        assert_eq!(json_of(r#"{"n":"7","b":"0A"}"#, obj), Some(json!({"n": 7, "b": [10]})));
    }

    #[test]
    fn renames_duplicated_columns() {
        let names: Vec<String> = ["A", "B", "A", "A_2", "A"].iter().map(|s| s.to_string()).collect();
        assert_eq!(renamed_columns(&names), vec!["A", "B", "A_3", "A_2", "A_4"]);
    }

    #[test]
    fn reports_sql_types() {
        let mut c = col("fixed", 2);
        c.precision = Some(json!(10));
        assert_eq!(c.data_type(), "NUMBER(10,2)");
        assert_eq!(col("text", 0).data_type(), "VARCHAR");
        assert_eq!(col("real", 0).data_type(), "FLOAT");
        assert_eq!(col("timestamp_ltz", 0).data_type(), "TIMESTAMP_LTZ");
    }
}
