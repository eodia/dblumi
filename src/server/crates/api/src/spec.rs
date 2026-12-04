//! The JSON documents of a collection, normalized: every field present, with
//! its default when missing or of the wrong type. Secret variables are kept
//! encrypted (`"enc:<base64>"`) and masked on the way out.

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use dblumi_base::crypto;
use serde_json::{json, Map, Value};

pub const METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];

const ENC_PREFIX: &str = "enc:";

fn string(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

fn boolean(v: Option<&Value>, default: bool) -> bool {
    v.and_then(Value::as_bool).unwrap_or(default)
}

fn array(v: Option<&Value>) -> &[Value] {
    v.and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

fn one_of(v: Option<&Value>, allowed: &[&str], default: &str) -> String {
    v.and_then(Value::as_str).filter(|s| allowed.contains(s)).unwrap_or(default).to_string()
}

/// `KV`: `{ name, value, enabled, description? }`.
fn kv(v: &Value) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("name".into(), string(v.get("name")).into());
    m.insert("value".into(), string(v.get("value")).into());
    m.insert("enabled".into(), boolean(v.get("enabled"), true).into());
    if let Some(d) = v.get("description").and_then(Value::as_str) {
        m.insert("description".into(), d.into());
    }
    m
}

pub fn kv_list(v: Option<&Value>) -> Value {
    Value::Array(array(v).iter().filter(|x| x.is_object()).map(|x| Value::Object(kv(x))).collect())
}

/// `ApiAuth`, `default_type` when absent or unknown.
pub fn auth(v: Option<&Value>, default_type: &str) -> Value {
    let v = v.unwrap_or(&Value::Null);
    let kind = one_of(v.get("type"), &["inherit", "none", "bearer", "basic", "apikey"], default_type);
    match kind.as_str() {
        "bearer" => json!({ "type": "bearer", "token": string(v.get("token")) }),
        "basic" => json!({ "type": "basic", "username": string(v.get("username")), "password": string(v.get("password")) }),
        "apikey" => json!({
            "type": "apikey",
            "key": string(v.get("key")),
            "value": string(v.get("value")),
            "in": one_of(v.get("in"), &["header", "query"], "header"),
        }),
        other => json!({ "type": other }),
    }
}

/// `ApiBody`.
pub fn body(v: Option<&Value>) -> Value {
    let v = v.unwrap_or(&Value::Null);
    let mode = one_of(v.get("mode"), &["none", "json", "text", "xml", "form", "multipart", "graphql", "binary"], "none");
    match mode.as_str() {
        "json" | "text" | "xml" => json!({ "mode": mode, "content": string(v.get("content")) }),
        "form" => json!({ "mode": "form", "fields": kv_list(v.get("fields")) }),
        "multipart" => {
            let fields: Vec<Value> = array(v.get("fields"))
                .iter()
                .filter(|f| f.is_object())
                .map(|f| {
                    let mut m = kv(f);
                    m.insert("type".into(), one_of(f.get("type"), &["text", "file"], "text").into());
                    for key in ["fileName", "fileBase64", "contentType"] {
                        if let Some(s) = f.get(key).and_then(Value::as_str) {
                            m.insert(key.into(), s.into());
                        }
                    }
                    Value::Object(m)
                })
                .collect();
            json!({ "mode": "multipart", "fields": fields })
        }
        "graphql" => json!({ "mode": "graphql", "query": string(v.get("query")), "variables": string(v.get("variables")) }),
        "binary" => {
            let mut m = serde_json::Map::new();
            m.insert("mode".into(), "binary".into());
            for key in ["fileName", "fileBase64", "contentType"] {
                if let Some(s) = v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    m.insert(key.into(), s.into());
                }
            }
            Value::Object(m)
        }
        _ => json!({ "mode": "none" }),
    }
}

