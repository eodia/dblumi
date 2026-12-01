//! Request bodies checked like `@hono/zod-validator`: a malformed body is a
//! 400 problem, a refused one answers `{ success: false, error: { issues, name } }`.

use axum::{
    body::Bytes,
    extract::{FromRequest, Request},
};
use regex::Regex;
use serde_json::{json, Value};
use std::sync::LazyLock;

use crate::ApiError;

/// A JSON body, parsed but not yet validated.
pub struct JsonBody(pub Value);

impl<S: Send + Sync> FromRequest<S> for JsonBody {
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let bytes = Bytes::from_request(req, state)
            .await
            .map_err(|_| ApiError::new(400, "Malformed JSON in request body"))?;
        serde_json::from_slice(&bytes)
            .map(JsonBody)
            .map_err(|_| ApiError::new(400, "Malformed JSON in request body"))
    }
}

pub struct Validator<'a> {
    body: &'a Value,
    issues: Vec<Value>,
}

// zod's email pattern, without its look-aheads (checked by hand below).
static EMAIL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^([A-Z0-9_'+\-\.]*)[A-Z0-9_+-]@([A-Z0-9][A-Z0-9\-]*\.)+[A-Z]{2,}$").unwrap()
});

fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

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

impl<'a> Validator<'a> {
    pub fn new(body: &'a Value) -> Self {
        let mut v = Self { body, issues: Vec::new() };
        if !body.is_object() {
            v.issues.push(json!({
                "code": "invalid_type", "expected": "object", "received": type_name(body),
                "path": [], "message": format!("Expected object, received {}", type_name(body)),
            }));
        }
        v
    }

    fn raw_string(&mut self, key: &str, optional: bool) -> Option<&'a str> {
        self.typed_string(key, optional, "string")
    }

    /// Like `raw_string`, with zod's `expected` label (`'a' | 'b'` for enums).
    fn typed_string(&mut self, key: &str, optional: bool, expected: &str) -> Option<&'a str> {
        let body: &'a Value = self.body;
        match body.get(key) {
            None if optional => None,
            None => {
                if body.is_object() {
                    self.issues.push(json!({
                        "code": "invalid_type", "expected": expected, "received": "undefined",
                        "path": [key], "message": "Required",
                    }));
                }
                None
            }
            Some(Value::String(s)) => Some(s.as_str()),
            Some(other) => {
                self.issues.push(json!({
                    "code": "invalid_type", "expected": expected, "received": type_name(other),
                                        "path": [key], "message": format!("Expected {expected}, received {}", type_name(other)),
                }));
                None
            }
        }
    }

    /// `z.string().min(min, message?).max(max?)`.
    pub fn string(&mut self, key: &str, min: usize, max: Option<usize>, min_message: Option<&str>) -> Option<String> {
        let s = self.raw_string(key, false)?;
        let len = js_len(s);
        if len < min {
            let message = min_message
                .map(str::to_string)
                .unwrap_or_else(|| format!("String must contain at least {min} character(s)"));
            self.issues.push(json!({
                "code": "too_small", "minimum": min, "type": "string", "inclusive": true, "exact": false,
                "message": message, "path": [key],
            }));
            return None;
        }
        if let Some(max) = max {
            if len > max {
                self.issues.push(json!({
                    "code": "too_big", "maximum": max, "type": "string", "inclusive": true, "exact": false,
                    "message": format!("String must contain at most {max} character(s)"), "path": [key],
                }));
                return None;
            }
        }
        Some(s.to_string())
    }

    /// `z.string().email()`.
    pub fn email(&mut self, key: &str) -> Option<String> {
        let s = self.raw_string(key, false)?;
        if s.starts_with('.') || s.contains("..") || !EMAIL.is_match(s) {
            self.issues.push(json!({
                "validation": "email", "code": "invalid_string", "message": "Invalid email", "path": [key],
            }));
            return None;
        }
        Some(s.to_string())
    }

    /// `z.enum([...])`, or `.optional()` with `optional`.
    pub fn one_of(&mut self, key: &str, options: &[&str], optional: bool) -> Option<String> {
        let expected = options.iter().map(|o| format!("'{o}'")).collect::<Vec<_>>().join(" | ");
        let s = self.typed_string(key, optional, &expected)?;
        if !options.contains(&s) {
            self.issues.push(json!({
                "received": s, "code": "invalid_enum_value", "options": options, "path": [key],
                "message": format!("Invalid enum value. Expected {expected}, received '{s}'"),
            }));
            return None;
        }
        Some(s.to_string())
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

    #[test]
    fn reports_every_issue() {
        let body = json!({ "email": "nope", "password": "short", "language": "de" });
        let mut v = Validator::new(&body);
        assert!(v.email("email").is_none());
        assert!(v.string("password", 8, None, Some("trop court")).is_none());
        assert!(v.string("name", 1, Some(100), None).is_none());
        assert!(v.one_of("language", &["fr", "en"], true).is_none());
        let ApiError::Invalid(err) = v.finish().unwrap_err() else { panic!() };
        let issues = err["error"]["issues"].as_array().unwrap();
        let messages: Vec<_> = issues.iter().map(|i| i["message"].as_str().unwrap()).collect();
        assert_eq!(
            messages,
            ["Invalid email", "trop court", "Required", "Invalid enum value. Expected 'fr' | 'en', received 'de'"]
        );
    }

    #[test]
    fn enum_type_errors_list_the_options() {
        let body = json!({ "language": 3 });
        let mut v = Validator::new(&body);
        assert!(v.one_of("language", &["fr", "en"], false).is_none());
        assert!(v.one_of("theme", &["dark", "light"], false).is_none());
        let ApiError::Invalid(err) = v.finish().unwrap_err() else { panic!() };
        let issues = &err["error"]["issues"];
        assert_eq!(issues[0]["expected"], "'fr' | 'en'");
        assert_eq!(issues[0]["message"], "Expected 'fr' | 'en', received number");
        assert_eq!(issues[1]["expected"], "'dark' | 'light'");
        assert_eq!(issues[1]["message"], "Required");
    }

    #[test]
    fn accepts_valid_bodies() {
        let body = json!({ "email": "a.b+c@example.co" });
        let mut v = Validator::new(&body);
        assert_eq!(v.email("email").as_deref(), Some("a.b+c@example.co"));
        assert_eq!(v.one_of("language", &["fr", "en"], true), None);
        assert!(v.finish().is_ok());
    }
}
