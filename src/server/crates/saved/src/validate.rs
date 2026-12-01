//! The zod schemas of `routes/saved-queries.ts`, checked with zod 3's issues
//! (codes, messages, key order) so that a refused body reads the same as Node's.

use dblumi_base::{db::Value as SqlValue, ApiError};
use serde_json::{json, Map, Value};

/// A field of a body: absent (`undefined`), `null`, or a value.
#[derive(Debug, Clone, PartialEq)]
pub enum Field<T> {
    Absent,
    Null,
    Val(T),
}

/// `z.string()` checks, in zod's order: `min`, `max`, `uuid`.
#[derive(Clone, Copy, Default)]
pub struct Str {
    pub min: Option<usize>,
    pub max: Option<usize>,
    pub uuid: bool,
}

#[derive(Clone, Copy)]
pub enum Presence {
    Required,
    /// `.optional()`.
    Optional,
    /// `.nullable()` (still required).
    Nullable,
    /// `.nullable().optional()`.
    NullableOptional,
}

impl Presence {
    fn optional(self) -> bool {
        matches!(self, Self::Optional | Self::NullableOptional)
    }
    fn nullable(self) -> bool {
        matches!(self, Self::Nullable | Self::NullableOptional)
    }
}

pub fn js_len(s: &str) -> usize {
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

/// zod's uuid pattern: 8-4-4-4-12 hexadecimal digits.
pub fn is_uuid(s: &str) -> bool {
    let groups: Vec<&str> = s.split('-').collect();
    groups.len() == 5
        && groups.iter().zip([8, 4, 4, 4, 12]).all(|(g, n)| g.len() == n && g.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub fn path(key: &str) -> Vec<Value> {
    vec![Value::from(key)]
}

#[derive(Default)]
pub struct Zod {
    issues: Vec<Value>,
}

impl Zod {
    fn wrong_type(&mut self, expected: &str, got: Option<&Value>, path: &[Value]) {
        self.issues.push(match got {
            None => json!({
                "code": "invalid_type", "expected": expected, "received": "undefined",
                "path": path, "message": "Required",
            }),
            Some(v) => json!({
                "code": "invalid_type", "expected": expected, "received": type_name(v),
                "path": path, "message": format!("Expected {expected}, received {}", type_name(v)),
            }),
        });
    }

    /// `z.object(...)`: the body itself must be an object.
    pub fn object<'a>(&mut self, v: &'a Value, path: &[Value]) -> Option<&'a Map<String, Value>> {
        match v {
            Value::Object(m) => Some(m),
            other => {
                self.wrong_type("object", Some(other), path);
                None
            }
        }
    }

    pub fn string(&mut self, v: Option<&Value>, path: Vec<Value>, rules: Str, presence: Presence) -> Option<Field<String>> {
        let s = match v {
            None if presence.optional() => return Some(Field::Absent),
            Some(Value::Null) if presence.nullable() => return Some(Field::Null),
            Some(Value::String(s)) => s,
            other => {
                self.wrong_type("string", other, &path);
                return None;
            }
        };
        let before = self.issues.len();
        let len = js_len(s);
        if let Some(min) = rules.min.filter(|min| len < *min) {
            self.issues.push(json!({
                "code": "too_small", "minimum": min, "type": "string", "inclusive": true, "exact": false,
                "message": format!("String must contain at least {min} character(s)"), "path": path,
            }));
        }
        if let Some(max) = rules.max.filter(|max| len > *max) {
            self.issues.push(json!({
                "code": "too_big", "maximum": max, "type": "string", "inclusive": true, "exact": false,
                "message": format!("String must contain at most {max} character(s)"), "path": path,
            }));
        }
        if rules.uuid && !is_uuid(s) {
            self.issues.push(json!({
                "validation": "uuid", "code": "invalid_string", "message": "Invalid uuid", "path": path,
            }));
        }
        (self.issues.len() == before).then(|| Field::Val(s.clone()))
    }

    /// `z.number().int()`: the value as SQLite binds a JS number.
    pub fn int(&mut self, v: Option<&Value>, path: Vec<Value>, presence: Presence) -> Option<Field<SqlValue>> {
        let n = match v {
            None if presence.optional() => return Some(Field::Absent),
            Some(Value::Null) if presence.nullable() => return Some(Field::Null),
            Some(Value::Number(n)) => n,
            other => {
                self.wrong_type("number", other, &path);
                return None;
            }
        };
        if let Some(i) = n.as_i64() {
            return Some(Field::Val(SqlValue::Integer(i)));
        }
        match n.as_f64() {
            Some(f) if f.fract() == 0.0 && f.is_finite() => Some(Field::Val(if f.abs() < 9.2e18 {
                SqlValue::Integer(f as i64)
            } else {
                SqlValue::Float(f)
            })),
            _ => {
                self.issues.push(json!({
                    "code": "invalid_type", "expected": "integer", "received": "float",
                    "message": "Expected integer, received float", "path": path,
                }));
                None
            }
        }
    }

    /// `z.array(z.string().uuid())`, or with `.default([])`.
    pub fn uuid_array(&mut self, v: Option<&Value>, path: Vec<Value>, default_empty: bool) -> Option<Vec<String>> {
        let items = match v {
            None if default_empty => return Some(Vec::new()),
            Some(Value::Array(items)) => items,
            other => {
                self.wrong_type("array", other, &path);
                return None;
            }
        };
        let mut out = Vec::with_capacity(items.len());
        let mut ok = true;
        for (i, item) in items.iter().enumerate() {
            let mut p = path.clone();
            p.push(Value::from(i));
            match self.string(Some(item), p, Str { uuid: true, ..Str::default() }, Presence::Required) {
                Some(Field::Val(s)) => out.push(s),
                _ => ok = false,
            }
        }
        ok.then_some(out)
    }

    /// `z.array(z.object(...))`: each element handed to `element`.
    pub fn object_array<T>(
        &mut self,
        v: Option<&Value>,
        path: Vec<Value>,
        mut element: impl FnMut(&mut Self, &Map<String, Value>, Vec<Value>) -> Option<T>,
    ) -> Option<Vec<T>> {
        let items = match v {
            Some(Value::Array(items)) => items,
            other => {
                self.wrong_type("array", other, &path);
                return None;
            }
        };
        let mut out = Vec::with_capacity(items.len());
        let mut ok = true;
        for (i, item) in items.iter().enumerate() {
            let mut p = path.clone();
            p.push(Value::from(i));
            match self.object(item, &p).and_then(|obj| element(self, obj, p.clone())) {
                Some(v) => out.push(v),
                None => ok = false,
            }
        }
        ok.then_some(out)
    }

    pub fn error(self) -> ApiError {
        ApiError::Invalid(json!({
            "success": false,
            "error": { "issues": self.issues, "name": "ZodError" },
        }))
    }

    pub fn finish(self) -> Result<(), ApiError> {
        if self.issues.is_empty() {
            Ok(())
        } else {
            Err(self.error())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_zod_issues_in_schema_order() {
        let body = json!({ "name": "", "connectionId": "nope", "folder": null, "sortOrder": 1.5, "description": null });
        let obj = body.as_object().unwrap();
        let mut z = Zod::default();
        assert!(z.string(obj.get("name"), path("name"), Str { min: Some(1), max: Some(200), uuid: false }, Presence::Required).is_none());
        assert!(z.string(obj.get("sql"), path("sql"), Str { min: Some(1), ..Str::default() }, Presence::Required).is_none());
        assert!(z.string(obj.get("description"), path("description"), Str::default(), Presence::Optional).is_none());
        assert!(z.string(obj.get("connectionId"), path("connectionId"), Str { uuid: true, ..Str::default() }, Presence::Optional).is_none());
        assert_eq!(z.string(obj.get("folder"), path("folder"), Str::default(), Presence::NullableOptional), Some(Field::Null));
        assert!(z.int(obj.get("sortOrder"), path("sortOrder"), Presence::NullableOptional).is_none());
        let ApiError::Invalid(err) = z.finish().unwrap_err() else { panic!() };
        assert_eq!(
            err["error"]["issues"],
            json!([
                { "code": "too_small", "minimum": 1, "type": "string", "inclusive": true, "exact": false,
                  "message": "String must contain at least 1 character(s)", "path": ["name"] },
                { "code": "invalid_type", "expected": "string", "received": "undefined", "path": ["sql"], "message": "Required" },
                { "code": "invalid_type", "expected": "string", "received": "null", "path": ["description"],
                  "message": "Expected string, received null" },
                { "validation": "uuid", "code": "invalid_string", "message": "Invalid uuid", "path": ["connectionId"] },
                { "code": "invalid_type", "expected": "integer", "received": "float",
                  "message": "Expected integer, received float", "path": ["sortOrder"] },
            ])
        );
    }

    #[test]
    fn validates_arrays_element_by_element() {
        let body = json!({ "items": [{ "id": "6f9619ff-8b86-d011-b42d-00c04fc964ff", "sortOrder": 2.0 }, 3, { "id": "x" }] });
        let mut z = Zod::default();
        let items = z.object_array(body.get("items"), path("items"), |z, obj, p| {
            let mut pid = p.clone();
            pid.push("id".into());
            let id = z.string(obj.get("id"), pid, Str { uuid: true, ..Str::default() }, Presence::Required);
            let mut ps = p;
            ps.push("sortOrder".into());
            let order = z.int(obj.get("sortOrder"), ps, Presence::Required);
            Some((id?, order?))
        });
        assert!(items.is_none());
        let ApiError::Invalid(err) = z.finish().unwrap_err() else { panic!() };
        let paths: Vec<_> = err["error"]["issues"].as_array().unwrap().iter().map(|i| i["path"].clone()).collect();
        assert_eq!(paths, [json!(["items", 1]), json!(["items", 2, "id"]), json!(["items", 2, "sortOrder"])]);

        let mut z = Zod::default();
        assert_eq!(z.uuid_array(None, path("collabUserIds"), true), Some(vec![]));
        assert!(z.uuid_array(None, path("userIds"), false).is_none());
        assert!(is_uuid("6F9619FF-8B86-D011-B42D-00C04FC964FF"));
        assert!(!is_uuid("6f9619ff8b86-d011-b42d-00c04fc964ff"));
    }
}
