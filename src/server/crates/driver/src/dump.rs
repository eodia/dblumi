//! Dump helpers shared by the SQL drivers (`escapeValue` and `commentSafe` of
//! `routes/connections.ts`). Values are the JSON values a driver produces for
//! its rows, which is what Node's `escapeValue` saw once serialised:
//! numbers, booleans, strings (dates are already ISO strings), Buffers
//! (`{"type":"Buffer","data":[…]}`) and JSON objects/arrays.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::types::DbDriver;
use crate::value::{buffer_bytes, js_number_string};

/// SQL literal of a value for a `INSERT … VALUES (…)` line.
pub fn escape_value(v: &Value, driver: DbDriver) -> String {
    let literal = |s: &str| {
        let s = if driver == DbDriver::Mysql { s.replace('\\', "\\\\") } else { s.to_string() };
        format!("'{}'", s.replace('\'', "''"))
    };
    match v {
        Value::Null => "NULL".into(),
        Value::Number(n) => n.as_f64().map(js_number_string).unwrap_or_else(|| n.to_string()),
        Value::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
        Value::String(s) => literal(s),
        other => match buffer_bytes(other) {
            // Binary columns keep their historical text rendering (Buffer#toString()).
            Some(bytes) => literal(&String::from_utf8_lossy(&bytes)),
            None => literal(&other.to_string()),
        },
    }
}

static NEWLINES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\r\n]+").unwrap());

/// A table name inside a `--` comment: a newline would let it escape the comment.
pub fn comment_safe(name: &str) -> String {
    NEWLINES.replace_all(name, " ").into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::buffer_json;
    use serde_json::json;

    #[test]
    fn escapes_like_node() {
        assert_eq!(escape_value(&Value::Null, DbDriver::Postgresql), "NULL");
        assert_eq!(escape_value(&json!(1.5), DbDriver::Postgresql), "1.5");
        assert_eq!(escape_value(&json!(true), DbDriver::Postgresql), "TRUE");
        assert_eq!(escape_value(&json!("it's"), DbDriver::Postgresql), "'it''s'");
        assert_eq!(escape_value(&json!("a\\"), DbDriver::Mysql), "'a\\\\'");
        assert_eq!(escape_value(&buffer_json(b"hi"), DbDriver::Postgresql), "'hi'");
        assert_eq!(escape_value(&json!({"a":1}), DbDriver::Postgresql), "'{\"a\":1}'");
        assert_eq!(escape_value(&json!({}), DbDriver::Sqlite), "'{}'");
        assert_eq!(comment_safe("a\r\nb"), "a b");
    }
}
