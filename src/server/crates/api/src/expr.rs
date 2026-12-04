//! The declarative side of a request evaluated on the server: `vars.post`
//! expressions and `asserts`, with the semantics of the web client's
//! `asserts.ts` (JavaScript values: `None` is `undefined`), failure messages
//! in French like there.

use std::{collections::HashMap, sync::LazyLock};

use regex::Regex;
use serde_json::{Map, Value};

use crate::send::interpolate;

/// A JavaScript value: `None` is `undefined`.
pub type JsValue = Option<Value>;

const FORBIDDEN: [&str; 3] = ["__proto__", "constructor", "prototype"];

pub const UNARY_OPS: [&str; 12] = [
    "isDefined", "isUndefined", "isNull", "isTruthy", "isFalsy", "isNumber", "isString", "isBoolean", "isArray", "isObject", "isEmpty",
    "isNotEmpty",
];

static ROOT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z_$][A-Za-z0-9_$]*").unwrap());
static DOT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*\.\s*([A-Za-z_$][A-Za-z0-9_$-]*|[0-9]+)").unwrap());
static INDEX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*\[\s*(-?[0-9]+)\s*\]").unwrap());
static SINGLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^\s*\[\s*'((?:[^'\\]|\\.)*)'\s*\]"#).unwrap());
static DOUBLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^\s*\[\s*"((?:[^"\\]|\\.)*)"\s*\]"#).unwrap());
static CALL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*\(\s*\)").unwrap());
static GETTER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^get([A-Z][A-Za-z0-9_]*)$").unwrap());
static ESCAPE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\(.)").unwrap());
static TEMPLATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\{\{[^{}]+\}\}$").unwrap());
static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^-?[0-9]+(\.[0-9]+)?([eE][+-]?[0-9]+)?$").unwrap());
static REGEX_LITERAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)^/(.*)/([a-z]*)$").unwrap());

fn invalid(expr: &str) -> String {
    format!("Expression invalide : {expr}")
}