fn var_rules(v: Option<&Value>) -> Value {
    Value::Array(
        array(v)
            .iter()
            .filter(|x| x.is_object())
            .map(|x| json!({ "name": string(x.get("name")), "value": string(x.get("value")), "enabled": boolean(x.get("enabled"), true) }))
            .collect(),
    )
}

fn scripts(v: Option<&Value>) -> Value {
    let v = v.unwrap_or(&Value::Null);
    json!({ "pre": string(v.get("pre")), "post": string(v.get("post")) })
}

/// A request's method, upper-case (`GET` when missing).
pub fn method(v: Option<&Value>) -> String {
    let m = string(v).trim().to_uppercase();
    if m.is_empty() {
        "GET".into()
    } else {
        m
    }
}

/// `ApiRequestSpec`.
pub fn request_spec(v: &Value) -> Value {
    let vars = v.get("vars").unwrap_or(&Value::Null);
    let asserts: Vec<Value> = array(v.get("asserts"))
        .iter()
        .filter(|a| a.is_object())
        .map(|a| {
            json!({
                "expr": string(a.get("expr")),
                "op": a.get("op").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or("eq"),
                "value": string(a.get("value")),
                "enabled": boolean(a.get("enabled"), true),
            })
        })
        .collect();
    let settings = v.get("settings").unwrap_or(&Value::Null);
    let mut s = Map::new();
    if let Some(t) = settings.get("timeoutMs").and_then(Value::as_f64).filter(|t| *t > 0.0) {
        s.insert("timeoutMs".into(), json!(t as u64));
    }
    if let Some(f) = settings.get("followRedirects").and_then(Value::as_bool) {
        s.insert("followRedirects".into(), f.into());
    }
    let mut out = json!({
        "method": method(v.get("method")),
        "url": string(v.get("url")),
        "params": kv_list(v.get("params")),
        "headers": kv_list(v.get("headers")),
        "body": body(v.get("body")),
        "auth": auth(v.get("auth"), "inherit"),
        "vars": { "pre": var_rules(vars.get("pre")), "post": var_rules(vars.get("post")) },
        "asserts": asserts,
        "script": scripts(v.get("script")),
        "tests": string(v.get("tests")),
        "docs": string(v.get("docs")),
        "settings": s,
    });
    if let Some(o) = request_openapi(v.get("openapi")) {
        out["openapi"] = o;
    }
    out
}

/// The OpenAPI operation a request was imported from, for the resync:
/// `{ key, operationId?, params?, headers?, docsHash?, bodyHash? }`.
fn request_openapi(v: Option<&Value>) -> Option<Value> {
    let v = v.filter(|v| v.is_object())?;
    let key = string(v.get("key"));
    if key.trim().is_empty() {
        return None;
    }
    let mut m = Map::new();
    m.insert("key".into(), key.into());
    for k in ["operationId", "docsHash", "bodyHash"] {
        if let Some(s) = v.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()) {
            m.insert(k.into(), s.into());
        }
    }
    for k in ["params", "headers"] {
        if let Some(a) = v.get(k).and_then(Value::as_array) {
            m.insert(k.into(), Value::Array(a.iter().filter(|x| x.is_string()).cloned().collect()));
        }
    }
    Some(Value::Object(m))
}

/// The OpenAPI document a collection was imported from: `{ url?, fileName?, importedAt? }`.
fn collection_openapi(v: Option<&Value>) -> Option<Value> {
    let v = v.filter(|v| v.is_object())?;
    let mut m = Map::new();
    for k in ["url", "fileName", "importedAt"] {
        if let Some(s) = v.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()) {
            m.insert(k.into(), s.into());
        }
    }
    (m.contains_key("url") || m.contains_key("fileName")).then_some(Value::Object(m))
}

/// Where a scope spec lives: the collection (secrets allowed, auth `none` by
/// default) or a folder (no secret, auth `inherit` by default).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Collection,
    Folder,
}

