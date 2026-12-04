//! Sending a request: variables, inherited headers and auth, interpolation,
//! then the HTTP call itself (`reqwest`) and its response, secrets masked.

use std::{
    collections::HashMap,
    sync::LazyLock,
    time::{Duration, Instant},
};

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use rand::Rng;
use regex::Regex;
use serde_json::{json, Map, Value};
use url::form_urlencoded;

pub const DEFAULT_TIMEOUT_MS: u64 = 30_000;
pub const MAX_TIMEOUT_MS: u64 = 300_000;
/// The response body read at most.
pub const MAX_BODY: usize = 10 * 1024 * 1024;
/// Binary bodies (anything not text) returned in base64 up to this size.
pub const MAX_BASE64: usize = 5 * 1024 * 1024;
/// A file sent as a body (`binary` mode or a multipart file) at most, before base64.
pub const MAX_UPLOAD: usize = 5 * 1024 * 1024;
/// The JSON bodies that may carry such a file (send, request save) at most.
pub const MAX_JSON_BODY: usize = 16 * 1024 * 1024;
/// The sent body echoed back at most.
pub const MAX_ECHO: usize = 64 * 1024;
pub const MASK: &str = "••••••";

static VAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{\{\s*([^{}]*?)\s*\}\}").unwrap());
static SCHEME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z][A-Za-z0-9+.-]*://").unwrap());

fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn enabled(v: &Value) -> bool {
    v.get("enabled").and_then(Value::as_bool).unwrap_or(true)
}

