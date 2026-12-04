//! The few zod schemas of the admin routes (optional strings, enums, arrays of
//! strings), checked like zod 3 so the 400 bodies match `@hono/zod-validator`
//! issue for issue, key order included.

use std::sync::LazyLock;

use dblumi_base::ApiError;
use regex::Regex;
use serde_json::{json, Map, Value};

// zod's email pattern, without its look-aheads (checked by hand below).
static EMAIL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^([A-Z0-9_'+\-\.]*)[A-Z0-9_+-]@([A-Z0-9][A-Z0-9\-]*\.)+[A-Z]{2,}$").unwrap()
});

fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// zod's `getParsedType` for JSON values.
fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn invalid_type(expected: &str, received: &Value, path: Value) -> Value {
    json!({
        "code": "invalid_type", "expected": expected, "received": type_name(received),
        "path": path, "message": format!("Expected {expected}, received {}", type_name(received)),
    })
}

fn required(expected: &str, key: &str) -> Value {
    json!({
        "code": "invalid_type", "expected": expected, "received": "undefined",
        "path": [key], "message": "Required",
    })
}

/// A `z.object({...})` being checked, field after field in schema order.
pub struct Schema<'a> {
    fields: Option<&'a Map<String, Value>>,
    issues: Vec<Value>,
}

impl<'a> Schema<'a> {
    pub fn new(body: &'a Value) -> Self {
        let mut issues = Vec::new();
        if !body.is_object() {
            issues.push(json!({
                "code": "invalid_type", "expected": "object", "received": type_name(body),
                "path": [], "message": format!("Expected object, received {}", type_name(body)),
            }));
        }
        Self { fields: body.as_object(), issues }
    }