/// Encrypts and decrypts the secret variables.
pub struct Secrets<'a> {
    pub key: &'a [u8; 32],
}

impl Secrets<'_> {
    pub fn encrypt(&self, plain: &str) -> String {
        format!("{ENC_PREFIX}{}", B64.encode(crypto::encrypt(self.key, plain)))
    }

    /// The plain value of a stored one (as it is when not encrypted, empty
    /// when it cannot be decrypted).
    pub fn decrypt(&self, stored: &str) -> String {
        match stored.strip_prefix(ENC_PREFIX) {
            Some(b) => B64.decode(b).ok().and_then(|bytes| crypto::decrypt(self.key, &bytes).ok()).unwrap_or_default(),
            None => stored.to_string(),
        }
    }
}

/// `ApiVar[]` as stored: a secret's value encrypted; a secret sent with
/// `value: null` keeps the stored value of the same-named secret of `previous`.
pub fn vars(v: Option<&Value>, allow_secret: bool, previous: Option<&Value>, secrets: &Secrets) -> Value {
    let previous = array(previous);
    Value::Array(
        array(v)
            .iter()
            .filter(|x| x.is_object())
            .map(|x| {
                let name = string(x.get("name"));
                let secret = allow_secret && boolean(x.get("secret"), false);
                let enabled = boolean(x.get("enabled"), true);
                let value = if secret {
                    match x.get("value") {
                        Some(Value::String(s)) if s.is_empty() => String::new(),
                        Some(Value::String(s)) => secrets.encrypt(s),
                        _ => previous
                            .iter()
                            .find(|p| p.get("secret").and_then(Value::as_bool) == Some(true) && string(p.get("name")) == name)
                            .map(|p| string(p.get("value")))
                            .unwrap_or_default(),
                    }
                } else {
                    string(x.get("value"))
                };
                json!({ "name": name, "value": value, "secret": secret, "enabled": enabled })
            })
            .collect(),
    )
}

/// Stored variables as returned: a secret's value is `""`, with `hasValue`.
pub fn mask_vars(stored: &Value) -> Value {
    Value::Array(
        array(Some(stored))
            .iter()
            .map(|v| {
                let mut v = v.clone();
                if v.get("secret").and_then(Value::as_bool) == Some(true) {
                    let has = v.get("value").and_then(Value::as_str).is_some_and(|s| !s.is_empty());
                    v["value"] = "".into();
                    v["hasValue"] = has.into();
                }
                v
            })
            .collect(),
    )
}

/// `ApiScopeSpec` as stored.
pub fn scope_spec(v: &Value, scope: Scope, previous: Option<&Value>, secrets: &Secrets) -> Value {
    let default_auth = if scope == Scope::Collection { "none" } else { "inherit" };
    let mut out = json!({
        "headers": kv_list(v.get("headers")),
        "auth": auth(v.get("auth"), default_auth),
        "vars": vars(v.get("vars"), scope == Scope::Collection, previous.and_then(|p| p.get("vars")), secrets),
        "script": scripts(v.get("script")),
        "tests": string(v.get("tests")),
        "docs": string(v.get("docs")),
    });
    if scope == Scope::Collection {
        if let Some(o) = collection_openapi(v.get("openapi")) {
            out["openapi"] = o;
        }
    }
    out
}

/// A stored scope spec as returned.
pub fn mask_scope(stored: &Value) -> Value {
    let mut v = stored.clone();
    if let Some(vars) = stored.get("vars") {
        v["vars"] = mask_vars(vars);
    }
    v
}