/// `res.body.items[0]['x-y']` → `["res", "body", "items", "0", "x-y"]`.
pub fn parse_path(expr: &str) -> Result<Vec<String>, String> {
    let s = expr.trim();
    let root = ROOT.find(s).ok_or_else(|| invalid(expr))?;
    let mut keys = vec![root.as_str().to_string()];
    let mut i = root.end();
    while i < s.len() {
        let rest = &s[i..];
        let consumed = if let Some(c) = DOT.captures(rest).or_else(|| INDEX.captures(rest)) {
            keys.push(c[1].to_string());
            c[0].len()
        } else if let Some(c) = SINGLE.captures(rest).or_else(|| DOUBLE.captures(rest)) {
            keys.push(ESCAPE.replace_all(&c[1], "$1").into_owned());
            c[0].len()
        } else if let Some(m) = CALL.find(rest) {
            // `res.getStatus()`-like getters are mapped onto their property.
            let last = keys.pop().unwrap_or_default();
            let prop = GETTER.captures(&last).ok_or_else(|| invalid(expr))?[1].to_string();
            let mut chars = prop.chars();
            let first = chars.next().map(|c| c.to_lowercase().collect::<String>()).unwrap_or_default();
            keys.push(first + chars.as_str());
            m.end()
        } else if rest.trim().is_empty() {
            break;
        } else {
            return Err(invalid(expr));
        };
        i += consumed;
    }
    Ok(keys)
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

fn index_of(key: &str, len: usize) -> Option<usize> {
    let i: i64 = key.parse().ok()?;
    let i = if i < 0 { len as i64 + i } else { i };
    (i >= 0).then_some(i as usize)
}

fn get_prop(obj: &JsValue, key: &str, case_insensitive: bool) -> JsValue {
    if FORBIDDEN.contains(&key) {
        return None;
    }
    match obj.as_ref()? {
        Value::String(s) => {
            if key == "length" {
                return Some(utf16_len(s).into());
            }
            let units: Vec<u16> = s.encode_utf16().collect();
            let i = index_of(key, units.len())?;
            units.get(i).map(|u| Value::String(String::from_utf16_lossy(&[*u])))
        }
        Value::Array(a) => {
            if key == "length" {
                return Some(a.len().into());
            }
            a.get(index_of(key, a.len())?).cloned()
        }
        Value::Object(m) => m.get(key).cloned().or_else(|| {
            let lower = key.to_lowercase();
            case_insensitive.then(|| m.iter().find(|(k, _)| k.to_lowercase() == lower).map(|(_, v)| v.clone())).flatten()
        }),
        _ => None,
    }
}

fn maybe_json(s: &str) -> Option<Value> {
    let t = s.trim();
    if t.starts_with('[') || t.starts_with('{') {
        serde_json::from_str(t).ok()
    } else {
        None
    }
}

/// Evaluates `res.status`, `res.body.a[0].b`, `res.headers['x-total']`,
/// `res.responseTime`, a variable name (`token`, `token.length`) or a `{{variable}}`.
pub fn eval_expr(expr: &str, res: &Value, vars: &HashMap<String, String>) -> Result<JsValue, String> {
    let t = expr.trim();
    if TEMPLATE.is_match(t) {
        return Ok(Some(Value::String(interpolate(t, vars))));
    }
    let keys = parse_path(t)?;
    let root = keys[0].as_str();
    let mut cur: JsValue = if root == "res" {
        Some(res.clone())
    } else if let Some(v) = vars.get(root) {
        Some(Value::String(v.clone()))
    } else {
        return Err(format!("Expression non prise en charge : {expr}"));
    };
    let mut parent = root;
    for (idx, key) in keys[1..].iter().enumerate() {
        let headers = root == "res" && idx == 1 && parent == "headers";
        // A JSON body (or variable) kept as text is still walked into.
        if let Some(Value::String(s)) = &cur {
            if key != "length" && key.parse::<i64>().is_err() {
                if let Some(parsed) = maybe_json(s) {
                    cur = Some(parsed);
                }
            }
        }
        cur = get_prop(&cur, key, headers);
        parent = key;
    }
    Ok(cur)
}

/// JavaScript's `String(n)` for the usual numbers.
pub fn js_number(n: f64) -> String {
    if n.is_nan() {
        "NaN".into()
    } else if n.is_infinite() {
        if n > 0.0 { "Infinity" } else { "-Infinity" }.into()
    } else if n.fract() == 0.0 && n.abs() < 1e21 {
        format!("{n:.0}")
    } else if n.abs() >= 1e21 {
        let s = format!("{n:e}");
        if s.contains("e-") { s } else { s.replace('e', "e+") }
    } else {
        format!("{n}")
    }
}

/// JavaScript's `String(x)`.
pub fn js_string(v: Option<&Value>) -> String {
    match v {
        None => "undefined".into(),
        Some(Value::Null) => "null".into(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => n.as_f64().map(js_number).unwrap_or_else(|| n.to_string()),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| if x.is_null() { String::new() } else { js_string(Some(x)) })
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Object(_)) => "[object Object]".into(),
    }
}

/// A number as JSON: integral ones without a fraction.
fn number_value(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() < 9_007_199_254_740_992.0 {
        Value::from(n as i64)
    } else {
        Value::from(n)
    }
}

/// `200` → 200, `"x"` → "x", `true`, `null`, `[1,2]`; anything else stays a string.
pub fn parse_assert_value(raw: &str) -> JsValue {
    let t = raw.trim();
    if t.is_empty() {
        return Some(Value::String(String::new()));
    }
    if NUMBER.is_match(t) {
        if let Ok(n) = t.parse::<f64>() {
            return Some(number_value(n));
        }
    }
    match t {
        "true" => return Some(Value::Bool(true)),
        "false" => return Some(Value::Bool(false)),
        "null" => return Some(Value::Null),
        "undefined" => return None,
        _ => {}
    }
    let quoted = |q: char| t.len() >= 2 && t.starts_with(q) && t.ends_with(q);
    if quoted('"') {
        return Some(serde_json::from_str::<Value>(t).unwrap_or_else(|_| Value::String(t[1..t.len() - 1].to_string())));
    }
    if quoted('\'') {
        return Some(Value::String(t[1..t.len() - 1].to_string()));
    }
    if t.starts_with('[') || t.starts_with('{') {
        return Some(serde_json::from_str(t).unwrap_or_else(|_| Value::String(t.to_string())));
    }
    Some(Value::String(t.to_string()))
}

fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(a, b)| same(a, b)),
        (Value::Object(x), Value::Object(y)) => x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w))),
        _ => a == b,
    }
}

pub fn deep_equal(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => same(a, b),
        _ => false,
    }
}

fn primitive(v: Option<&Value>) -> bool {
    matches!(v, Some(Value::String(_) | Value::Number(_) | Value::Bool(_)))
}

fn loose_equal(a: Option<&Value>, b: Option<&Value>) -> bool {
    deep_equal(a, b) || (primitive(a) && primitive(b) && js_string(a) == js_string(b))
}

