//! Pure parts of the Oracle port, compiled (and unit-tested) with or without
//! the `oracle` feature: connect string, result shaping as node-oracledb 6
//! (thin mode) produced it, bind values, and the JSON of the metadata routes.

use std::collections::HashSet;

use chrono::{Local, LocalResult, NaiveDate, NaiveDateTime, TimeZone};
use dblumi_driver::value::{buffer_bytes, js_num, js_number_string, js_string, js_to_number};
use dblumi_driver::{
    dump, quote_ident, DbDriver, DbSchema, PoolOptions, Row, SchemaColumn, SchemaForeignKey, SchemaItem, SchemaItemType,
};
use serde_json::{json, Map, Value};

const KIND: DbDriver = DbDriver::Oracle;

/// Message of every operation when the crate is built without the `oracle` feature.
pub const NOT_COMPILED_MESSAGE: &str =
    "Oracle support is not compiled into this server (build it with the `oracle` feature and Oracle Instant Client).";

/// `connectString` of connection-manager.ts: `host:port/database`, or
/// `host:port` when no database (service name) is set. Missing values render
/// like a JS template literal does with `null`.
pub fn connect_string(opts: &PoolOptions) -> String {
    let host = opts.host.clone().unwrap_or_else(|| "null".into());
    let port = opts.port.map(|p| p.to_string()).unwrap_or_else(|| "null".into());
    match opts.database.as_deref().filter(|d| !d.is_empty()) {
        Some(db) => format!("{host}:{port}/{db}"),
        None => format!("{host}:{port}"),
    }
}

/// Column names as node-oracledb exposes them (`metaData[].name` and the keys
/// of OBJECT rows): a duplicate name gets the first free `_n` suffix, names
/// already used by the result included.
pub fn dedup_names(names: &[String]) -> Vec<String> {
    let mut taken: HashSet<String> = names.iter().cloned().collect();
    let mut assigned: HashSet<String> = HashSet::new();
    names
        .iter()
        .map(|name| {
            if assigned.insert(name.clone()) {
                return name.clone();
            }
            let mut n = 1u32;
            loop {
                let candidate = format!("{name}_{n}");
                if !taken.contains(&candidate) {
                    taken.insert(candidate.clone());
                    assigned.insert(candidate.clone());
                    return candidate;
                }
                n += 1;
            }
        })
        .collect()
}

/// A NUMBER: node-oracledb decodes it to its decimal text, then `parseFloat`.
/// The text comes from OCI's `TM` format, whose decimal separator follows
/// NLS_NUMERIC_CHARACTERS (a comma in some territories).
pub fn number_value(text: &str) -> Value {
    let normalized = text.trim().replace(',', ".");
    match normalized.parse::<f64>() {
        Ok(n) => js_num(n),
        Err(_) => Value::Null,
    }
}

/// `new Date(year, …)` / `Date.UTC(year, …)` map years 0..=99 to 1900..=1999.
fn js_year(year: i64) -> i64 {
    if (0..=99).contains(&year) {
        year + 1900
    } else {
        year
    }
}

fn naive(year: i64, month: u32, day: u32, h: u32, mi: u32, s: u32) -> Option<NaiveDateTime> {
    NaiveDate::from_ymd_opt(i32::try_from(js_year(year)).ok()?, month, day)?.and_hms_opt(h, mi, s)
}

/// `new Date(y, m - 1, d, h, mi, s, ms)` (DATE and TIMESTAMP: the process'
/// local time zone), serialised like `Date#toJSON`.
pub fn local_date_json(year: i64, month: u32, day: u32, h: u32, mi: u32, s: u32, ms: u32) -> Value {
    let Some(n) = naive(year, month, day, h, mi, s) else { return Value::Null };
    let offset = |n: NaiveDateTime| match Local.from_local_datetime(&n) {
        LocalResult::Single(dt) => Some(dt.offset().local_minus_utc()),
        LocalResult::Ambiguous(earliest, _) => Some(earliest.offset().local_minus_utc()),
        LocalResult::None => None,
    };
    // A local time skipped by a DST jump is read with the offset before the jump (like V8).
    let offset_s = offset(n).or_else(|| offset(n - chrono::Duration::hours(3))).unwrap_or(0);
    let ms_utc = n.and_utc().timestamp_millis() + i64::from(ms) - i64::from(offset_s) * 1000;
    date_json(ms_utc)
}

/// `new Date(Date.UTC(y, m - 1, d, h, mi, s, ms) - offset * 60000)` (TIMESTAMP
/// WITH [LOCAL] TIME ZONE: an absolute instant).
#[allow(clippy::too_many_arguments)]
pub fn utc_date_json(year: i64, month: u32, day: u32, h: u32, mi: u32, s: u32, ms: u32, offset_minutes: i64) -> Value {
    let Some(n) = naive(year, month, day, h, mi, s) else { return Value::Null };
    date_json(n.and_utc().timestamp_millis() + i64::from(ms) - offset_minutes * 60_000)
}

