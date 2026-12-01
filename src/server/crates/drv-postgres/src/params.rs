//! `$n` parameters inlined as text literals. node-pg sends parameters as
//! untyped text; an `E'…'` literal is the same untyped text to the server, and
//! keeps every result on the simple protocol (text values, pg-types parsing).

use std::sync::LazyLock;

use dblumi_driver::scan::{mask_sql, scan_options_for};
use dblumi_driver::value::{buffer_bytes, js_number_string};
use dblumi_driver::{DbDriver, DriverError, DriverResult};
use regex::Regex;
use serde_json::Value;

static PLACEHOLDER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\$(\d+)").unwrap());

/// An `E'…'` literal (backslashes and quotes escaped).
pub fn literal(text: &str) -> String {
    format!("E'{}'", text.replace('\\', "\\\\").replace('\'', "''"))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// node-pg `prepareValue` (`None` for null).
fn prepare_value(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::Bool(b) => Some(b.to_string()),
        Value::Number(n) => Some(n.as_f64().map(js_number_string).unwrap_or_else(|| n.to_string())),
        Value::String(s) => Some(s.clone()),
        Value::Array(items) => Some(array_string(items)),
        Value::Object(_) => match buffer_bytes(v) {
            Some(bytes) => Some(format!("\\x{}", hex(&bytes))),
            None => Some(v.to_string()),
        },
    }
}

/// node-pg `arrayString`.
fn array_string(items: &[Value]) -> String {
    let mut out = String::from("{");
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        match item {
            Value::Null => out.push_str("NULL"),
            Value::Array(inner) => out.push_str(&array_string(inner)),
            other => {
                let text = match buffer_bytes(other) {
                    Some(bytes) => format!("\\\\x{}", hex(&bytes)),
                    None => prepare_value(other).unwrap_or_default(),
                };
                out.push('"');
                out.push_str(&text.replace('\\', "\\\\").replace('"', "\\\""));
                out.push('"');
            }
        }
    }
    out.push('}');
    out
}

/// Replaces `$1…$n` outside literals, comments and quoted identifiers.
pub fn bind(sql: &str, params: &[Value]) -> DriverResult<String> {
    if params.is_empty() {
        return Ok(sql.to_string());
    }
    let masked = mask_sql(sql, scan_options_for(Some(DbDriver::Postgresql)));
    let bytes = masked.as_bytes();
    let mut out = String::with_capacity(sql.len());
    let mut last = 0;
    for caps in PLACEHOLDER.captures_iter(&masked) {
        let m = caps.get(0).unwrap();
        let prev = m.start().checked_sub(1).map(|i| bytes[i]);
        if matches!(prev, Some(b) if b.is_ascii_alphanumeric() || b == b'_' || b == b'$') {
            continue;
        }
        let n: usize = caps[1].parse().unwrap_or(0);
        let Some(value) = n.checked_sub(1).and_then(|i| params.get(i)) else {
            return Err(DriverError::new(format!(
                "bind message supplies {} parameters, but prepared statement \"\" requires {n}",
                params.len()
            ))
            .with_code("08P01"));
        };
        out.push_str(&sql[last..m.start()]);
        out.push_str(&prepare_value(value).map(|t| literal(&t)).unwrap_or_else(|| "NULL".into()));
        last = m.end();
    }
    out.push_str(&sql[last..]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn binds_outside_literals() {
        let sql = "SELECT $1, '$2', \"$1\", $2::int, x$1 -- $1\nFROM t WHERE a = $$ $1 $$";
        let bound = bind(sql, &[json!("it's \\ ok"), json!(5)]).unwrap();
        assert_eq!(bound, "SELECT E'it''s \\\\ ok', '$2', \"$1\", E'5'::int, x$1 -- $1\nFROM t WHERE a = $$ $1 $$");
        assert_eq!(bind("SELECT $1", &[Value::Null]).unwrap(), "SELECT NULL");
        assert_eq!(bind("SELECT $1", &[json!([1, null, "a\"b", [true]])]).unwrap(), "SELECT E'{\"1\",NULL,\"a\\\\\"b\",{\"true\"}}'");
        assert!(bind("SELECT $2", &[json!(1)]).is_err());
        assert_eq!(bind("SELECT $1", &[]).unwrap(), "SELECT $1");
    }
}
