//! The zod 3 schemas of routes/db-users.ts (`CreateSchema`, `UpdateSchema`),
//! checked by hand with zod's issue shapes, messages and order so the 400
//! bodies match `@hono/zod-validator`.

use dblumi_base::ApiError;
use serde_json::{json, Value};

use crate::sql::js_entries;
use crate::{Advanced, TablePrivilege, UserInput};

fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

fn type_name(v: Option<&Value>) -> &'static str {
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

#[derive(Default)]
struct Issues(Vec<Value>);

impl Issues {
    fn invalid_type(&mut self, path: &Value, expected: &str, received: Option<&Value>) {
        let received = type_name(received);
        let message =
            if received == "undefined" { "Required".to_string() } else { format!("Expected {expected}, received {received}") };
        self.0.push(json!({
            "code": "invalid_type", "expected": expected, "received": received, "path": path, "message": message,
        }));
    }

    /// `z.string().min(min).max(max)`.
    fn string(&mut self, path: Value, v: Option<&Value>, min: Option<usize>, max: Option<usize>) -> Option<String> {
        let Some(Value::String(s)) = v else {
            self.invalid_type(&path, "string", v);
            return None;
        };
        let len = js_len(s);
        if let Some(min) = min.filter(|&m| len < m) {
            self.0.push(json!({
                "code": "too_small", "minimum": min, "type": "string", "inclusive": true, "exact": false,
                "message": format!("String must contain at least {min} character(s)"), "path": path,
            }));
        }
        if let Some(max) = max.filter(|&m| len > m) {
            self.0.push(json!({
                "code": "too_big", "maximum": max, "type": "string", "inclusive": true, "exact": false,
                "message": format!("String must contain at most {max} character(s)"), "path": path,
            }));
        }
        Some(s.clone())
    }

    /// `z.number().int().min(min).optional()`.
    fn opt_int(&mut self, path: Value, v: Option<&Value>, min: i64) -> Option<f64> {
        let v = v?;
        let Some(n) = v.as_f64() else {
            self.invalid_type(&path, "number", Some(v));
            return None;
        };
        if n.fract() != 0.0 {
            self.0.push(json!({
                "code": "invalid_type", "expected": "integer", "received": "float",
                "message": "Expected integer, received float", "path": path,
            }));
        }
        if n < min as f64 {
            self.0.push(json!({
                "code": "too_small", "minimum": min, "type": "number", "inclusive": true, "exact": false,
                "message": format!("Number must be greater than or equal to {min}"), "path": path,
            }));
        }
        Some(n)
    }

    /// `z.record(z.string(), z.boolean())`, in JS key order.
    fn bool_record(&mut self, key: &str, v: Option<&Value>) -> Vec<(String, bool)> {
        let Some(Value::Object(map)) = v else {
            self.invalid_type(&json!([key]), "object", v);
            return vec![];
        };
        let mut out = Vec::new();
        for (k, val) in js_entries(map) {
            match val {
                Value::Bool(b) => out.push((k.clone(), *b)),
                other => self.invalid_type(&json!([key, k]), "boolean", Some(other)),
            }
        }
        out
    }

    /// `z.array(TablePrivSchema).default([])`.
    fn table_privileges(&mut self, v: Option<&Value>) -> Vec<TablePrivilege> {
        const KEY: &str = "tablePrivileges";
        let items = match v {
            None => return vec![],
            Some(Value::Array(items)) => items,
            other => {
                self.invalid_type(&json!([KEY]), "array", other);
                return vec![];
            }
        };
        let mut out = Vec::new();
        for (i, item) in items.iter().enumerate() {
            let Value::Object(obj) = item else {
                self.invalid_type(&json!([KEY, i]), "object", Some(item));
                continue;
            };
            let database = self.string(json!([KEY, i, "database"]), obj.get("database"), Some(1), None);
            let table = self.string(json!([KEY, i, "table"]), obj.get("table"), Some(1), None);
            let privileges = match obj.get("privileges") {
                Some(Value::Array(ps)) => {
                    let mut list = Vec::new();
                    for (j, p) in ps.iter().enumerate() {
                        if let Some(s) = self.string(json!([KEY, i, "privileges", j]), Some(p), None, None) {
                            list.push(s);
                        }
                    }
                    Some(list)
                }
                other => {
                    self.invalid_type(&json!([KEY, i, "privileges"]), "array", other);
                    None
                }
            };
            if let (Some(database), Some(table), Some(privileges)) = (database, table, privileges) {
                out.push(TablePrivilege { database, table, privileges });
            }
        }
        out
    }

    /// `AdvancedSchema.default({})`.
    fn advanced(&mut self, v: Option<&Value>) -> Advanced {
        const KEY: &str = "advanced";
        let obj = match v {
            None => return Advanced::default(),
            Some(Value::Object(obj)) => obj,
            other => {
                self.invalid_type(&json!([KEY]), "object", other);
                return Advanced::default();
            }
        };
        let mut int = |name: &str, min: i64| self.opt_int(json!([KEY, name]), obj.get(name), min);
        let max_queries_per_hour = int("maxQueriesPerHour", 0);
        let max_updates_per_hour = int("maxUpdatesPerHour", 0);
        let max_connections_per_hour = int("maxConnectionsPerHour", 0);
        let max_user_connections = int("maxUserConnections", 0);
        let connection_limit = int("connectionLimit", -1);
        let profile = match obj.get("profile") {
            None => None,
            v => self.string(json!([KEY, "profile"]), v, None, None),
        };
        Advanced {
            max_queries_per_hour,
            max_updates_per_hour,
            max_connections_per_hour,
            max_user_connections,
            connection_limit,
            profile,
        }
    }

