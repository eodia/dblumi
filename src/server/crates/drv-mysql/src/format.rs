//! Client-side placeholder substitution of mysql2's `conn.query(sql, values)`
//! (`SqlString.format` / `SqlString.escape` of the `sqlstring` package, with
//! `stringifyObjects: false`). Like `sqlstring`, `?` / `??` are replaced
//! wherever they appear, string literals included.

use dblumi_driver::value::{buffer_bytes, js_number_string, js_string};
use serde_json::Value;

/// `SqlString.escapeString`.
pub fn escape_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for c in s.chars() {
        match c {
            '\0' => out.push_str("\\0"),
            '\u{8}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\u{1a}' => out.push_str("\\Z"),
            '"' => out.push_str("\\\""),
            '\'' => out.push_str("\\'"),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

/// `SqlString.escapeId`: backticks doubled, `a.b` qualified as `` `a`.`b` ``.
pub fn escape_id(v: &Value) -> String {
    match v {
        Value::Array(items) => items.iter().map(escape_id).collect::<Vec<_>>().join(", "),
        other => {
            let s = match other {
                Value::String(s) => s.clone(),
                v => js_string(v),
            };
            format!("`{}`", s.replace('`', "``").replace('.', "`.`"))
        }
    }
}

/// `SqlString.escape(val, stringifyObjects)`. Buffers arrive as their JSON
/// form (`{"type":"Buffer","data":[…]}`) and become `X'…'`.
pub fn escape(v: &Value, stringify_objects: bool) -> String {
    match v {
        Value::Null => "NULL".into(),
        Value::Bool(b) => if *b { "true" } else { "false" }.into(),
        Value::Number(n) => n.as_f64().map(js_number_string).unwrap_or_else(|| n.to_string()),
        Value::String(s) => escape_string(s),
        Value::Array(items) => items
            .iter()
            .map(|x| match x {
                Value::Array(_) => format!("({})", escape(x, true)),
                x => escape(x, true),
            })
            .collect::<Vec<_>>()
            .join(", "),
        Value::Object(o) => {
            if let Some(bytes) = buffer_bytes(v) {
                let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
                return format!("X{}", escape_string(&hex));
            }
            if stringify_objects {
                return escape_string("[object Object]");
            }
            o.iter()
                .map(|(k, val)| format!("{} = {}", escape_id(&Value::String(k.clone())), escape(val, true)))
                .collect::<Vec<_>>()
                .join(", ")
        }
    }
}

/// `SqlString.format(sql, values)`: each `?` takes the next value (escaped),
/// each `??` the next identifier; runs of three or more `?` are left alone.
pub fn format(sql: &str, values: &[Value]) -> String {
    if values.is_empty() {
        return sql.to_string();
    }
    let mut out = String::with_capacity(sql.len());
    let mut chunk = 0;
    let mut used = 0;
    let bytes = sql.as_bytes();
    let mut i = 0;
    while i < bytes.len() && used < values.len() {
        if bytes[i] != b'?' {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && bytes[i] == b'?' {
            i += 1;
        }
        let len = i - start;
        if len > 2 {
            continue;
        }
        let value = if len == 2 { escape_id(&values[used]) } else { escape(&values[used], false) };
        out.push_str(&sql[chunk..start]);
        out.push_str(&value);
        chunk = i;
        used += 1;
    }
    if chunk == 0 {
        return sql.to_string();
    }
    out.push_str(&sql[chunk..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use dblumi_driver::value::buffer_json;
    use serde_json::json;

    #[test]
    fn escapes_like_sqlstring() {
        assert_eq!(escape(&json!("it's \"a\"\n\\"), false), r#"'it\'s \"a\"\n\\'"#);
        assert_eq!(escape(&json!(null), false), "NULL");
        assert_eq!(escape(&json!(true), false), "true");
        assert_eq!(escape(&json!(1.5), false), "1.5");
        assert_eq!(escape(&json!(3.0), false), "3");
        assert_eq!(escape(&buffer_json(&[0xab, 1]), false), "X'ab01'");
        assert_eq!(escape(&json!([1, "a", [2, 3]]), false), "1, 'a', (2, 3)");
        assert_eq!(escape(&json!({"a": 1, "b": {"c": 2}}), false), "`a` = 1, `b` = '[object Object]'");
        assert_eq!(escape_id(&json!("s.t`x")), "`s`.`t``x`");
    }

    #[test]
    fn formats_placeholders() {
        assert_eq!(format("SELECT ? AS a, ?? FROM t WHERE x = ?", &[json!("o'k"), json!("col"), json!(2)]),
            "SELECT 'o\\'k' AS a, `col` FROM t WHERE x = 2");
        assert_eq!(format("SELECT ?", &[]), "SELECT ?");
        assert_eq!(format("SELECT ???, ?", &[json!(1)]), "SELECT ???, 1");
        assert_eq!(format("SELECT ?, ?", &[json!(1)]), "SELECT 1, ?");
        assert_eq!(format("INSERT INTO t VALUES (?, ?), (?, ?)", &[json!(1), json!(null), json!(2), json!("x")]),
            "INSERT INTO t VALUES (1, NULL), (2, 'x')");
    }
}