    /// The value of `key`; `None` when absent (an issue is recorded unless
    /// `optional`) or when the body is not an object.
    fn field(&mut self, key: &str, optional: bool, expected: &str) -> Option<&'a Value> {
        let fields = self.fields?;
        match fields.get(key) {
            Some(v) => Some(v),
            None => {
                if !optional {
                    self.issues.push(required(expected, key));
                }
                None
            }
        }
    }

    fn raw_string(&mut self, key: &str, optional: bool) -> Option<&'a str> {
        match self.field(key, optional, "string")? {
            Value::String(s) => Some(s.as_str()),
            other => {
                self.issues.push(invalid_type("string", other, json!([key])));
                None
            }
        }
    }

    /// `z.string().min(min).max(max)`, `.optional()` with `optional`.
    pub fn string(&mut self, key: &str, optional: bool, min: Option<usize>, max: Option<usize>) -> Option<String> {
        let s = self.raw_string(key, optional)?;
        let len = js_len(s);
        let mut valid = true;
        if let Some(min) = min.filter(|&min| len < min) {
            self.issues.push(json!({
                "code": "too_small", "minimum": min, "type": "string", "inclusive": true, "exact": false,
                "message": format!("String must contain at least {min} character(s)"), "path": [key],
            }));
            valid = false;
        }
        if let Some(max) = max.filter(|&max| len > max) {
            self.issues.push(json!({
                "code": "too_big", "maximum": max, "type": "string", "inclusive": true, "exact": false,
                "message": format!("String must contain at most {max} character(s)"), "path": [key],
            }));
            valid = false;
        }
        valid.then(|| s.to_string())
    }

    /// `z.string().email()`, `.optional()` with `optional`.
    pub fn email(&mut self, key: &str, optional: bool) -> Option<String> {
        let s = self.raw_string(key, optional)?;
        if s.starts_with('.') || s.contains("..") || !EMAIL.is_match(s) {
            self.issues.push(json!({
                "validation": "email", "code": "invalid_string", "message": "Invalid email", "path": [key],
            }));
            return None;
        }
        Some(s.to_string())
    }

    /// `z.enum([...])`, `.optional()` with `optional`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn one_of(&mut self, key: &str, options: &[&str], optional: bool) -> Option<String> {
        let expected = options.iter().map(|o| format!("'{o}'")).collect::<Vec<_>>().join(" | ");
        match self.field(key, optional, &expected)? {
            Value::String(s) if options.contains(&s.as_str()) => Some(s.clone()),
            Value::String(s) => {
                self.issues.push(json!({
                    "received": s, "code": "invalid_enum_value", "options": options, "path": [key],
                    "message": format!("Invalid enum value. Expected {expected}, received '{s}'"),
                }));
                None
            }
            other => {
                self.issues.push(json!({
                    "expected": expected, "received": type_name(other), "code": "invalid_type", "path": [key],
                    "message": format!("Expected {expected}, received {}", type_name(other)),
                }));
                None
            }
        }
    }

    /// `z.array(z.string())`, with `.min(min)`.
    pub fn string_array(&mut self, key: &str, min: Option<usize>) -> Option<Vec<String>> {
        let items = match self.field(key, false, "array")? {
            Value::Array(items) => items,
            other => {
                self.issues.push(invalid_type("array", other, json!([key])));
                return None;
            }
        };
        let mut valid = true;
        if let Some(min) = min.filter(|&min| items.len() < min) {
            self.issues.push(json!({
                "code": "too_small", "minimum": min, "type": "array", "inclusive": true, "exact": false,
                "message": format!("Array must contain at least {min} element(s)"), "path": [key],
            }));
            valid = false;
        }
        let mut out = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            match item {
                Value::String(s) => out.push(s.clone()),
                other => {
                    self.issues.push(invalid_type("string", other, json!([key, i])));
                    valid = false;
                }
            }
        }
        valid.then_some(out)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn issues(r: Result<(), ApiError>) -> Vec<Value> {
        let Err(ApiError::Invalid(body)) = r else { panic!("expected a ZodError") };
        body["error"]["issues"].as_array().unwrap().clone()
    }

    #[test]
    fn optional_fields_may_be_absent_but_not_null() {
        let body = json!({ "role": null });
        let mut s = Schema::new(&body);
        assert_eq!(s.string("name", true, Some(1), Some(100)), None);
        assert_eq!(s.one_of("role", &["admin", "editor", "viewer"], true), None);
        assert_eq!(s.email("email", true), None);
        assert_eq!(
            issues(s.finish()),
            [json!({
                "expected": "'admin' | 'editor' | 'viewer'", "received": "null", "code": "invalid_type",
                "path": ["role"], "message": "Expected 'admin' | 'editor' | 'viewer', received null",
            })]
        );
    }

    #[test]
    fn checks_string_bounds_and_emails() {
        let body = json!({ "name": "", "description": "x".repeat(501), "email": "a..b@x.io" });
        let mut s = Schema::new(&body);
        s.string("name", true, Some(1), Some(100));
        s.string("description", true, None, Some(500));
        s.email("email", true);
        let messages: Vec<_> = issues(s.finish()).iter().map(|i| i["message"].clone()).collect();
        assert_eq!(
            messages,
            ["String must contain at least 1 character(s)", "String must contain at most 500 character(s)", "Invalid email"]
        );
    }

    #[test]
    fn checks_arrays_of_strings() {
        let body = json!({ "userIds": [] });
        let mut s = Schema::new(&body);
        assert_eq!(s.string_array("userIds", Some(1)), None);
        assert_eq!(
            issues(s.finish()),
            [json!({
                "code": "too_small", "minimum": 1, "type": "array", "inclusive": true, "exact": false,
                "message": "Array must contain at least 1 element(s)", "path": ["userIds"],
            })]
        );

        let body = json!({ "groupIds": ["a", 2] });
        let mut s = Schema::new(&body);
        s.string_array("groupIds", None);
        assert_eq!(
            issues(s.finish()),
            [json!({
                "code": "invalid_type", "expected": "string", "received": "number",
                "path": ["groupIds", 1], "message": "Expected string, received number",
            })]
        );

        let body = json!({});
        let mut s = Schema::new(&body);
        s.string_array("groupIds", None);
        assert_eq!(issues(s.finish())[0]["message"], "Required");

        let body = json!({ "groupIds": ["a", "a"] });
        let mut s = Schema::new(&body);
        assert_eq!(s.string_array("groupIds", None), Some(vec!["a".into(), "a".into()]));
        assert!(s.finish().is_ok());
    }

    #[test]
    fn refuses_non_objects() {
        let body = json!([1]);
        let mut s = Schema::new(&body);
        s.string_array("userIds", Some(1));
        let issues = issues(s.finish());
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0]["message"], "Expected object, received array");
    }
}
