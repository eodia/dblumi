//! Helpers that reproduce how Node/JSON.stringify renders driver values, so
//! every driver produces the exact JSON the Node API used to send.

use serde_json::{Map, Number, Value};

/// A JS `number` as JSON: integral values print without a fraction (like
/// `JSON.stringify(5)` → `5`), non-finite ones become `null`.
pub fn js_num(n: f64) -> Value {
    if !n.is_finite() {
        return Value::Null;
    }
    if n.fract() == 0.0 && n.abs() < 9.007_199_254_740_992e15 {
        return Value::Number(Number::from(n as i64));
    }
    Number::from_f64(n).map(Value::Number).unwrap_or(Value::Null)
}

/// Node `Buffer#toJSON()`: `{"type":"Buffer","data":[…]}`.
pub fn buffer_json(bytes: &[u8]) -> Value {
    let mut m = Map::new();
    m.insert("type".into(), Value::String("Buffer".into()));
    m.insert("data".into(), Value::Array(bytes.iter().map(|b| Value::from(*b)).collect()));
    Value::Object(m)
}

/// Bytes of a value shaped like [`buffer_json`], if it is one.
pub fn buffer_bytes(v: &Value) -> Option<Vec<u8>> {
    let o = v.as_object()?;
    if o.get("type")?.as_str()? != "Buffer" {
        return None;
    }
    o.get("data")?.as_array()?.iter().map(|b| b.as_u64().and_then(|b| u8::try_from(b).ok())).collect()
}

/// JS `String(n)` for a number.
pub fn js_number_string(n: f64) -> String {
    if n.is_nan() {
        return "NaN".into();
    }
    if n.is_infinite() {
        return if n > 0.0 { "Infinity".into() } else { "-Infinity".into() };
    }
    if n == 0.0 {
        return "0".into();
    }
    let abs = n.abs();
    if abs >= 1e21 || abs < 1e-6 {
        // Rust: "1e21" / "1.5e-7"; JS: "1e+21" / "1.5e-7".
        let s = format!("{n:e}");
        return match s.split_once('e') {
            Some((mantissa, exp)) if !exp.starts_with('-') => format!("{mantissa}e+{exp}"),
            _ => s,
        };
    }
    format!("{n}")
}

/// JS `Number(value)` for a JSON value (`Number("12")` → 12, `Number(null)` → 0,
/// `Number("x")` → NaN).
pub fn js_to_number(v: &Value) -> f64 {
    match v {
        Value::Null => 0.0,
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                return 0.0;
            }
            let lower = t.to_ascii_lowercase();
            let radix = |p: &str, r: u32| u64::from_str_radix(&t[p.len()..], r).map(|n| n as f64).unwrap_or(f64::NAN);
            if lower.starts_with("0x") {
                return radix("0x", 16);
            }
            if lower.starts_with("0o") {
                return radix("0o", 8);
            }
            if lower.starts_with("0b") {
                return radix("0b", 2);
            }
            match t {
                "Infinity" | "+Infinity" => f64::INFINITY,
                "-Infinity" => f64::NEG_INFINITY,
                _ if lower.contains("inf") || lower.contains("nan") => f64::NAN,
                _ => t.parse::<f64>().unwrap_or(f64::NAN),
            }
        }
        Value::Array(a) => match a.len() {
            0 => 0.0,
            1 => js_to_number(&a[0]),
            _ => f64::NAN,
        },
        Value::Object(_) => f64::NAN,
    }
}

/// JS `String(value)` for a JSON value (`String(null)` → "null", objects →
/// "[object Object]", arrays joined with ",").
pub fn js_string(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.as_f64().map(js_number_string).unwrap_or_else(|| n.to_string()),
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .map(|x| if x.is_null() { String::new() } else { js_string(x) })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".into(),
    }
}

/// JS truthiness of a JSON value.
pub fn js_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_render_like_js() {
        assert_eq!(js_num(5.0), Value::from(5));
        assert_eq!(js_num(1.5).to_string(), "1.5");
        assert_eq!(js_num(f64::NAN), Value::Null);
        assert_eq!(js_number_string(1e21), "1e+21");
        assert_eq!(js_number_string(1e20), "100000000000000000000");
        assert_eq!(js_number_string(0.1), "0.1");
        assert_eq!(js_number_string(1.5e-7), "1.5e-7");
        assert_eq!(js_to_number(&Value::from("42")), 42.0);
        assert!(js_to_number(&Value::from("x")).is_nan());
        assert_eq!(buffer_json(&[1, 2]).to_string(), r#"{"type":"Buffer","data":[1,2]}"#);
        assert_eq!(buffer_bytes(&buffer_json(&[1, 2])), Some(vec![1, 2]));
    }
}
