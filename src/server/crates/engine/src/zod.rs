//! The few zod 3 schemas of routes/connections.ts and routes/query.ts, checked
//! by hand with zod's issue shapes and messages (answered by
//! `@hono/zod-validator` as `{ success: false, error: { issues, name } }`).
//!
//! zod reports every issue of an object; a refinement (`superRefine`) only
//! runs when no field was *aborted* (wrong type, bad enum value): failed
//! length/range checks merely make the result dirty.

use std::sync::LazyLock;

use dblumi_base::ApiError;
use regex::Regex;
use serde_json::{json, Map, Value};

static UUID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$").unwrap()
});

pub fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

pub fn type_name(v: Option<&Value>) -> &'static str {
    match v {
        None => "undefined",
        Some(Value::Null) => "null",
        Some(Value::Bool(_)) => "boolean",
        Some(Value::Number(_)) => "number",
        Some(Value::String(_)) => "string",
        Some(Value::Array(_)) => "array",
        Some(Value::Object(_)) => "object",
    }
}

/// Path segment of an issue.
#[derive(Clone)]
pub enum Seg {
    Key(String),
    Index(usize),
}

impl From<&str> for Seg {
    fn from(s: &str) -> Self {
        Seg::Key(s.to_string())
    }
}

fn path_json(path: &[Seg]) -> Value {
    Value::Array(
        path.iter()
            .map(|s| match s {
                Seg::Key(k) => Value::String(k.clone()),
                Seg::Index(i) => json!(i),
            })
            .collect(),
    )
}

pub struct Zod<'a> {
    body: &'a Value,
    issues: Vec<Value>,
    aborted: bool,
}

impl<'a> Zod<'a> {
    pub fn new(body: &'a Value) -> Self {
        let mut z = Self { body, issues: Vec::new(), aborted: false };
        if !body.is_object() {
            z.invalid_type(&[], "object", Some(body));
        }
        z
    }

    pub fn ok(&self) -> bool {
        self.issues.is_empty()
    }

    /// No field was aborted: zod then runs the object's refinements.
    pub fn refinable(&self) -> bool {
        !self.aborted
    }