fn fmt(v: Option<&Value>) -> String {
    match v {
        None => "undefined".into(),
        Some(Value::String(s)) => Value::String(s.clone()).to_string(),
        Some(other) => {
            let s = other.to_string();
            if s.chars().count() > 200 {
                s.chars().take(200).collect::<String>() + "…"
            } else {
                s
            }
        }
    }
}

fn to_regex(raw: &str) -> Result<Regex, String> {
    let (pattern, flags) = match REGEX_LITERAL.captures(raw) {
        Some(c) => (c[1].to_string(), c[2].to_string()),
        None => (raw.to_string(), String::new()),
    };
    let inline: String = flags.chars().filter(|f| matches!(f, 'i' | 'm' | 's')).collect();
    let full = if inline.is_empty() { pattern } else { format!("(?{inline}){pattern}") };
    Regex::new(&full).map_err(|_| format!("Expression régulière invalide : {raw}"))
}

fn size_of(v: Option<&Value>) -> Option<usize> {
    match v? {
        Value::String(s) => Some(utf16_len(s)),
        Value::Array(a) => Some(a.len()),
        Value::Object(m) => Some(m.len()),
        _ => None,
    }
}

fn is_empty_value(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => s.is_empty(),
        Some(Value::Array(a)) => a.is_empty(),
        Some(Value::Object(m)) => m.is_empty(),
        _ => false,
    }
}

fn contains_value(actual: Option<&Value>, expected: Option<&Value>) -> bool {
    match actual {
        Some(Value::String(s)) => s.contains(&js_string(expected)),
        Some(Value::Array(a)) => a.iter().any(|x| loose_equal(Some(x), expected)),
        Some(Value::Object(m)) => m.contains_key(&js_string(expected)),
        _ => false,
    }
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// JavaScript's `Number(x)` for a number or a string, else NaN.
fn num(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(s)) if !s.trim().is_empty() => {
            let t = s.trim();
            match t.trim_start_matches(['+', '-']) {
                "Infinity" => {
                    if t.starts_with('-') {
                        f64::NEG_INFINITY
                    } else {
                        f64::INFINITY
                    }
                }
                body if body.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-')) => t.parse().unwrap_or(f64::NAN),
                _ => f64::NAN,
            }
        }
        _ => f64::NAN,
    }
}

/// `None` when the assertion holds, else the reason (in French).
pub fn check_assert(op: &str, actual: Option<&Value>, raw_value: &str) -> Option<String> {
    let expected = parse_assert_value(raw_value);
    let expected = expected.as_ref();
    let got = format!("obtenu {}", fmt(actual));
    let fail = |ok: bool, message: String| if ok { None } else { Some(message) };
    match op {
        "eq" => fail(loose_equal(actual, expected), format!("attendu {}, {got}", fmt(expected))),
        "neq" => fail(!loose_equal(actual, expected), format!("attendu une valeur différente de {}", fmt(expected))),
        "gt" | "gte" | "lt" | "lte" => {
            let (a, b) = (num(actual), num(expected));
            if a.is_nan() || b.is_nan() {
                return Some(format!("comparaison numérique impossible ({}, {})", fmt(actual), fmt(expected)));
            }
            let (ok, sign) = match op {
                "gt" => (a > b, ">"),
                "gte" => (a >= b, "≥"),
                "lt" => (a < b, "<"),
                _ => (a <= b, "≤"),
            };
            fail(ok, format!("attendu {sign} {}, {got}", js_number(b)))
        }
        "contains" => fail(contains_value(actual, expected), format!("attendu contenant {}, {got}", fmt(expected))),
        "notContains" => fail(!contains_value(actual, expected), format!("attendu ne contenant pas {}, {got}", fmt(expected))),
        "matches" => {
            let pattern = match expected {
                Some(Value::String(s)) => s.clone(),
                _ => raw_value.trim().to_string(),
            };
            match to_regex(&pattern) {
                Ok(re) => fail(re.is_match(&js_string(actual)), format!("attendu correspondant à {pattern}, {got}")),
                Err(e) => Some(e),
            }
        }
        "startsWith" | "endsWith" => {
            let needle = js_string(expected);
            let ok = match actual {
                Some(Value::String(s)) if op == "startsWith" => s.starts_with(&needle),
                Some(Value::String(s)) => s.ends_with(&needle),
                _ => false,
            };
            let what = if op == "startsWith" { "commençant par" } else { "finissant par" };
            fail(ok, format!("attendu {what} {}, {got}", fmt(Some(&Value::String(needle.clone())))))
        }
        "length" => {
            let n = size_of(actual);
            let ok = n.is_some_and(|n| n as f64 == num(expected));
            fail(ok, format!("longueur attendue {}, obtenue {}", fmt(expected), n.map(|n| n.to_string()).unwrap_or_else(|| "aucune".into())))
        }
        "isDefined" => fail(actual.is_some(), "valeur indéfinie".into()),
        "isUndefined" => fail(actual.is_none(), format!("attendu undefined, {got}")),
        "isNull" => fail(matches!(actual, Some(Value::Null)), format!("attendu null, {got}")),
        "isTruthy" => fail(truthy(actual), format!("attendu une valeur vraie, {got}")),
        "isFalsy" => fail(!truthy(actual), format!("attendu une valeur fausse, {got}")),
        "isNumber" => fail(matches!(actual, Some(Value::Number(_))), format!("attendu un nombre, {got}")),
        "isString" => fail(matches!(actual, Some(Value::String(_))), format!("attendu une chaîne, {got}")),
        "isBoolean" => fail(matches!(actual, Some(Value::Bool(_))), format!("attendu un booléen, {got}")),
        "isArray" => fail(matches!(actual, Some(Value::Array(_))), format!("attendu un tableau, {got}")),
        "isObject" => fail(matches!(actual, Some(Value::Object(_))), format!("attendu un objet, {got}")),
        "isEmpty" => fail(is_empty_value(actual), format!("attendu vide, {got}")),
        "isNotEmpty" => fail(!is_empty_value(actual), format!("attendu non vide, {got}")),
        other => Some(format!("opérateur inconnu : {other}")),
    }
}

