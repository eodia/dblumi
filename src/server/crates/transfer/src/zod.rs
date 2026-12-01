//! The zod 3 schemas of routes/data-import.ts and routes/data-sync.ts, checked
//! by hand with zod's issue shapes, order and messages (answered by
//! `@hono/zod-validator` as `{ success: false, error: { issues, name } }`).
//!
//! zod checks an object's keys in schema order and reports every issue; an
//! array reports its length issues before those of its items.

use dblumi_base::ApiError;
use dblumi_engine::zod::{js_len, type_name};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::sync::LazyLock;

static UUID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$").unwrap()
});

/// Path segment of an issue.
#[derive(Clone, Debug)]
pub enum Seg {
    Key(&'static str),
    Index(usize),
}

pub type Path = Vec<Seg>;

fn path_json(path: &[Seg]) -> Value {
    Value::Array(
        path.iter()
            .map(|s| match s {
                Seg::Key(k) => json!(k),
                Seg::Index(i) => json!(i),
            })
            .collect(),
    )
}

pub fn at(path: &[Seg], seg: Seg) -> Path {
    let mut p = path.to_vec();
    p.push(seg);
    p
}

#[derive(Default)]
pub struct Zod {
    issues: Vec<Value>,
}

impl Zod {
    pub fn new() -> Self {
        Self::default()
    }

    fn invalid_type_issue(path: &[Seg], expected: &str, received: Option<&Value>) -> Value {
        let received = type_name(received);
        let message =
            if received == "undefined" { "Required".to_string() } else { format!("Expected {expected}, received {received}") };
        json!({ "code": "invalid_type", "expected": expected, "received": received, "path": path_json(path), "message": message })
    }

    pub fn invalid_type(&mut self, path: &[Seg], expected: &str, received: Option<&Value>) {
        self.issues.push(Self::invalid_type_issue(path, expected, received));
    }