    pub fn get(&self, key: &str) -> Option<&'a Value> {
        let body: &'a Value = self.body;
        body.as_object().and_then(|o| o.get(key))
    }

    fn push(&mut self, issue: Value) {
        self.issues.push(issue);
    }

    fn invalid_type(&mut self, path: &[Seg], expected: &str, received: Option<&Value>) {
        let received = type_name(received);
        let message = if received == "undefined" {
            "Required".to_string()
        } else {
            format!("Expected {expected}, received {received}")
        };
        self.aborted = true;
        self.push(json!({
            "code": "invalid_type", "expected": expected, "received": received,
            "path": path_json(path), "message": message,
        }));
    }

    /// `ctx.addIssue({ code: 'custom', message, path })`.
    pub fn custom(&mut self, key: &str, message: &str) {
        self.push(json!({ "code": "custom", "message": message, "path": [key] }));
    }

    fn check_string(&mut self, path: &[Seg], s: &str, min: Option<usize>, max: Option<usize>) {
        let len = js_len(s);
        if let Some(min) = min {
            if len < min {
                self.push(json!({
                    "code": "too_small", "minimum": min, "type": "string", "inclusive": true, "exact": false,
                    "message": format!("String must contain at least {min} character(s)"), "path": path_json(path),
                }));
            }
        }
        if let Some(max) = max {
            if len > max {
                self.push(json!({
                    "code": "too_big", "maximum": max, "type": "string", "inclusive": true, "exact": false,
                    "message": format!("String must contain at most {max} character(s)"), "path": path_json(path),
                }));
            }
        }
    }

    fn string_at(&mut self, path: &[Seg], v: Option<&'a Value>, min: Option<usize>, max: Option<usize>) -> Option<String> {
        match v {
            Some(Value::String(s)) => {
                self.check_string(path, s, min, max);
                Some(s.clone())
            }
            other => {
                self.invalid_type(path, "string", other);
                None
            }
        }
    }

    /// `z.string().min(min).max(max)`, required.
    pub fn string(&mut self, key: &str, min: Option<usize>, max: Option<usize>) -> Option<String> {
        let v = self.get(key);
        self.string_at(&[key.into()], v, min, max)
    }

    /// `z.string()….optional()`.
    pub fn opt_string(&mut self, key: &str, min: Option<usize>, max: Option<usize>) -> Option<String> {
        match self.get(key) {
            None => None,
            v => self.string_at(&[key.into()], v, min, max),
        }
    }

    /// `z.string().uuid()`.
    pub fn uuid(&mut self, key: &str) -> Option<String> {
        let s = self.string(key, None, None)?;
        if !UUID.is_match(&s) {
            self.push(json!({ "validation": "uuid", "code": "invalid_string", "message": "Invalid uuid", "path": [key] }));
        }
        Some(s)
    }

    fn enum_at(&mut self, path: &[Seg], v: Option<&'a Value>, options: &[&str]) -> Option<String> {
        match v {
            Some(Value::String(s)) if options.contains(&s.as_str()) => Some(s.clone()),
            Some(Value::String(s)) => {
                let expected = options.iter().map(|o| format!("'{o}'")).collect::<Vec<_>>().join(" | ");
                self.aborted = true;
                self.push(json!({
                    "received": s, "code": "invalid_enum_value", "options": options, "path": path_json(path),
                    "message": format!("Invalid enum value. Expected {expected}, received '{s}'"),
                }));
                None
            }
            other => {
                // zod's enum reports the type issue with the expected options.
                let expected = options.iter().map(|o| format!("'{o}'")).collect::<Vec<_>>().join(" | ");
                let received = type_name(other);
                let message = if received == "undefined" {
                    "Required".to_string()
                } else {
                    format!("Expected {expected}, received {received}")
                };
                self.aborted = true;
                self.push(json!({
                    "expected": expected, "received": received, "code": "invalid_type",
                    "path": path_json(path), "message": message,
                }));
                None
            }
        }
    }

    /// `z.enum(options)`.
    pub fn one_of(&mut self, key: &str, options: &[&str]) -> Option<String> {
        let v = self.get(key);
        self.enum_at(&[key.into()], v, options)
    }

    /// `z.enum(options).optional()`.
    pub fn opt_one_of(&mut self, key: &str, options: &[&str]) -> Option<String> {
        match self.get(key) {
            None => None,
            v => self.enum_at(&[key.into()], v, options),
        }
    }

    /// `z.number().int().min(min).max(max).optional()`; `None` when absent.
    /// The value is kept even when a check failed (only used when `ok()`).
    pub fn opt_int(&mut self, key: &str, min: Option<i64>, max: Option<i64>) -> Option<f64> {
        let v = self.get(key)?;
        let path = [Seg::from(key)];
        let Some(n) = v.as_f64() else {
            self.invalid_type(&path, "number", Some(v));
            return None;
        };
        if n.fract() != 0.0 {
            self.push(json!({
                "code": "invalid_type", "expected": "integer", "received": "float",
                "message": "Expected integer, received float", "path": path_json(&path),
            }));
        }
        if let Some(min) = min {
            if n < min as f64 {
                let message = if min == 0 {
                    "Number must be greater than or equal to 0".to_string()
                } else {
                    format!("Number must be greater than or equal to {min}")
                };
                self.push(json!({
                    "code": "too_small", "minimum": min, "type": "number", "inclusive": true, "exact": false,
                    "message": message, "path": path_json(&path),
                }));
            }
        }
        if let Some(max) = max {
            if n > max as f64 {
                self.push(json!({
                    "code": "too_big", "maximum": max, "type": "number", "inclusive": true, "exact": false,
                    "message": format!("Number must be less than or equal to {max}"), "path": path_json(&path),
                }));
            }
        }
        Some(n)
    }

    /// `z.boolean().optional()` (`.default(d)` is `unwrap_or(d)` at the call site).
    pub fn opt_bool(&mut self, key: &str) -> Option<bool> {
        match self.get(key) {
            None => None,
            Some(Value::Bool(b)) => Some(*b),
            other => {
                self.invalid_type(&[key.into()], "boolean", other);
                None
            }
        }
    }

    /// `z.array(z.string().min(item_min).max(item_max)).min(min).max(max)`,
    /// optional when `optional`.
    pub fn string_array(
        &mut self,
        key: &str,
        item_min: Option<usize>,
        item_max: Option<usize>,
        min: Option<usize>,
        max: Option<usize>,
    ) -> Option<Vec<String>> {
        let v = self.get(key);
        let Some(Value::Array(items)) = v else {
            self.invalid_type(&[key.into()], "array", v);
            return None;
        };
        self.array_len(key, items.len(), min, max);
        let mut out = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            if let Some(s) = self.string_at(&[key.into(), Seg::Index(i)], Some(item), item_min, item_max) {
                out.push(s);
            }
        }
        Some(out)
    }

    fn array_len(&mut self, key: &str, len: usize, min: Option<usize>, max: Option<usize>) {
        if let Some(min) = min {
            if len < min {
                self.push(json!({
                    "code": "too_small", "minimum": min, "type": "array", "inclusive": true, "exact": false,
                    "message": format!("Array must contain at least {min} element(s)"), "path": [key],
                }));
            }
        }
        if let Some(max) = max {
            if len > max {
                self.push(json!({
                    "code": "too_big", "maximum": max, "type": "array", "inclusive": true, "exact": false,
                    "message": format!("Array must contain at most {max} element(s)"), "path": [key],
                }));
            }
        }
    }

    /// `z.array(z.object({ column: z.string().min(1).max(256), direction: z.enum(['asc','desc']) })).max(16).optional()`.
    pub fn opt_sort(&mut self, key: &str) -> Option<Vec<(String, String)>> {
        let v = self.get(key)?;
        let Value::Array(items) = v else {
            self.invalid_type(&[key.into()], "array", Some(v));
            return None;
        };
        let mut out = Vec::new();
        for (i, item) in items.iter().enumerate() {
            let base = [Seg::from(key), Seg::Index(i)];
            let Some(obj) = item.as_object() else {
                self.invalid_type(&base, "object", Some(item));
                continue;
            };
            let mut p = base.to_vec();
            p.push("column".into());
            let column = self.string_at(&p, obj.get("column"), Some(1), Some(256));
            let mut p = base.to_vec();
            p.push("direction".into());
            let direction = self.enum_at(&p, obj.get("direction"), &["asc", "desc"]);
            if let (Some(c), Some(d)) = (column, direction) {
                out.push((c, d));
            }
        }
        self.array_len(key, items.len(), None, Some(16));
        Some(out)
    }

    /// `z.record(z.string().max(64), z.string().max(256))`, optional; with
    /// `nullable`, `null` gives `Some(None)`.
    pub fn opt_record(&mut self, key: &str, nullable: bool) -> Option<Option<Map<String, Value>>> {
        let v = self.get(key)?;
        if nullable && v.is_null() {
            return Some(None);
        }
        let Value::Object(map) = v else {
            self.invalid_type(&[key.into()], "object", Some(v));
            return None;
        };
        let mut out = Map::new();
        for (k, val) in map {
            let path = [Seg::from(key), Seg::Key(k.clone())];
            self.check_string(&path, k, None, Some(64));
            if let Some(s) = self.string_at(&path, Some(val), None, Some(256)) {
                out.insert(k.clone(), Value::String(s));
            }
        }
        Some(Some(out))
    }

    pub fn finish(self) -> Result<(), ApiError> {
        if self.issues.is_empty() {
            Ok(())
        } else {
            Err(ApiError::Invalid(json!({
                "success": false,
                "error": { "issues": self.issues, "name": "ZodError" },
            })))
        }
    }
}