    fn finish(self) -> Result<(), ApiError> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(ApiError::Invalid(json!({
                "success": false,
                "error": { "issues": self.0, "name": "ZodError" },
            })))
        }
    }
}

/// `CreateSchema` (`create`) or `UpdateSchema`: the username (create only)
/// and the parsed input.
pub fn parse_user_input(body: &Value, create: bool) -> Result<(Option<String>, UserInput), ApiError> {
    let mut z = Issues::default();
    let Some(obj) = body.as_object() else {
        z.invalid_type(&json!([]), "object", Some(body));
        return Err(z.finish().unwrap_err());
    };
    let username = if create { z.string(json!(["username"]), obj.get("username"), Some(1), Some(80)) } else { None };
    let host = match obj.get("host") {
        None => Some("%".to_string()),
        v => z.string(json!(["host"]), v, None, None),
    };
    let password = if create {
        z.string(json!(["password"]), obj.get("password"), Some(1), None)
    } else {
        match obj.get("password") {
            None => None,
            v => z.string(json!(["password"]), v, None, None),
        }
    };
    let server_privileges = z.bool_record("serverPrivileges", obj.get("serverPrivileges"));
    let table_privileges = z.table_privileges(obj.get("tablePrivileges"));
    let advanced = z.advanced(obj.get("advanced"));
    z.finish()?;
    Ok((
        username,
        UserInput { host: host.unwrap_or_default(), password, server_privileges, table_privileges, advanced },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issues(body: Value, create: bool) -> Vec<Value> {
        let Err(ApiError::Invalid(v)) = parse_user_input(&body, create) else { panic!("expected issues") };
        v["error"]["issues"].as_array().unwrap().clone()
    }

    #[test]
    fn applies_defaults() {
        let (username, input) =
            parse_user_input(&json!({ "username": "bob", "password": "pw", "serverPrivileges": {} }), true).unwrap();
        assert_eq!(username.as_deref(), Some("bob"));
        assert_eq!(input.host, "%");
        assert_eq!(input.password.as_deref(), Some("pw"));
        assert!(input.table_privileges.is_empty());
        assert_eq!(input.advanced.connection_limit, None);
    }

    #[test]
    fn reports_missing_create_fields_in_schema_order() {
        let i = issues(json!({}), true);
        let paths: Vec<_> = i.iter().map(|i| i["path"].clone()).collect();
        assert_eq!(paths, [json!(["username"]), json!(["password"]), json!(["serverPrivileges"])]);
        assert_eq!(
            i[2],
            json!({ "code": "invalid_type", "expected": "object", "received": "undefined", "path": ["serverPrivileges"], "message": "Required" })
        );
    }

    #[test]
    fn checks_nested_values() {
        let body = json!({
            "host": null,
            "serverPrivileges": { "SELECT": "yes" },
            "tablePrivileges": [{ "database": "", "table": "t", "privileges": ["SELECT", 1] }, 3],
            "advanced": { "maxQueriesPerHour": -1.5, "connectionLimit": -1, "profile": 2 },
        });
        let i = issues(body, false);
        let summary: Vec<_> = i.iter().map(|i| (i["path"].clone(), i["message"].clone())).collect();
        assert_eq!(
            summary,
            [
                (json!(["host"]), json!("Expected string, received null")),
                (json!(["serverPrivileges", "SELECT"]), json!("Expected boolean, received string")),
                (json!(["tablePrivileges", 0, "database"]), json!("String must contain at least 1 character(s)")),
                (json!(["tablePrivileges", 0, "privileges", 1]), json!("Expected string, received number")),
                (json!(["tablePrivileges", 1]), json!("Expected object, received number")),
                (json!(["advanced", "maxQueriesPerHour"]), json!("Expected integer, received float")),
                (json!(["advanced", "maxQueriesPerHour"]), json!("Number must be greater than or equal to 0")),
                (json!(["advanced", "profile"]), json!("Expected string, received number")),
            ]
        );
        assert_eq!(
            i[6],
            json!({
                "code": "too_small", "minimum": 0, "type": "number", "inclusive": true, "exact": false,
                "message": "Number must be greater than or equal to 0", "path": ["advanced", "maxQueriesPerHour"],
            })
        );
    }

    #[test]
    fn username_length_is_bounded() {
        let body = json!({ "username": "x".repeat(81), "password": "p", "serverPrivileges": {} });
        assert_eq!(issues(body, true)[0]["message"], "String must contain at most 80 character(s)");
    }

    #[test]
    fn update_password_is_optional_and_may_be_empty() {
        let (_, input) = parse_user_input(&json!({ "password": "", "serverPrivileges": {} }), false).unwrap();
        assert_eq!(input.password.as_deref(), Some(""));
    }

    #[test]
    fn refuses_non_objects() {
        let i = issues(json!([]), true);
        assert_eq!(i.len(), 1);
        assert_eq!(i[0]["message"], "Expected object, received array");
    }
}