pub fn assert_name(expr: &str, op: &str, value: &str) -> String {
    if UNARY_OPS.contains(&op) {
        format!("{expr} {op}")
    } else {
        format!("{expr} {op} {value}").trim().to_string()
    }
}

/// One assertion's outcome.
#[derive(Clone, Debug, PartialEq)]
pub struct AssertResult {
    pub name: String,
    pub passed: bool,
    pub error: Option<String>,
}

impl AssertResult {
    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("name".into(), self.name.clone().into());
        m.insert("passed".into(), self.passed.into());
        if let Some(e) = &self.error {
            m.insert("error".into(), e.clone().into());
        }
        Value::Object(m)
    }
}

fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

/// The enabled assertions of a request (`ApiAssert[]`) checked on `res`.
pub fn run_asserts(asserts: &Value, res: &Value, vars: &HashMap<String, String>) -> Vec<AssertResult> {
    asserts
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .filter(|a| a.get("enabled").and_then(Value::as_bool).unwrap_or(true) && !str_of(a, "expr").trim().is_empty())
        .map(|a| {
            let (expr, op, value) = (str_of(a, "expr"), str_of(a, "op"), str_of(a, "value"));
            let name = assert_name(expr, op, value);
            let error = match eval_expr(expr, res, vars) {
                Ok(actual) => check_assert(op, actual.as_ref(), &interpolate(value, vars)),
                Err(e) => Some(e),
            };
            AssertResult { name, passed: error.is_none(), error }
        })
        .collect()
}

/// A `vars.post` value as stored in a variable.
pub fn stringify(v: &JsValue) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