    /// `z.object({...})`: the object, or an issue.
    pub fn object<'v>(&mut self, path: &[Seg], v: Option<&'v Value>) -> Option<&'v Map<String, Value>> {
        match v {
            Some(Value::Object(o)) => Some(o),
            other => {
                self.invalid_type(path, "object", other);
                None
            }
        }
    }

    /// `z.string().min(min).max(max)`.
    pub fn string(&mut self, path: &[Seg], v: Option<&Value>, min: Option<usize>, max: Option<usize>) -> Option<String> {
        let Some(Value::String(s)) = v else {
            self.invalid_type(path, "string", v);
            return None;
        };
        let len = js_len(s);
        if let Some(min) = min.filter(|m| len < *m) {
            self.issues.push(json!({
                "code": "too_small", "minimum": min, "type": "string", "inclusive": true, "exact": false,
                "message": format!("String must contain at least {min} character(s)"), "path": path_json(path),
            }));
        }
        if let Some(max) = max.filter(|m| len > *m) {
            self.issues.push(json!({
                "code": "too_big", "maximum": max, "type": "string", "inclusive": true, "exact": false,
                "message": format!("String must contain at most {max} character(s)"), "path": path_json(path),
            }));
        }
        Some(s.clone())
    }

    /// `z.string().uuid()`.
    pub fn uuid(&mut self, path: &[Seg], v: Option<&Value>) -> Option<String> {
        let s = self.string(path, v, None, None)?;
        if !UUID.is_match(&s) {
            self.issues.push(json!({
                "validation": "uuid", "code": "invalid_string", "message": "Invalid uuid", "path": path_json(path),
            }));
        }
        Some(s)
    }

    /// `z.boolean()`.
    pub fn boolean(&mut self, path: &[Seg], v: Option<&Value>) -> Option<bool> {
        match v {
            Some(Value::Bool(b)) => Some(*b),
            other => {
                self.invalid_type(path, "boolean", other);
                None
            }
        }
    }

    /// `z.boolean().default(d)`.
    pub fn boolean_or(&mut self, path: &[Seg], v: Option<&Value>, default: bool) -> Option<bool> {
        match v {
            None => Some(default),
            v => self.boolean(path, v),
        }
    }

    /// `z.enum(options)`.
    pub fn one_of(&mut self, path: &[Seg], v: Option<&Value>, options: &[&str]) -> Option<String> {
        let expected = options.iter().map(|o| format!("'{o}'")).collect::<Vec<_>>().join(" | ");
        match v {
            Some(Value::String(s)) if options.contains(&s.as_str()) => Some(s.clone()),
            Some(Value::String(s)) => {
                self.issues.push(json!({
                    "received": s, "code": "invalid_enum_value", "options": options, "path": path_json(path),
                    "message": format!("Invalid enum value. Expected {expected}, received '{s}'"),
                }));
                None
            }
            other => {
                let received = type_name(other);
                let message =
                    if received == "undefined" { "Required".to_string() } else { format!("Expected {expected}, received {received}") };
                self.issues.push(json!({
                    "expected": expected, "received": received, "code": "invalid_type",
                    "path": path_json(path), "message": message,
                }));
                None
            }
        }
    }

    /// `z.enum(options).default(d)`.
    pub fn one_of_or(&mut self, path: &[Seg], v: Option<&Value>, options: &[&str], default: &str) -> Option<String> {
        match v {
            None => Some(default.to_string()),
            v => self.one_of(path, v, options),
        }
    }

    /// `z.array(…).min(min).max(max)`: the items (to be checked by the
    /// caller), after the length issues.
    pub fn array<'v>(&mut self, path: &[Seg], v: Option<&'v Value>, min: Option<usize>, max: Option<usize>) -> Option<&'v Vec<Value>> {
        let Some(Value::Array(items)) = v else {
            self.invalid_type(path, "array", v);
            return None;
        };
        let len = items.len();
        if let Some(min) = min.filter(|m| len < *m) {
            self.issues.push(json!({
                "code": "too_small", "minimum": min, "type": "array", "inclusive": true, "exact": false,
                "message": format!("Array must contain at least {min} element(s)"), "path": path_json(path),
            }));
        }
        if let Some(max) = max.filter(|m| len > *m) {
            self.issues.push(json!({
                "code": "too_big", "maximum": max, "type": "array", "inclusive": true, "exact": false,
                "message": format!("Array must contain at most {max} element(s)"), "path": path_json(path),
            }));
        }
        Some(items)
    }

    /// `z.union([z.string(), z.number(), z.boolean(), z.null()])`.
    pub fn scalar(&mut self, path: &[Seg], v: &Value) -> bool {
        if matches!(v, Value::String(_) | Value::Number(_) | Value::Bool(_) | Value::Null) {
            return true;
        }
        let union_errors: Vec<Value> = ["string", "number", "boolean", "null"]
            .iter()
            .map(|expected| json!({ "issues": [Self::invalid_type_issue(path, expected, Some(v))], "name": "ZodError" }))
            .collect();
        self.issues.push(json!({
            "code": "invalid_union", "unionErrors": union_errors, "path": path_json(path), "message": "Invalid input",
        }));
        false
    }

    pub fn finish(self) -> Result<(), ApiError> {
        if self.issues.is_empty() {
            Ok(())
        } else {
            Err(ApiError::Invalid(json!({ "success": false, "error": { "issues": self.issues, "name": "ZodError" } })))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issues(z: Zod) -> Vec<Value> {
        let Err(ApiError::Invalid(v)) = z.finish() else { panic!("expected issues") };
        v["error"]["issues"].as_array().unwrap().clone()
    }

    #[test]
    fn union_reports_each_option() {
        let mut z = Zod::new();
        let v = json!({ "a": 1 });
        assert!(!z.scalar(&[Seg::Key("rows"), Seg::Index(0), Seg::Index(2)], &v));
        let i = issues(z);
        assert_eq!(
            i[0],
            json!({
                "code": "invalid_union",
                "unionErrors": [
                    { "issues": [{ "code": "invalid_type", "expected": "string", "received": "object", "path": ["rows", 0, 2], "message": "Expected string, received object" }], "name": "ZodError" },
                    { "issues": [{ "code": "invalid_type", "expected": "number", "received": "object", "path": ["rows", 0, 2], "message": "Expected number, received object" }], "name": "ZodError" },
                    { "issues": [{ "code": "invalid_type", "expected": "boolean", "received": "object", "path": ["rows", 0, 2], "message": "Expected boolean, received object" }], "name": "ZodError" },
                    { "issues": [{ "code": "invalid_type", "expected": "null", "received": "object", "path": ["rows", 0, 2], "message": "Expected null, received object" }], "name": "ZodError" },
                ],
                "path": ["rows", 0, 2],
                "message": "Invalid input",
            })
        );
        // Key order is zod's.
        let keys: Vec<_> = i[0].as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys, ["code", "unionErrors", "path", "message"]);
    }

    #[test]
    fn arrays_report_length_first() {
        let mut z = Zod::new();
        let v = json!([]);
        z.array(&[Seg::Key("columns")], Some(&v), Some(1), Some(500));
        let i = issues(z);
        assert_eq!(i[0]["message"], "Array must contain at least 1 element(s)");
    }
}