/// The `{ name: value }` of the enabled variables, secrets decrypted; the
/// plain secret values are added to `secret_values`.
pub fn resolve_vars(stored: &Value, secrets: &Secrets, secret_values: &mut Vec<String>) -> Vec<(String, String)> {
    array(Some(stored))
        .iter()
        .filter(|v| boolean(v.get("enabled"), true))
        .filter_map(|v| {
            let name = string(v.get("name"));
            if name.trim().is_empty() {
                return None;
            }
            let raw = string(v.get("value"));
            let value = if v.get("secret").and_then(Value::as_bool) == Some(true) {
                let plain = secrets.decrypt(&raw);
                secret_values.push(plain.clone());
                plain
            } else {
                raw
            };
            Some((name.trim().to_string(), value))
        })
        .collect()
}

/// [`resolve_vars`], then a user's personal values (`(name, stored)`,
/// encrypted) replace those of the same-named enabled variables; a personal
/// value is always a secret (added to `secret_values`).
pub fn resolve_vars_with(
    stored: &Value,
    personal: &[(String, String)],
    secrets: &Secrets,
    secret_values: &mut Vec<String>,
) -> Vec<(String, String)> {
    let mut resolved = resolve_vars(stored, secrets, secret_values);
    for (name, value) in resolved.iter_mut() {
        if let Some((_, enc)) = personal.iter().find(|(n, _)| n == name) {
            let plain = secrets.decrypt(enc);
            if !plain.is_empty() {
                secret_values.push(plain.clone());
                *value = plain;
            }
        }
    }
    resolved
}