fn items(v: Option<&Value>) -> &[Value] {
    v.and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

/// `{{name}}` replaced by its value in one pass; the dynamic `$guid`,
/// `$timestamp`, `$isoTimestamp` and `$randomInt` when not defined; unknown
/// names left as they are.
pub fn interpolate(text: &str, vars: &HashMap<String, String>) -> String {
    if !text.contains("{{") {
        return text.to_string();
    }
    VAR.replace_all(text, |c: &regex::Captures| {
        let name = &c[1];
        if let Some(v) = vars.get(name) {
            return v.clone();
        }
        match name {
            "$guid" => uuid::Uuid::new_v4().to_string(),
            "$timestamp" => chrono::Utc::now().timestamp().to_string(),
            "$isoTimestamp" => dblumi_base::time::now_iso(),
            "$randomInt" => rand::thread_rng().gen_range(0..1000).to_string(),
            _ => c[0].to_string(),
        }
    })
    .into_owned()
}

/// The variables of a request, lowest precedence first: the base URL, the
/// collection, the folders (root to nearest), the environment, then the
/// request's `vars.pre` (each interpolated with what is below it) and the
/// runtime variables on top.
pub fn build_vars(
    base_url: Option<&str>,
    collection: &[(String, String)],
    folders_nearest_first: &[Vec<(String, String)>],
    environment: &[(String, String)],
    pre: &Value,
    runtime: &[(String, String)],
) -> HashMap<String, String> {
    let mut vars = HashMap::new();
    if let Some(b) = base_url.filter(|b| !b.is_empty()) {
        vars.insert("baseUrl".to_string(), b.to_string());
    }
    // Bruno's precedence: collection < environment < folders (root first, nearest last).
    let layers = std::iter::once(collection).chain(std::iter::once(environment)).chain(folders_nearest_first.iter().rev().map(Vec::as_slice));
    for layer in layers {
        for (k, v) in layer {
            vars.insert(k.clone(), v.clone());
        }
    }
    for rule in items(Some(pre)).iter().filter(|r| enabled(r)) {
        let name = str_of(rule, "name").trim();
        if !name.is_empty() {
            let value = interpolate(str_of(rule, "value"), &vars);
            vars.insert(name.to_string(), value);
        }
    }
    for (k, v) in runtime {
        vars.insert(k.clone(), v.clone());
    }
    vars
}

/// The enabled headers of the layers, in order: a later one replaces an
/// earlier one of the same name (case-insensitive).
pub fn merge_headers(layers: &[&Value]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for layer in layers {
        for h in items(Some(layer)).iter().filter(|h| enabled(h)) {
            let name = str_of(h, "name").trim();
            if name.is_empty() {
                continue;
            }
            out.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
            out.push((name.to_string(), str_of(h, "value").to_string()));
        }
    }
    out
}

/// The request's auth unless `inherit`, else the nearest folder's that is
/// not, else the collection's.
pub fn effective_auth(request: &Value, folders_nearest_first: &[&Value], collection: &Value) -> Value {
    let concrete = |a: &&&Value| a.get("type").and_then(Value::as_str).is_some_and(|t| t != "inherit");
    std::iter::once(&request)
        .chain(folders_nearest_first.iter())
        .find(concrete)
        .or(Some(&collection).filter(concrete))
        .map(|a| (*a).clone())
        .unwrap_or_else(|| json!({ "type": "none" }))
}

/// Every secret value (of 3 characters or more) replaced by [`MASK`].
pub fn mask(text: &str, secrets: &[String]) -> String {
    let mut out = text.to_string();
    for s in secrets {
        if s.chars().count() >= 3 {
            out = out.replace(s.as_str(), MASK);
        }
    }
    out
}

/// What the collection and the folders bring to a request.
pub struct Context {
    /// The connection's `options` (`tlsVerify`, `timeoutMs`, `followRedirects`).
    pub options: Value,
    pub collection: Value,
    /// Folder specs, the request's own folder first.
    pub folders: Vec<Value>,
    pub vars: HashMap<String, String>,
    /// The plain values to mask.
    pub secrets: Vec<String>,
}

/// A request ready to go.
#[derive(Debug, Clone)]
pub struct Prepared {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    pub timeout_ms: u64,
    pub follow_redirects: bool,
    pub tls_verify: bool,
    pub secrets: Vec<String>,
}

impl Prepared {
    fn has_header(&self, name: &str) -> bool {
        self.headers.iter().any(|(n, _)| n.eq_ignore_ascii_case(name))
    }

    fn set_header(&mut self, name: &str, value: String) {
        self.headers.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
        self.headers.push((name.to_string(), value));
    }

    fn default_header(&mut self, name: &str, value: &str) {
        if !self.has_header(name) {
            self.headers.push((name.to_string(), value.to_string()));
        }
    }

    /// The request as echoed back: secrets masked, the body cut at [`MAX_ECHO`].
    pub fn echo(&self) -> Value {
        let headers: Vec<Value> = self.headers.iter().map(|(n, v)| json!([n, mask(v, &self.secrets)])).collect();
        let mut out = json!({ "method": self.method, "url": mask(&self.url, &self.secrets), "headers": headers });
        if let Some(b) = &self.body {
            let cut = &b[..b.len().min(MAX_ECHO)];
            out["body"] = match std::str::from_utf8(cut) {
                Err(e) if e.error_len().is_some() => format!("<binaire : {} octets>", b.len()).into(),
                _ => mask(&String::from_utf8_lossy(cut), &self.secrets).into(),
            };
        }
        out
    }

    pub fn masked_url(&self) -> String {
        mask(&self.url, &self.secrets)
    }
}

fn option_str(options: &Value, key: &str) -> Option<String> {
    match options.get(key) {
        Some(Value::String(s)) => Some(s.trim().to_string()),
        Some(Value::Number(n)) => Some(n.to_string()),
        Some(Value::Bool(b)) => Some(b.to_string()),
        _ => None,
    }
}

fn append_query(url: &mut String, pairs: &[(String, String)]) {
    if pairs.is_empty() {
        return;
    }
    let (base, fragment) = match url.find('#') {
        Some(i) => (url[..i].to_string(), url[i..].to_string()),
        None => (url.clone(), String::new()),
    };
    let mut base = base;
    let encoded: Vec<String> = pairs
        .iter()
        .map(|(k, v)| format!("{}={}", form_urlencoded::byte_serialize(k.as_bytes()).collect::<String>(), form_urlencoded::byte_serialize(v.as_bytes()).collect::<String>()))
        .collect();
    if !base.contains('?') {
        base.push('?');
    } else if !base.ends_with('?') && !base.ends_with('&') {
        base.push('&');
    }
    base.push_str(&encoded.join("&"));
    *url = base + &fragment;
}

/// The request `spec` (normalized) made concrete in `ctx`.
pub fn prepare(spec: &Value, ctx: &Context) -> Prepared {
    let vars = &ctx.vars;
    let i = |s: &str| interpolate(s, vars);
    let mut secrets = ctx.secrets.clone();

    let mut url = i(str_of(spec, "url")).trim().to_string();
    if !url.is_empty() && !SCHEME.is_match(&url) {
        url = format!("http://{url}");
    }
    let mut query: Vec<(String, String)> = items(spec.get("params"))
        .iter()
        .filter(|p| enabled(p) && !str_of(p, "name").trim().is_empty())
        .map(|p| (i(str_of(p, "name")), i(str_of(p, "value"))))
        .collect();

    let folder_headers: Vec<&Value> = ctx.folders.iter().rev().map(|f| f.get("headers").unwrap_or(&Value::Null)).collect();
    let mut layers = vec![ctx.collection.get("headers").unwrap_or(&Value::Null)];
    layers.extend(folder_headers);
    layers.push(spec.get("headers").unwrap_or(&Value::Null));
    let headers = merge_headers(&layers).into_iter().map(|(n, v)| (i(&n), i(&v))).collect();

    let settings = spec.get("settings").unwrap_or(&Value::Null);
    let timeout_ms = settings
        .get("timeoutMs")
        .and_then(Value::as_u64)
        .or_else(|| option_str(&ctx.options, "timeoutMs").and_then(|t| t.parse::<f64>().ok()).filter(|t| *t > 0.0).map(|t| t as u64))
        .unwrap_or(DEFAULT_TIMEOUT_MS)
        .clamp(1, MAX_TIMEOUT_MS);
    let follow_redirects = settings
        .get("followRedirects")
        .and_then(Value::as_bool)
        .unwrap_or_else(|| option_str(&ctx.options, "followRedirects").as_deref() != Some("false"));
    let tls_verify = option_str(&ctx.options, "tlsVerify").as_deref() != Some("false");

    let mut p = Prepared {
        method: crate::spec::method(spec.get("method")),
        url: String::new(),
        headers,
        body: None,
        timeout_ms,
        follow_redirects,
        tls_verify,
        secrets: Vec::new(),
    };

    let folder_auths: Vec<&Value> = ctx.folders.iter().map(|f| f.get("auth").unwrap_or(&Value::Null)).collect();
    let auth = effective_auth(spec.get("auth").unwrap_or(&Value::Null), &folder_auths, ctx.collection.get("auth").unwrap_or(&Value::Null));
    match str_of(&auth, "type") {
        "bearer" => {
            let token = i(str_of(&auth, "token"));
            if !p.has_header("Authorization") {
                p.headers.push(("Authorization".into(), format!("Bearer {token}")));
            }
        }
        "basic" => {
            let creds = format!("{}:{}", i(str_of(&auth, "username")), i(str_of(&auth, "password")));
            let encoded = B64.encode(creds.as_bytes());
            if secrets.iter().any(|s| s.chars().count() >= 3 && creds.contains(s.as_str())) {
                secrets.push(encoded.clone());
            }
            p.set_header("Authorization", format!("Basic {encoded}"));
        }
        "apikey" => {
            let key = i(str_of(&auth, "key"));
            let value = i(str_of(&auth, "value"));
            if !key.trim().is_empty() {
                if str_of(&auth, "in") == "query" {
                    query.push((key, value));
                } else {
                    p.set_header(key.trim(), value);
                }
            }
        }
        _ => {}
    }
    append_query(&mut url, &query);
    p.url = url;

    let body = spec.get("body").unwrap_or(&Value::Null);
    match str_of(body, "mode") {
        mode @ ("json" | "text" | "xml") => {
            let content_type = match mode {
                "json" => "application/json",
                "xml" => "application/xml",
                _ => "text/plain",
            };
            p.default_header("Content-Type", content_type);
            p.body = Some(i(str_of(body, "content")).into_bytes());
        }
        "form" => {
            let mut form = form_urlencoded::Serializer::new(String::new());
            for f in items(body.get("fields")).iter().filter(|f| enabled(f)) {
                form.append_pair(&i(str_of(f, "name")), &i(str_of(f, "value")));
            }
            p.default_header("Content-Type", "application/x-www-form-urlencoded");
            p.body = Some(form.finish().into_bytes());
        }
        "multipart" => {
            let boundary = format!("----dblumi{}", uuid::Uuid::new_v4().simple());
            let mut out: Vec<u8> = Vec::new();
            for f in items(body.get("fields")).iter().filter(|f| enabled(f)) {
                let name = i(str_of(f, "name")).replace('"', "%22");
                out.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
                if str_of(f, "type") == "file" {
                    let file_name = str_of(f, "fileName").replace('"', "%22");
                    let file_name = if file_name.is_empty() { "file".to_string() } else { file_name };
                    let ct = Some(str_of(f, "contentType")).filter(|c| !c.is_empty()).unwrap_or("application/octet-stream");
                    out.extend_from_slice(
                        format!("Content-Disposition: form-data; name=\"{name}\"; filename=\"{file_name}\"\r\nContent-Type: {ct}\r\n\r\n").as_bytes(),
                    );
                    out.extend_from_slice(&B64.decode(str_of(f, "fileBase64").trim()).unwrap_or_default());
                } else {
                    out.extend_from_slice(format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes());
                    out.extend_from_slice(i(str_of(f, "value")).as_bytes());
                }
                out.extend_from_slice(b"\r\n");
            }
            out.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
            p.set_header("Content-Type", format!("multipart/form-data; boundary={boundary}"));
            p.body = Some(out);
        }
        "graphql" => {
            let variables = serde_json::from_str::<Value>(&i(str_of(body, "variables"))).ok().filter(Value::is_object).unwrap_or_else(|| json!({}));
            let payload = json!({ "query": i(str_of(body, "query")), "variables": variables });
            p.default_header("Content-Type", "application/json");
            p.body = Some(payload.to_string().into_bytes());
        }
        "binary" => {
            let bytes = B64.decode(str_of(body, "fileBase64").trim()).unwrap_or_default();
            if !bytes.is_empty() {
                let ct = Some(str_of(body, "contentType").trim()).filter(|c| !c.is_empty()).unwrap_or("application/octet-stream");
                p.default_header("Content-Type", ct);
                p.body = Some(bytes);
            }
        }
        _ => {}
    }
    p.default_header("User-Agent", "dblumi");

    // The URL-encoded forms of the secrets show in a query string.
    let encoded: Vec<String> = secrets
        .iter()
        .map(|s| form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>())
        .filter(|e| !secrets.contains(e))
        .collect();
    secrets.extend(encoded);
    secrets.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    secrets.dedup();
    p.secrets = secrets;
    p
}

/// What a send produced: the response for the client and the history fields.
pub struct Outcome {
    pub response: Value,
    pub status: Option<u16>,
    pub error: Option<String>,
    pub duration_ms: u64,
    pub size_bytes: u64,
}

fn error_detail(e: &reqwest::Error) -> String {
    let mut parts = vec![e.to_string()];
    let mut source = std::error::Error::source(e);
    while let Some(s) = source {
        let text = s.to_string();
        if !parts.iter().any(|p| p.contains(&text)) {
            parts.push(text);
        }
        source = s.source();
    }
    parts.join(" : ")
}

pub(crate) fn french_error(e: &reqwest::Error, timeout_ms: u64) -> String {
    if e.is_timeout() {
        format!("Délai dépassé ({timeout_ms} ms).")
    } else if e.is_redirect() {
        "Trop de redirections.".into()
    } else if e.is_connect() {
        format!("Connexion impossible : {}", error_detail(e))
    } else if e.is_builder() {
        format!("Requête invalide : {}", error_detail(e))
    } else {
        format!("Échec de la requête : {}", error_detail(e))
    }
}

pub(crate) fn is_loopback(url: &reqwest::Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

fn failed(p: &Prepared, error: String, started: Instant) -> Outcome {
    let duration_ms = started.elapsed().as_millis() as u64;
    Outcome {
        response: json!({ "sizeBytes": 0, "durationMs": duration_ms, "request": p.echo(), "error": mask(&error, &p.secrets) }),
        status: None,
        error: Some(mask(&error, &p.secrets)),
        duration_ms,
        size_bytes: 0,
    }
}

/// Whether a response of this content type is shown as text (else sent in base64).
pub fn is_text_type(content_type: &str) -> bool {
    let ct = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    if ct.is_empty() || ct.starts_with("text/") || ct.ends_with("x-www-form-urlencoded") {
        return true;
    }
    // On the subtype's words: `problem+json`, `x-yaml`, but not `vnd.openxmlformats-…`.
    let subtype = ct.split_once('/').map_or(ct.as_str(), |(_, s)| s);
    subtype
        .split(['+', '.', '-'])
        .any(|w| matches!(w, "json" | "ndjson" | "jsonl" | "xml" | "javascript" | "ecmascript" | "yaml" | "yml" | "csv"))
}

/// Bytes without content type: binary unless valid UTF-8 (a character cut at
/// the very end, by a truncation, does not count) without NUL.
pub fn is_binary_bytes(body: &[u8]) -> bool {
    match std::str::from_utf8(body) {
        Ok(s) => s.contains('\0'),
        Err(e) => e.error_len().is_some() || body[..e.valid_up_to()].contains(&0),
    }
}

fn percent_decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            if let Some(v) = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// The file name of a `Content-Disposition` header: `filename*=UTF-8''…`
/// (RFC 5987) first, else `filename="…"`; without any directory.
pub fn disposition_file_name(header: &str) -> Option<String> {
    let mut plain = None;
    let mut extended = None;
    for part in header.split(';').skip(1) {
        let Some((key, value)) = part.split_once('=') else { continue };
        let value = value.trim();
        match key.trim().to_ascii_lowercase().as_str() {
            "filename*" => {
                let mut it = value.splitn(3, '\'');
                let (charset, _lang, encoded) = (it.next().unwrap_or(""), it.next(), it.next());
                if let Some(encoded) = encoded {
                    let bytes = percent_decode(encoded.trim_matches('"'));
                    extended = Some(if charset.eq_ignore_ascii_case("utf-8") {
                        String::from_utf8_lossy(&bytes).into_owned()
                    } else {
                        bytes.iter().map(|&c| c as char).collect()
                    });
                }
            }
            "filename" => {
                let v = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(value);
                plain = Some(v.replace("\\\"", "\"").replace("\\\\", "\\"));
            }
            _ => {}
        }
    }
    extended
        .or(plain)
        .map(|n| n.rsplit(['/', '\\']).next().unwrap_or("").trim().to_string())
        .filter(|n| !n.is_empty())
}

/// Sends `p`: the response, or the network failure in `error`.
pub async fn execute(p: &Prepared) -> Outcome {
    let started = Instant::now();
    if p.url.is_empty() {
        return failed(p, "L'URL est requise.".into(), started);
    }
    let url = match reqwest::Url::parse(&p.url) {
        Ok(u) if matches!(u.scheme(), "http" | "https") => u,
        Ok(u) => return failed(p, format!("Protocole non pris en charge : {}.", u.scheme()), started),
        Err(e) => return failed(p, format!("URL invalide : {e}."), started),
    };
    let method = match reqwest::Method::from_bytes(p.method.as_bytes()) {
        Ok(m) => m,
        Err(_) => return failed(p, format!("Méthode invalide : {}.", p.method), started),
    };
    let mut builder = reqwest::Client::builder()
        .timeout(Duration::from_millis(p.timeout_ms))
        .redirect(if p.follow_redirects { reqwest::redirect::Policy::limited(10) } else { reqwest::redirect::Policy::none() })
        .danger_accept_invalid_certs(!p.tls_verify);
    if is_loopback(&url) {
        builder = builder.no_proxy();
    }
    let client = match builder.build() {
        Ok(c) => c,
        Err(e) => return failed(p, french_error(&e, p.timeout_ms), started),
    };
    let mut req = client.request(method, url);
    for (n, v) in &p.headers {
        req = req.header(n.as_str(), v.as_str());
    }
    if let Some(b) = &p.body {
        req = req.body(b.clone());
    }
    let mut res = match req.send().await {
        Ok(r) => r,
        Err(e) => return failed(p, french_error(&e, p.timeout_ms), started),
    };

    let status = res.status();
    let headers: Vec<Value> =
        res.headers().iter().map(|(n, v)| json!([n.as_str(), String::from_utf8_lossy(v.as_bytes())])).collect();
    let content_type = res.headers().get(reqwest::header::CONTENT_TYPE).map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned());
    let mut body: Vec<u8> = Vec::new();
    let mut truncated = false;
    let mut read_error = None;
    loop {
        match res.chunk().await {
            Ok(Some(chunk)) => {
                let room = MAX_BODY - body.len();
                if chunk.len() > room {
                    body.extend_from_slice(&chunk[..room]);
                    truncated = true;
                    break;
                }
                body.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(e) => {
                read_error = Some(french_error(&e, p.timeout_ms));
                break;
            }
        }
    }
    let duration_ms = started.elapsed().as_millis() as u64;

    let mut out = Map::new();
    out.insert("status".into(), status.as_u16().into());
    out.insert("statusText".into(), status.canonical_reason().unwrap_or("").into());
    out.insert("headers".into(), Value::Array(headers));
    let binary = content_type.as_deref().map_or_else(|| is_binary_bytes(&body), |c| !is_text_type(c));
    if binary {
        if !truncated && body.len() <= MAX_BASE64 {
            out.insert("bodyBase64".into(), B64.encode(&body).into());
        } else {
            truncated = true;
        }
        out.insert("binary".into(), true.into());
    } else {
        out.insert("body".into(), String::from_utf8_lossy(&body).into_owned().into());
    }
    if let Some(name) = res.headers().get(reqwest::header::CONTENT_DISPOSITION).and_then(|v| disposition_file_name(&String::from_utf8_lossy(v.as_bytes()))) {
        out.insert("fileName".into(), name.into());
    }
    if let Some(ct) = &content_type {
        out.insert("contentType".into(), ct.clone().into());
    }
    out.insert("sizeBytes".into(), body.len().into());
    out.insert("durationMs".into(), duration_ms.into());
    if truncated {
        out.insert("truncated".into(), true.into());
    }
    out.insert("request".into(), p.echo());
    let error = read_error.map(|e| mask(&e, &p.secrets));
    if let Some(e) = &error {
        out.insert("error".into(), e.clone().into());
    }
    Outcome { response: Value::Object(out), status: Some(status.as_u16()), error, duration_ms, size_bytes: body.len() as u64 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    fn pairs(p: &[(&str, &str)]) -> Vec<(String, String)> {
        p.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn interpolation_is_one_pass() {
        let v = vars(&[("a", "1"), ("b", "{{a}}"), ("host", "x.io")]);
        assert_eq!(interpolate("http://{{ host }}/{{a}}?b={{b}}&c={{missing}}", &v), "http://x.io/1?b={{a}}&c={{missing}}");
        assert_eq!(interpolate("{{$guid}}", &v).len(), 36);
        assert!(interpolate("{{$timestamp}}", &v).parse::<i64>().unwrap() > 1_600_000_000);
        assert!(interpolate("{{$randomInt}}", &v).parse::<u32>().unwrap() < 1000);
        assert!(interpolate("{{$isoTimestamp}}", &v).contains('T'));
        assert_eq!(interpolate("{{}} {{ }}", &v), "{{}} {{ }}");
    }

    #[test]
    fn variables_follow_the_precedence() {
        let pre = json!([
            { "name": "auth", "value": "Bearer {{token}}", "enabled": true },
            { "name": "off", "value": "pre", "enabled": false },
        ]);
        let v = build_vars(
            Some("http://base"),
            &pairs(&[("token", "col"), ("c", "col"), ("f", "col"), ("e", "col"), ("baseUrl", "http://col")]),
            &[pairs(&[("f", "near"), ("token", "near")]), pairs(&[("f", "root"), ("r", "root")])],
            &pairs(&[("e", "env"), ("token", "env"), ("r", "env")]),
            &pre,
            &pairs(&[("auth", "runtime"), ("rt", "1")]),
        );
        assert_eq!(v["baseUrl"], "http://col");
        assert_eq!(v["c"], "col");
        assert_eq!(v["f"], "near");
        assert_eq!(v["r"], "root");
        assert_eq!(v["e"], "env");
        assert_eq!(v["token"], "near");
        assert_eq!(v["auth"], "runtime");
        assert!(!v.contains_key("off"));
        let v = build_vars(Some("http://base"), &[], &[], &pairs(&[("token", "t")]), &pre, &[]);
        assert_eq!(v["auth"], "Bearer t");
        assert_eq!(v["baseUrl"], "http://base");
    }

    #[test]
    fn headers_merge_case_insensitively() {
        let col = json!([{ "name": "X-A", "value": "col", "enabled": true }, { "name": "X-B", "value": "col", "enabled": true }]);
        let folder = json!([{ "name": "x-a", "value": "folder", "enabled": true }, { "name": "X-C", "value": "off", "enabled": false }]);
        let req = json!([{ "name": "X-B", "value": "req", "enabled": true }]);
        assert_eq!(merge_headers(&[&col, &folder, &req]), pairs(&[("x-a", "folder"), ("X-B", "req")]));
    }

    #[test]
    fn auth_is_inherited() {
        let inherit = json!({ "type": "inherit" });
        let bearer = json!({ "type": "bearer", "token": "t" });
        let basic = json!({ "type": "basic", "username": "u", "password": "p" });
        let none = json!({ "type": "none" });
        assert_eq!(effective_auth(&bearer, &[&basic], &none), bearer);
        assert_eq!(effective_auth(&inherit, &[&inherit, &basic], &bearer), basic);
        assert_eq!(effective_auth(&inherit, &[&inherit], &bearer), bearer);
        assert_eq!(effective_auth(&inherit, &[], &inherit), none);
        assert_eq!(effective_auth(&none, &[&basic], &bearer), none);
    }

    fn ctx(vars: HashMap<String, String>, secrets: &[&str]) -> Context {
        Context {
            options: json!({ "timeoutMs": "5000", "tlsVerify": "false" }),
            collection: json!({ "headers": [{ "name": "Authorization", "value": "Token {{secret}}", "enabled": true }], "auth": { "type": "none" } }),
            folders: vec![json!({ "headers": [], "auth": { "type": "apikey", "key": "api_key", "value": "{{secret}}", "in": "query" } })],
            vars,
            secrets: secrets.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn prepare_builds_the_request_and_masks_secrets() {
        let spec = crate::spec::request_spec(&json!({
            "method": "post",
            "url": "{{host}}/items?x=1",
            "params": [{ "name": "q", "value": "a b" }, { "name": "off", "value": "1", "enabled": false }],
            "body": { "mode": "json", "content": "{\"k\":\"{{secret}}\"}" },
            "settings": { "timeoutMs": 1234 },
        }));
        let p = prepare(&spec, &ctx(vars(&[("host", "example.com"), ("secret", "hunter2")]), &["hunter2"]));
        assert_eq!(p.method, "POST");
        assert_eq!(p.url, "http://example.com/items?x=1&q=a+b&api_key=hunter2");
        assert_eq!(p.timeout_ms, 1234);
        assert!(!p.tls_verify && p.follow_redirects);
        assert!(p.headers.contains(&("Authorization".into(), "Token hunter2".into())));
        assert!(p.headers.contains(&("Content-Type".into(), "application/json".into())));
        assert!(p.headers.contains(&("User-Agent".into(), "dblumi".into())));
        let echo = p.echo();
        assert_eq!(echo["url"], format!("http://example.com/items?x=1&q=a+b&api_key={MASK}"));
        assert_eq!(echo["body"], format!("{{\"k\":\"{MASK}\"}}"));
        assert!(!echo.to_string().contains("hunter2"));
        // Too short to be masked.
        assert_eq!(mask("ab-ab", &["ab".into()]), "ab-ab");
    }

    #[test]
    fn prepare_bodies() {
        let c = ctx(vars(&[("v", "1")]), &[]);
        let form = prepare(&crate::spec::request_spec(&json!({ "url": "https://h", "body": { "mode": "form", "fields": [{ "name": "a", "value": "x y&{{v}}" }] } })), &c);
        assert_eq!(form.body.as_deref(), Some(&b"a=x+y%261"[..]));
        assert!(form.headers.contains(&("Content-Type".into(), "application/x-www-form-urlencoded".into())));
        let gql = prepare(&crate::spec::request_spec(&json!({ "url": "https://h", "body": { "mode": "graphql", "query": "{ a }", "variables": "nope" } })), &c);
        assert_eq!(serde_json::from_slice::<Value>(gql.body.as_deref().unwrap()).unwrap(), json!({ "query": "{ a }", "variables": {} }));
        let mp = prepare(
            &crate::spec::request_spec(&json!({ "url": "https://h", "body": { "mode": "multipart", "fields": [
                { "name": "t", "value": "{{v}}" },
                { "name": "f", "type": "file", "fileName": "a.txt", "fileBase64": B64.encode("hello"), "contentType": "text/plain" },
            ] } })),
            &c,
        );
        let text = String::from_utf8(mp.body.clone().unwrap()).unwrap();
        assert!(text.contains("name=\"t\"\r\n\r\n1\r\n"));
        assert!(text.contains("filename=\"a.txt\"\r\nContent-Type: text/plain\r\n\r\nhello\r\n"));
        assert!(mp.headers.iter().any(|(n, v)| n == "Content-Type" && v.starts_with("multipart/form-data; boundary=")));
        // An explicit content type wins; bearer does not replace an Authorization header.
        let xml = prepare(
            &crate::spec::request_spec(&json!({
                "url": "https://h",
                "headers": [{ "name": "content-type", "value": "text/xml" }],
                "auth": { "type": "bearer", "token": "b" },
                "body": { "mode": "xml", "content": "<a/>" },
            })),
            &c,
        );
        assert!(xml.headers.contains(&("content-type".into(), "text/xml".into())));
        assert!(!xml.headers.iter().any(|(n, _)| n == "Content-Type"));
        assert!(xml.headers.contains(&("Authorization".into(), "Token {{secret}}".into())));
    }

    #[test]
    fn binary_body_mode() {
        let c = ctx(vars(&[]), &[]);
        let spec = |body: Value, headers: Value| crate::spec::request_spec(&json!({ "method": "PUT", "url": "https://h", "headers": headers, "body": body }));
        let p = prepare(&spec(json!({ "mode": "binary", "fileName": "a.bin", "fileBase64": B64.encode([0u8, 0xff, 1]) }), json!([])), &c);
        assert_eq!(p.body.as_deref(), Some(&[0u8, 0xff, 1][..]));
        assert!(p.headers.contains(&("Content-Type".into(), "application/octet-stream".into())));
        assert_eq!(p.echo()["body"], "<binaire : 3 octets>");
        let p = prepare(&spec(json!({ "mode": "binary", "fileBase64": B64.encode("hi"), "contentType": "image/png" }), json!([])), &c);
        assert!(p.headers.contains(&("Content-Type".into(), "image/png".into())));
        let p = prepare(
            &spec(json!({ "mode": "binary", "fileBase64": B64.encode("hi"), "contentType": "image/png" }), json!([{ "name": "content-type", "value": "x/y" }])),
            &c,
        );
        assert!(p.headers.contains(&("content-type".into(), "x/y".into())));
        assert!(!p.headers.iter().any(|(n, _)| n == "Content-Type"));
        // No file: no body.
        let p = prepare(&spec(json!({ "mode": "binary" }), json!([])), &c);
        assert!(p.body.is_none());
        assert!(!p.headers.iter().any(|(n, _)| n.eq_ignore_ascii_case("content-type")));
    }

    #[test]
    fn text_or_binary() {
        for ct in ["text/html; charset=utf-8", "application/json", "application/problem+json", "application/xml", "application/javascript", "application/x-www-form-urlencoded", "application/x-yaml", "application/csv", ""] {
            assert!(is_text_type(ct), "{ct}");
        }
        for ct in ["application/octet-stream", "application/zip", "image/png", "application/pdf", "audio/mpeg", "application/vnd.openxmlformats-officedocument.wordprocessingml.document"] {
            assert!(!is_text_type(ct), "{ct}");
        }
        assert!(!is_binary_bytes("héllo".as_bytes()));
        assert!(!is_binary_bytes(&"héllo".as_bytes()[..2])); // cut in a character
        assert!(is_binary_bytes(&[0xff, 0xfe]));
        assert!(is_binary_bytes(b"a\0b"));
    }

    #[test]
    fn content_disposition_file_names() {
        assert_eq!(disposition_file_name("attachment; filename=\"report.pdf\"").as_deref(), Some("report.pdf"));
        assert_eq!(disposition_file_name("attachment; filename=data.csv").as_deref(), Some("data.csv"));
        assert_eq!(disposition_file_name("attachment; filename=\"a.zip\"; filename*=UTF-8''r%C3%A9sum%C3%A9%20v2.zip").as_deref(), Some("résumé v2.zip"));
        assert_eq!(disposition_file_name("attachment; FILENAME*=utf-8'fr'%E2%82%AC.txt").as_deref(), Some("€.txt"));
        assert_eq!(disposition_file_name("attachment; filename=\"../../etc/passwd\"").as_deref(), Some("passwd"));
        assert_eq!(disposition_file_name("inline").as_deref(), None);
        assert_eq!(disposition_file_name("attachment; filename=\"\"").as_deref(), None);
    }
}