/// The JSON object keys present in a body, in order (used to keep the
/// `options` record in insertion order like JS objects).
pub fn record_in_order(v: &Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issues(r: Result<(), ApiError>) -> Vec<Value> {
        let Err(ApiError::Invalid(v)) = r else { panic!("expected issues") };
        v["error"]["issues"].as_array().unwrap().clone()
    }

    #[test]
    fn numbers_report_every_failed_check() {
        let body = json!({ "port": 0.5 });
        let mut z = Zod::new(&body);
        z.opt_int("port", Some(1), Some(65535));
        assert!(z.refinable());
        let i = issues(z.finish());
        assert_eq!(i[0]["message"], "Expected integer, received float");
        assert_eq!(i[1]["message"], "Number must be greater than or equal to 1");
    }

    #[test]
    fn type_errors_abort_refinements() {
        let body = json!({ "name": 3, "driver": "nope" });
        let mut z = Zod::new(&body);
        z.string("name", Some(1), Some(100));
        z.one_of("driver", &["sqlite"]);
        assert!(!z.refinable());
        let i = issues(z.finish());
        assert_eq!(i[0]["message"], "Expected string, received number");
        assert_eq!(i[1]["message"], "Invalid enum value. Expected 'sqlite', received 'nope'");
    }

    #[test]
    fn uuid_and_arrays() {
        let body = json!({ "id": "x", "statements": [] });
        let mut z = Zod::new(&body);
        z.uuid("id");
        z.string_array("statements", Some(1), Some(10), Some(1), Some(200));
        let i = issues(z.finish());
        assert_eq!(i[0]["message"], "Invalid uuid");
        assert_eq!(i[1]["message"], "Array must contain at least 1 element(s)");
    }
}