/// `Date#toJSON()` of a time value in milliseconds.
pub fn date_json(ms: i64) -> Value {
    if ms.abs() > 8_640_000_000_000_000 {
        return Value::Null;
    }
    let Some(dt) = chrono::DateTime::from_timestamp_millis(ms) else { return Value::Null };
    let n = dt.naive_utc();
    let y = i64::from(chrono::Datelike::year(&n));
    let year = if (0..=9999).contains(&y) {
        format!("{y:04}")
    } else if y < 0 {
        format!("-{:06}", -y)
    } else {
        format!("+{y:06}")
    };
    Value::String(format!("{year}-{}", n.format("%m-%dT%H:%M:%S%.3fZ")))
}

/// `IntervalYM` as JSON (`{ months, years }`, in that order).
pub fn interval_ym_json(years: i32, months: i32) -> Value {
    json!({ "months": months, "years": years })
}

/// `IntervalDS` as JSON (`fseconds` are nanoseconds).
pub fn interval_ds_json(days: i32, hours: i32, minutes: i32, seconds: i32, nanos: i32) -> Value {
    json!({ "fseconds": nanos, "seconds": seconds, "minutes": minutes, "hours": hours, "days": days })
}

/// A JSON parameter of [`dblumi_driver::Session::query`] ready to be bound.
#[derive(Clone, Debug, PartialEq)]
pub enum BindValue {
    Null,
    Int(i64),
    /// A non-integral number as exact decimal text and its Oracle number
    /// format model (bound as NUMBER, like node-oracledb binds JS numbers).
    Decimal { text: String, format: String },
    /// A number that has no plain decimal form (exponent): BINARY_DOUBLE.
    Double(f64),
    Text(String),
    Bytes(Vec<u8>),
}

/// node-oracledb's default bind of a JS value: null → NULL, number → NUMBER,
/// string → VARCHAR2, Buffer → RAW. Booleans are bound as 1/0 (a BOOLEAN bind
/// needs Oracle 23) and other objects as their JSON text.
pub fn bind_value(v: &Value) -> BindValue {
    match v {
        Value::Null => BindValue::Null,
        Value::Bool(b) => BindValue::Int(i64::from(*b)),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                return BindValue::Int(i);
            }
            let f = n.as_f64().unwrap_or(f64::NAN);
            if f.fract() == 0.0 && f.abs() < 9.2e18 {
                return BindValue::Int(f as i64);
            }
            match decimal_format(f) {
                Some((text, format)) => BindValue::Decimal { text, format },
                None => BindValue::Double(f),
            }
        }
        Value::String(s) => BindValue::Text(s.clone()),
        other => match buffer_bytes(other) {
            Some(bytes) => BindValue::Bytes(bytes),
            None => BindValue::Text(other.to_string()),
        },
    }
}

/// `String(n)` of a JS number and a matching number format model (`9` per
/// digit, `.` as decimal point whatever NLS says), when `String(n)` has no exponent.
pub fn decimal_format(n: f64) -> Option<(String, String)> {
    if !n.is_finite() {
        return None;
    }
    let text = js_number_string(n);
    if text.contains('e') {
        return None;
    }
    let format: String =
        text.trim_start_matches('-').chars().map(|c| if c.is_ascii_digit() { '9' } else { c }).collect();
    Some((text, format))
}

/// node-oracledb's `err.code` of an Oracle error.
pub fn ora_code(code: i32) -> String {
    format!("ORA-{code:05}")
}

fn get<'r>(row: &'r Row, key: &str) -> &'r Value {
    row.get(key).unwrap_or(&Value::Null)
}

/// `x ?? ''` / `x ?? fallback` for a string column.
fn str_or(v: &Value, fallback: &str) -> String {
    match v {
        Value::Null => fallback.to_string(),
        other => js_string(other),
    }
}