/// A name of 1 to 200 characters, trimmed.
pub fn name(v: Option<&Value>) -> Result<String, &'static str> {
    let n = v.and_then(Value::as_str).map(str::trim).unwrap_or("");
    if n.is_empty() {
        return Err("Le nom est requis.");
    }
    if n.chars().count() > 200 {
        return Err("Le nom ne doit pas dépasser 200 caractères.");
    }
    Ok(n.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; 32] = [7; 32];

    #[test]
    fn request_spec_fills_defaults() {
        let s = request_spec(&json!({ "method": "post", "headers": [{ "name": "A" }], "body": { "mode": "bogus" } }));
        assert_eq!(s["method"], "POST");
        assert_eq!(s["url"], "");
        assert_eq!(s["headers"][0], json!({ "name": "A", "value": "", "enabled": true }));
        assert_eq!(s["body"], json!({ "mode": "none" }));
        assert_eq!(s["auth"], json!({ "type": "inherit" }));
        assert_eq!(s["vars"], json!({ "pre": [], "post": [] }));
        assert_eq!(s["settings"], json!({}));
        assert_eq!(request_spec(&Value::Null)["method"], "GET");
        assert_eq!(
            body(Some(&json!({ "mode": "binary", "fileName": "a.bin", "fileBase64": "AA==", "contentType": "", "x": 1 }))),
            json!({ "mode": "binary", "fileName": "a.bin", "fileBase64": "AA==" })
        );
    }

    #[test]
    fn scope_defaults_depend_on_the_scope() {
        let secrets = Secrets { key: &KEY };
        assert_eq!(scope_spec(&json!({}), Scope::Collection, None, &secrets)["auth"]["type"], "none");
        let folder = scope_spec(&json!({ "vars": [{ "name": "x", "value": "1", "secret": true }] }), Scope::Folder, None, &secrets);
        assert_eq!(folder["auth"]["type"], "inherit");
        assert_eq!(folder["vars"][0], json!({ "name": "x", "value": "1", "secret": false, "enabled": true }));
    }

    #[test]
    fn secrets_are_encrypted_masked_and_kept() {
        let secrets = Secrets { key: &KEY };
        let stored = vars(Some(&json!([{ "name": "token", "value": "s3cret", "secret": true }, { "name": "u", "value": "v" }])), true, None, &secrets);
        let enc = stored[0]["value"].as_str().unwrap();
        assert!(enc.starts_with("enc:") && !enc.contains("s3cret"));
        assert_eq!(secrets.decrypt(enc), "s3cret");

        let masked = mask_vars(&stored);
        assert_eq!(masked[0], json!({ "name": "token", "value": "", "secret": true, "enabled": true, "hasValue": true }));
        assert_eq!(masked[1], json!({ "name": "u", "value": "v", "secret": false, "enabled": true }));

        // `null` keeps the stored value, a string replaces it, "" clears it.
        let kept = vars(Some(&json!([{ "name": "token", "value": null, "secret": true }])), true, Some(&stored), &secrets);
        assert_eq!(kept[0]["value"], stored[0]["value"]);
        let replaced = vars(Some(&json!([{ "name": "token", "value": "other", "secret": true }])), true, Some(&stored), &secrets);
        assert_eq!(secrets.decrypt(replaced[0]["value"].as_str().unwrap()), "other");
        let cleared = vars(Some(&json!([{ "name": "token", "value": "", "secret": true }])), true, Some(&stored), &secrets);
        assert_eq!(mask_vars(&cleared)[0]["hasValue"], false);
        // Another name: nothing to keep.
        let other = vars(Some(&json!([{ "name": "x", "value": null, "secret": true }])), true, Some(&stored), &secrets);
        assert_eq!(other[0]["value"], "");

        let mut plain = Vec::new();
        let resolved = resolve_vars(&stored, &secrets, &mut plain);
        assert_eq!(resolved, vec![("token".into(), "s3cret".into()), ("u".into(), "v".into())]);
        assert_eq!(plain, vec!["s3cret".to_string()]);
    }

    #[test]
    fn openapi_origins_are_kept() {
        let s = request_spec(&json!({ "openapi": { "key": "GET /pets/{id}", "operationId": "getPet", "params": ["q", 1], "bodyHash": "", "x": 1 } }));
        assert_eq!(s["openapi"], json!({ "key": "GET /pets/{id}", "operationId": "getPet", "params": ["q"] }));
        assert!(request_spec(&json!({ "openapi": { "key": " " } })).get("openapi").is_none());
        let secrets = Secrets { key: &KEY };
        let origin = json!({ "openapi": { "url": "https://x/openapi.json", "importedAt": "2026-01-01T00:00:00Z", "y": 2 } });
        assert_eq!(scope_spec(&origin, Scope::Collection, None, &secrets)["openapi"], json!({ "url": "https://x/openapi.json", "importedAt": "2026-01-01T00:00:00Z" }));
        assert!(scope_spec(&origin, Scope::Folder, None, &secrets).get("openapi").is_none());
        assert!(scope_spec(&json!({ "openapi": { "importedAt": "x" } }), Scope::Collection, None, &secrets).get("openapi").is_none());
    }

    #[test]
    fn personal_values_override_and_are_secret() {
        let secrets = Secrets { key: &KEY };
        let stored = vars(
            Some(&json!([
                { "name": "token", "value": "", "secret": true },
                { "name": "user", "value": "shared" },
                { "name": "off", "value": "x", "enabled": false },
            ])),
            true,
            None,
            &secrets,
        );
        let personal = vec![
            ("token".to_string(), secrets.encrypt("mine")),
            ("user".to_string(), secrets.encrypt("me")),
            ("off".to_string(), secrets.encrypt("ignored")),
            ("unknown".to_string(), secrets.encrypt("ignored")),
        ];
        let mut plain = Vec::new();
        let resolved = resolve_vars_with(&stored, &personal, &secrets, &mut plain);
        assert_eq!(resolved, vec![("token".into(), "mine".into()), ("user".into(), "me".into())]);
        assert!(plain.contains(&"mine".to_string()) && plain.contains(&"me".to_string()));
        assert!(!plain.contains(&"ignored".to_string()));
    }

    #[test]
    fn names_are_checked() {
        assert_eq!(name(Some(&json!("  a "))), Ok("a".into()));
        assert_eq!(name(Some(&json!("  "))), Err("Le nom est requis."));
        assert_eq!(name(None), Err("Le nom est requis."));
        assert!(name(Some(&json!("x".repeat(201)))).is_err());
    }
}