/// The `res` of the expressions, from a send's response: headers by
/// lower-case name, a JSON body parsed, a binary one `null`.
pub fn script_response(response: &Value) -> Value {
    let mut headers = Map::new();
    for h in response.get("headers").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]) {
        let (Some(name), Some(value)) = (h.get(0).and_then(Value::as_str), h.get(1).and_then(Value::as_str)) else { continue };
        let key = name.to_lowercase();
        let joined = match headers.get(&key).and_then(Value::as_str) {
            Some(prev) => format!("{prev}, {value}"),
            None => value.to_string(),
        };
        headers.insert(key, joined.into());
    }
    let body = match response.get("body").and_then(Value::as_str) {
        Some(text) => serde_json::from_str::<Value>(text).unwrap_or_else(|_| Value::String(text.to_string())),
        None if response.get("bodyBase64").is_some() => Value::Null,
        None => Value::String(String::new()),
    };
    serde_json::json!({
        "status": response.get("status").cloned().unwrap_or(0.into()),
        "statusText": response.get("statusText").cloned().unwrap_or("".into()),
        "headers": headers,
        "body": body,
        "responseTime": response.get("durationMs").cloned().unwrap_or(0.into()),
        "size": response.get("sizeBytes").cloned().unwrap_or(0.into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn res() -> Value {
        json!({
            "status": 200,
            "statusText": "OK",
            "headers": { "content-type": "application/json", "x-total": "42" },
            "body": { "items": [{ "id": 7, "name": "a" }, { "id": 8 }], "token": "abc", "raw": "{\"n\":1}", "empty": [] },
            "responseTime": 12,
        })
    }

    fn vars() -> HashMap<String, String> {
        HashMap::from([("token".to_string(), "secret".to_string()), ("json".to_string(), "{\"a\":[1,2]}".to_string())])
    }

    fn eval(e: &str) -> JsValue {
        eval_expr(e, &res(), &vars()).unwrap()
    }

    #[test]
    fn paths_are_parsed_like_the_client() {
        assert_eq!(parse_path("res.body.items[0]['x-y']").unwrap(), ["res", "body", "items", "0", "x-y"]);
        assert_eq!(parse_path(r#"res.headers["a\"b"]"#).unwrap(), ["res", "headers", "a\"b"]);
        assert_eq!(parse_path("res.getStatus()").unwrap(), ["res", "status"]);
        assert_eq!(parse_path(" res . body [ -1 ] ").unwrap(), ["res", "body", "-1"]);
        assert!(parse_path("res.body +").is_err());
        assert!(parse_path("res.foo()").is_err());
        assert!(parse_path("1abc").is_err());
    }

    #[test]
    fn expressions_walk_the_response_and_the_variables() {
        assert_eq!(eval("res.status"), Some(json!(200)));
        assert_eq!(eval("res.getStatus()"), Some(json!(200)));
        assert_eq!(eval("res.body.items[0].name"), Some(json!("a")));
        assert_eq!(eval("res.body.items[-1].id"), Some(json!(8)));
        assert_eq!(eval("res.body.items.length"), Some(json!(2)));
        assert_eq!(eval("res.headers['X-Total']"), Some(json!("42")));
        assert_eq!(eval("res.body.Token"), None, "only headers are case-insensitive");
        assert_eq!(eval("res.body.raw.n"), Some(json!(1)), "JSON text is walked into");
        assert_eq!(eval("res.body.missing.deep"), None);
        assert_eq!(eval("res.body.constructor"), None);
        assert_eq!(eval("res.responseTime"), Some(json!(12)));
        assert_eq!(eval("token"), Some(json!("secret")));
        assert_eq!(eval("token.length"), Some(json!(6)));
        assert_eq!(eval("json.a[1]"), Some(json!(2)));
        assert_eq!(eval("{{token}}"), Some(json!("secret")));
        assert_eq!(eval_expr("nope.x", &res(), &vars()).unwrap_err(), "Expression non prise en charge : nope.x");
    }

    #[test]
    fn assert_values_are_parsed() {
        assert_eq!(parse_assert_value("200"), Some(json!(200)));
        assert_eq!(parse_assert_value("1.5"), Some(json!(1.5)));
        assert_eq!(parse_assert_value("'x'"), Some(json!("x")));
        assert_eq!(parse_assert_value("\"a\\nb\""), Some(json!("a\nb")));
        assert_eq!(parse_assert_value("[1, 2]"), Some(json!([1, 2])));
        assert_eq!(parse_assert_value("undefined"), None);
        assert_eq!(parse_assert_value("null"), Some(Value::Null));
        assert_eq!(parse_assert_value("  "), Some(json!("")));
        assert_eq!(parse_assert_value("{bad"), Some(json!("{bad")));
    }

    fn check(op: &str, actual: Value, raw: &str) -> Option<String> {
        check_assert(op, Some(&actual), raw)
    }

    #[test]
    fn operators_follow_the_client() {
        assert_eq!(check("eq", json!(200), "200"), None);
        assert_eq!(check("eq", json!("200"), "200"), None, "loose equality");
        assert_eq!(check("eq", json!({ "a": [1] }), "{\"a\": [1.0]}"), None);
        assert_eq!(check("eq", json!(201), "200").unwrap(), "attendu 200, obtenu 201");
        assert_eq!(check("neq", json!("x"), "'x'").unwrap(), "attendu une valeur différente de \"x\"");
        assert_eq!(check("gt", json!(5), "3"), None);
        assert_eq!(check("lte", json!("10"), "9").unwrap(), "attendu ≤ 9, obtenu \"10\"");
        assert_eq!(check("gt", json!("abc"), "1").unwrap(), "comparaison numérique impossible (\"abc\", 1)");
        assert_eq!(check("contains", json!("hello"), "ell"), None);
        assert_eq!(check("contains", json!([1, 2]), "2"), None);
        assert_eq!(check("contains", json!({ "k": 1 }), "k"), None);
        assert_eq!(check("notContains", json!([1, 2]), "3"), None);
        assert_eq!(check("matches", json!("abc-123"), "/^ABC-\\d+$/i"), None);
        assert_eq!(check("matches", json!("x"), "/(/").unwrap(), "Expression régulière invalide : /(/");
        assert_eq!(check("startsWith", json!("Bearer x"), "Bearer"), None);
        assert_eq!(check("endsWith", json!(12), "2").unwrap(), "attendu finissant par \"2\", obtenu 12");
        assert_eq!(check("length", json!([1, 2, 3]), "3"), None);
        assert_eq!(check("length", json!(3), "3").unwrap(), "longueur attendue 3, obtenue aucune");
        assert_eq!(check_assert("isDefined", None, "").unwrap(), "valeur indéfinie");
        assert_eq!(check_assert("isUndefined", None, ""), None);
        assert_eq!(check("isNull", Value::Null, ""), None);
        assert_eq!(check("isTruthy", json!(0), "").unwrap(), "attendu une valeur vraie, obtenu 0");
        assert_eq!(check("isFalsy", json!(""), ""), None);
        assert_eq!(check("isNumber", json!(1.5), ""), None);
        assert_eq!(check("isString", json!(1), "").unwrap(), "attendu une chaîne, obtenu 1");
        assert_eq!(check("isBoolean", json!(false), ""), None);
        assert_eq!(check("isArray", json!({}), "").unwrap(), "attendu un tableau, obtenu {}");
        assert_eq!(check("isObject", json!([]), "").unwrap(), "attendu un objet, obtenu []");
        assert_eq!(check("isEmpty", json!([]), ""), None);
        assert_eq!(check("isNotEmpty", json!(""), "").unwrap(), "attendu non vide, obtenu \"\"");
        assert_eq!(check("nope", json!(1), "").unwrap(), "opérateur inconnu : nope");
    }

    #[test]
    fn asserts_run_on_the_response() {
        let asserts = json!([
            { "expr": "res.status", "op": "eq", "value": "200", "enabled": true },
            { "expr": "res.body.token", "op": "eq", "value": "{{expected}}", "enabled": true },
            { "expr": "res.body.items", "op": "isArray", "value": "", "enabled": true },
            { "expr": "res.status", "op": "eq", "value": "500", "enabled": false },
            { "expr": "  ", "op": "eq", "value": "1", "enabled": true },
            { "expr": "res.body +", "op": "eq", "value": "1", "enabled": true },
        ]);
        let vars = HashMap::from([("expected".to_string(), "abc".to_string())]);
        let out = run_asserts(&asserts, &res(), &vars);
        assert_eq!(out.len(), 4);
        assert_eq!(out[0], AssertResult { name: "res.status eq 200".into(), passed: true, error: None });
        assert!(out[1].passed, "{:?}", out[1]);
        assert_eq!(out[2].name, "res.body.items isArray");
        assert_eq!(out[3].error.as_deref(), Some("Expression invalide : res.body +"));
    }

    #[test]
    fn responses_become_script_responses() {
        let r = script_response(&json!({
            "status": 201, "statusText": "Created", "durationMs": 5, "sizeBytes": 9,
            "headers": [["Set-Cookie", "a=1"], ["set-cookie", "b=2"], ["Content-Type", "application/json"]],
            "body": "{\"id\":3}",
        }));
        assert_eq!(r["headers"]["set-cookie"], "a=1, b=2");
        assert_eq!(r["body"]["id"], 3);
        assert_eq!(r["responseTime"], 5);
        assert_eq!(r["size"], 9);
        assert_eq!(script_response(&json!({ "body": "plain" }))["body"], "plain");
        assert_eq!(script_response(&json!({ "bodyBase64": "AAA=" }))["body"], Value::Null);
        assert_eq!(stringify(&Some(json!({ "a": 1 }))), "{\"a\":1}");
        assert_eq!(stringify(&None), "");
        assert_eq!(js_string(Some(&json!([1, null, "x"]))), "1,,x");
        assert_eq!(js_number(1e21), "1e+21");
        assert_eq!(js_number(2.5), "2.5");
    }
}