/// `getOracleSchema`: tables of the current user, columns with their primary
/// key flag, and foreign keys (no views, indexes nor routines).
/// `col_rows`: `TABLE_NAME, COLUMN_NAME, DATA_TYPE, NULLABLE, IS_PK`;
/// `fk_rows`: `TABLE_NAME, CONSTRAINT_NAME, COLUMN_NAME, REF_TABLE, REF_COLUMN, DELETE_RULE`.
pub fn build_schema(col_rows: &[Row], fk_rows: &[Row]) -> DbSchema {
    let mut tables: Vec<SchemaItem> = Vec::new();
    let position = |tables: &[SchemaItem], name: &str| tables.iter().position(|t| t.name == name);
    for row in col_rows {
        let table_name = get(row, "TABLE_NAME");
        if !dblumi_driver::value::js_truthy(table_name) {
            continue;
        }
        let table_name = js_string(table_name);
        let idx = match position(&tables, &table_name) {
            Some(i) => i,
            None => {
                tables.push(SchemaItem {
                    name: table_name.clone(),
                    kind: SchemaItemType::Table,
                    comment: String::new(),
                    columns: vec![],
                    indexes: vec![],
                    foreign_keys: vec![],
                    schema: None,
                });
                tables.len() - 1
            }
        };
        tables[idx].columns.push(SchemaColumn {
            name: str_or(get(row, "COLUMN_NAME"), ""),
            data_type: str_or(get(row, "DATA_TYPE"), "unknown"),
            nullable: get(row, "NULLABLE") == &json!("Y"),
            primary_key: get(row, "IS_PK").as_f64() == Some(1.0),
        });
    }
    for row in fk_rows {
        let table_name = get(row, "TABLE_NAME");
        if !dblumi_driver::value::js_truthy(table_name) {
            continue;
        }
        let Some(idx) = position(&tables, &js_string(table_name)) else { continue };
        let constraint = get(row, "CONSTRAINT_NAME");
        let fks = &mut tables[idx].foreign_keys;
        // `find((f) => f.name === constraintName)`: a null name matches no FK.
        let found = match constraint {
            Value::Null => None,
            c => fks.iter().position(|f| f.name == js_string(c)),
        };
        let fk_idx = match found {
            Some(i) => i,
            None => {
                fks.push(SchemaForeignKey {
                    name: str_or(constraint, ""),
                    fields: vec![],
                    referenced_database: json!(""),
                    referenced_table: str_or(get(row, "REF_TABLE"), ""),
                    referenced_fields: vec![],
                    on_delete: json!(str_or(get(row, "DELETE_RULE"), "NO ACTION")),
                    on_update: json!("NO ACTION"),
                });
                fks.len() - 1
            }
        };
        fks[fk_idx].fields.push(str_or(get(row, "COLUMN_NAME"), ""));
        fks[fk_idx].referenced_fields.push(str_or(get(row, "REF_COLUMN"), ""));
    }
    DbSchema { tables, functions: vec![] }
}

/// The `{ function: … }` body of `GET /:id/function/:name` for a USER_OBJECTS
/// row (`OBJECT_NAME`, `OBJECT_TYPE`; `return_type` is always NULL).
pub fn function_json(name: &Value, kind: &Value, return_type: &Value) -> Value {
    let kind = match kind {
        Value::String(s) => Value::String(s.to_lowercase()),
        Value::Null => Value::Null,
        other => Value::String(js_string(other).to_lowercase()),
    };
    json!({
        "name": name,
        "kind": kind,
        "return_type": return_type,
        "source": "",
        "language": "plsql",
        "params": [],
        "arguments": "",
    })
}

/// `getDbStats` for Oracle: banner of `v$version`, `SUM(bytes)` of
/// `user_segments` (each best effort: `None` when the query failed).
pub fn stats_json(version: Option<Value>, size: Option<Value>) -> Value {
    let version = match version {
        Some(Value::Null) | None => Value::Null,
        Some(v) => v,
    };
    // `Number(x) || null`
    let size_bytes = size.map(|v| js_to_number(&v)).filter(|n| *n != 0.0 && !n.is_nan());
    json!({
        "version": version,
        "encoding": Value::Null,
        "timezone": Value::Null,
        "sizePretty": size_bytes.map(|n| Value::String(dblumi_driver::format_bytes(n))).unwrap_or(Value::Null),
        "sizeBytes": size_bytes.map(js_num).unwrap_or(Value::Null),
    })
}

/// `dumpOracle`: the `DBMS_METADATA.GET_DDL` text, then one INSERT per row.
pub fn dump_text(table: &str, ddl: &Value, columns: &[String], rows: &[Row]) -> String {
    let q = |name: &str| quote_ident(KIND, name);
    let ddl = match ddl {
        Value::Null => String::new(),
        other => js_string(other),
    };
    let mut result = format!("-- Table: {}\n{ddl};\n", dump::comment_safe(table));
    if !rows.is_empty() {
        let col_list = columns.iter().map(|c| q(c)).collect::<Vec<_>>().join(", ");
        for row in rows {
            let vals =
                columns.iter().map(|c| dump::escape_value(get(row, c), KIND)).collect::<Vec<_>>().join(", ");
            result.push_str(&format!("INSERT INTO {} ({col_list}) VALUES ({vals});\n", q(table)));
        }
    }
    result
}

/// Row of `(name, value)` pairs where later duplicates were already renamed.
pub fn make_row(names: &[String], values: Vec<Value>) -> Row {
    let mut row = Map::new();
    for (name, value) in names.iter().zip(values) {
        row.insert(name.clone(), value);
    }
    row
}

#[cfg(test)]
mod tests;
