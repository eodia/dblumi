//! Port of `lib/trino.ts` and of the parts of `trino-client@0.2.9` it relies on
//! (the `/v1/statement` protocol, instance headers, `cancel`).
//!
//! Trino specifics that shape this file:
//! - SQL errors are NOT HTTP errors: they arrive with HTTP 200 inside `chunk.error`.
//! - The POST response is never handed out as a chunk: the first chunk is the
//!   first `nextUri` page. Pages with no data that still have a `nextUri` are
//!   skipped (`QueryIterator.next`).
//! - `/v1/statement` rejects a trailing `;`, even for non-SELECT statements.
//! - The client has no timeout of its own: callers pass an explicit deadline.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Duration;

use dblumi_driver::{DriverError, DriverResult, QueryColumn, Row};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::Method;
use serde_json::Value;
use tokio::time::Instant;

pub const TRINO_DEFAULT_PORT: i64 = 8080;
pub const TRINO_PING_TIMEOUT_MS: u64 = 10_000;

/// `cancel()` has no timeout of its own: without this bound a mute coordinator
/// would make the deadline path itself hang forever.
const TRINO_CANCEL_TIMEOUT_MS: u64 = 2_000;

/// Fallback identity — the coordinator rejects a request carrying no `X-Trino-User`.
const TRINO_FALLBACK_USER: &str = "dblumi";

const H_USER: &str = "X-Trino-User";
const H_SOURCE: &str = "X-Trino-Source";
const H_CATALOG: &str = "X-Trino-Catalog";
const H_SCHEMA: &str = "X-Trino-Schema";
const H_SESSION: &str = "X-Trino-Session";
const H_PREPARED: &str = "X-Trino-Prepared-Statement";

/// `{ catalog?, schema? }`; `None` and empty strings are the same "absent".
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrinoTarget {
    pub catalog: Option<String>,
    pub schema: Option<String>,
}

/// JS `String.prototype.trim` whitespace.
fn js_ws(c: char) -> bool {
    c == '\u{feff}' || (c != '\u{85}' && c.is_whitespace())
}

fn js_trim(s: &str) -> &str {
    s.trim_matches(js_ws)
}

/// Parses the `database` column into a Trino target.
/// Accepts "catalog", "catalog/schema" and "catalog.schema".
///
/// Case follows the Trino rule: an unquoted identifier is folded to lower case,
/// a quoted one keeps its case. Without the folding, `HIVE/DEFAULT` would build
/// `SHOW SCHEMAS FROM "HIVE"` (catalog not found) and a `table_schema =
/// 'DEFAULT'` filter matching nothing — an empty schema browser, no error.
pub fn parse_trino_target(database: Option<&str>) -> TrinoTarget {
    let segments: Vec<String> = js_trim(database.unwrap_or(""))
        .split(['/', '.'])
        .map(|raw| {
            let s = js_trim(raw);
            let quoted = s.len() >= 2 && s.starts_with('"') && s.ends_with('"');
            if quoted {
                js_trim(&s[1..s.len() - 1]).to_string()
            } else {
                s.to_lowercase()
            }
        })
        .filter(|s| !s.is_empty())
        .collect();
    let mut it = segments.into_iter();
    TrinoTarget { catalog: it.next(), schema: it.next() }
}

/// `a"b` → `"a""b"`
pub fn quote_trino_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// `a'b` → `'a''b'`
pub fn quote_trino_string(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// Quotes EACH dotted segment: `sch.tbl` → `"sch"."tbl"`.
/// Introspection returns `schema.table` when no schema is pinned, so quoting the
/// whole string would produce an unknown table named `sch.tbl`.
pub fn quote_trino_table(name: &str) -> String {
    name.split('.').map(quote_trino_ident).collect::<Vec<_>>().join(".")
}

/// Coordinator URL built like `createTrinoClient`.
///
/// The host may be pasted with its scheme ("https://trino.example.com") or be a
/// bare IPv6 literal: both would otherwise build an unparseable URL.
pub fn server_url(host: Option<&str>, port: Option<i64>, ssl: bool) -> String {
    let mut raw = js_trim(host.unwrap_or(""));
    if let Some(i) = raw.find("://") {
        let scheme = &raw[..i];
        let mut chars = scheme.chars();
        let valid = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'));
        if valid {
            raw = &raw[i + 3..];
        }
    }
    let raw = raw.trim_end_matches('/');
    let bare = if raw.is_empty() { "localhost" } else { raw };
    let host = if bare.contains(':') && !bare.starts_with('[') { format!("[{bare}]") } else { bare.to_string() };
    let port = port.filter(|p| *p != 0).unwrap_or(TRINO_DEFAULT_PORT);
    format!("{}://{host}:{port}", if ssl { "https" } else { "http" })
}

/// Settings of [`TrinoClient::new`] (`TrinoClientOptions`).
#[derive(Clone, Debug, Default)]
pub struct TrinoClientOptions {
    pub host: Option<String>,
    pub port: Option<i64>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub ssl: bool,
    /// "catalog" | "catalog/schema" | "catalog.schema"
    pub database: Option<String>,
}

/// Options of one [`TrinoClient::run`].
#[derive(Clone, Copy, Debug, Default)]
pub struct RunTrinoOptions {
    pub timeout_ms: Option<u64>,
    pub max_rows: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrinoResult {
    /// `dataType` holds the raw Trino type (varchar(10), bigint...).
    pub columns: Vec<QueryColumn>,
    /// `columns` zipped with `data` — duplicate column names overwrite each other.
    pub rows: Vec<Row>,
    /// Raw positional rows, for single-cell reads.
    pub data: Vec<Vec<Value>>,
    pub row_count: u64,
    /// Rows affected by a DML statement, when the coordinator reports one.
    pub update_count: Option<f64>,
    /// True when `max_rows` stopped the drain before the end of the result set.
    pub truncated: bool,
    pub query_id: Option<String>,
    pub state: Option<String>,
}

/// Why a request to the coordinator failed (what `toTrinoConnectionError` reads
/// from an axios error).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Transport {
    Status(u16),
    Refused,
    NotFound,
    Timeout,
    Other(String),
}

/// Turns a transport failure into an explicit French message.
pub fn connection_error(failure: &Transport, server: &str) -> DriverError {
    DriverError::new(match failure {
        Transport::Status(401) => format!(
            "Authentification refusée par le coordinateur Trino ({server}). Vérifiez l'utilisateur et le mot de passe."
        ),
        Transport::Status(403) => format!("Accès refusé par le coordinateur Trino ({server})."),
        Transport::Status(status) => format!(
            "Le serveur {server} a répondu HTTP {status}. Vérifiez l'URL et le port du coordinateur Trino."
        ),
        Transport::Refused => format!(
            "Connexion refusée par {server}. Vérifiez que le coordinateur Trino est démarré et que le port est correct."
        ),
        Transport::NotFound => format!("Hôte introuvable ({server}). Vérifiez le nom d'hôte."),
        Transport::Timeout => format!("Délai dépassé en contactant {server}."),
        Transport::Other(message) => format!("Impossible de joindre le coordinateur Trino ({server}) : {message}"),
    })
}

fn classify(err: &reqwest::Error) -> Transport {
    if err.is_builder() {
        return Transport::Other("Invalid URL".into());
    }
    if err.is_timeout() {
        return Transport::Timeout;
    }
    let mut innermost = err.to_string();
    let mut source: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(err);
    while let Some(e) = source {
        if let Some(io) = e.downcast_ref::<std::io::Error>() {
            match io.kind() {
                std::io::ErrorKind::ConnectionRefused => return Transport::Refused,
                std::io::ErrorKind::TimedOut => return Transport::Timeout,
                _ => {}
            }
        }
        let text = e.to_string();
        if text.contains("dns error") {
            return Transport::NotFound;
        }
        innermost = text;
        source = e.source();
    }
    Transport::Other(innermost)
}

/// Internal failure of a run, mapped to the Node messages by [`TrinoClient::run`].
enum Fail {
    /// `TrinoQueryError`: a statement rejected by the coordinator (HTTP 200 payload).
    Query(String),
    /// `TrinoDeadlineExceeded`.
    Deadline,
    Transport(Transport),
    Plain(String),
}

fn truthy_str(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string)
}

fn data_of(v: &Value) -> &[Value] {
    v.get("data").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

/// Error payload of a chunk, when present (`chunk.error` truthy).
fn chunk_error(v: &Value) -> Option<String> {
    let err = v.get("error")?;
    if !dblumi_driver::value::js_truthy(err) {
        return None;
    }
    Some(match err.get("message") {
        None | Some(Value::Null) => "Erreur Trino inconnue.".to_string(),
        Some(m) => dblumi_driver::value::js_string(m),
    })
}

/// The HTTP client of one connection (`Trino` of trino-client, plus the
/// server URL and default target `lib/trino.ts` keeps beside it).
pub struct TrinoClient {
    http: reqwest::Client,
    server: String,
    user: String,
    /// Non-empty password: Basic auth. Empty means "cluster without
    /// authentication": `X-Trino-User` only.
    password: Option<String>,
    /// Target the client was built with. `run` falls back to it when a caller
    /// passes no explicit target, so EVERY statement carries an explicit
    /// `X-Trino-Catalog` / `X-Trino-Schema`. Without this the request would
    /// inherit the instance headers, which every `X-Trino-Set-Catalog` response
    /// header rewrites: a single `USE other.schema` would durably re-bind the
    /// shared client for all users of that connection.
    target: TrinoTarget,
    /// Instance headers of trino-client's `Client`, rewritten after every
    /// successful response (`X-Trino-Set-Catalog`, `-Set-Schema`, `-Set-Session`,
    /// `-Clear-Session`, `-Added-Prepare`).
    headers: Mutex<BTreeMap<&'static str, String>>,
}

impl TrinoClient {
    /// `createTrinoClient`: no I/O.
    pub fn new(opts: &TrinoClientOptions) -> DriverResult<Self> {
        let target = parse_trino_target(opts.database.as_deref());
        let server = server_url(opts.host.as_deref(), opts.port, opts.ssl);
        // An empty user would drop X-Trino-User entirely and the coordinator
        // answers `401 Basic authentication or X-Trino-User must be sent`.
        let user = match js_trim(opts.username.as_deref().unwrap_or("")) {
            "" => TRINO_FALLBACK_USER.to_string(),
            u => u.to_string(),
        };
        let password = opts.password.clone().filter(|p| !p.is_empty());

        let mut headers = BTreeMap::new();
        headers.insert(H_USER, user.clone());
        headers.insert(H_SOURCE, "dblumi".to_string());
        if let Some(c) = &target.catalog {
            headers.insert(H_CATALOG, c.clone());
        }
        if let Some(s) = &target.schema {
            headers.insert(H_SCHEMA, s.clone());
        }

        let mut builder = reqwest::Client::builder();
        // axios only honours the proxy environment variables, never the system
        // proxy settings reqwest reads by default.
        let env_proxy = if opts.ssl { ["https_proxy", "HTTPS_PROXY"] } else { ["http_proxy", "HTTP_PROXY"] }
            .iter()
            .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()));
        match env_proxy.and_then(|p| reqwest::Proxy::all(p).ok()) {
            Some(proxy) => builder = builder.proxy(proxy.no_proxy(reqwest::NoProxy::from_env())),
            None => builder = builder.no_proxy(),
        }
        if opts.ssl {
            // TLS verification is deliberately disabled: Trino coordinators are
            // usually internal hosts with a self-signed certificate. Tracked debt —
            // this should become a per-connection `sslStrict` toggle.
            builder = builder.danger_accept_invalid_certs(true);
        }
        let http = builder.build().map_err(|e| DriverError::new(e.to_string()))?;

        Ok(Self { http, server, user, password, target, headers: Mutex::new(headers) })
    }

    pub fn server(&self) -> &str {
        &self.server
    }

    /// Target the client was built with.
    pub fn target(&self) -> &TrinoTarget {
        &self.target
    }

    /// Current instance headers (for tests and diagnostics; no secret inside).
    pub fn instance_headers(&self) -> BTreeMap<String, String> {
        self.lock_headers().iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
    }

    fn lock_headers(&self) -> std::sync::MutexGuard<'_, BTreeMap<&'static str, String>> {
        self.headers.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn url(&self, path: &str) -> String {
        if path.starts_with("http://") || path.starts_with("https://") {
            return path.to_string();
        }
        format!("{}/{}", self.server.trim_end_matches('/'), path.trim_start_matches('/'))
    }

    /// `Client.request()`: one HTTP call with the instance headers (overridden
    /// by `extra`), bounded by `deadline`.
    async fn request(
        &self,
        method: Method,
        path: &str,
        body: Option<&str>,
        extra: &[(&'static str, String)],
        deadline: Option<Instant>,
    ) -> Result<Value, Fail> {
        let fut = self.request_inner(method, path, body, extra);
        match deadline {
            None => fut.await,
            Some(d) => tokio::time::timeout_at(d, fut).await.unwrap_or(Err(Fail::Deadline)),
        }
    }

    async fn request_inner(
        &self,
        method: Method,
        path: &str,
        body: Option<&str>,
        extra: &[(&'static str, String)],
    ) -> Result<Value, Fail> {
        let mut merged = self.lock_headers().clone();
        for (k, v) in extra {
            merged.insert(k, v.clone());
        }
        let mut headers = HeaderMap::new();
        headers.insert(reqwest::header::ACCEPT, HeaderValue::from_static("application/json, text/plain, */*"));
        for (k, v) in merged.iter().filter(|(_, v)| !v.is_empty()) {
            if let (Ok(name), Ok(value)) = (HeaderName::from_bytes(k.as_bytes()), HeaderValue::from_bytes(v.as_bytes()))
            {
                headers.insert(name, value);
            }
        }
        let mut req = self.http.request(method, self.url(path)).headers(headers);
        if let Some(password) = &self.password {
            req = req.basic_auth(&self.user, Some(password));
        }
        if let Some(body) = body {
            req = req.body(body.to_string());
        }
        let resp = req.send().await.map_err(|e| Fail::Transport(classify(&e)))?;
        let status = resp.status();
        if !status.is_success() {
            return Err(Fail::Transport(Transport::Status(status.as_u16())));
        }
        self.absorb(resp.headers());
        let bytes = resp.bytes().await.map_err(|e| Fail::Transport(classify(&e)))?;
        // axios hands back the raw text when the body is not JSON.
        Ok(serde_json::from_slice(&bytes).unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into())))
    }

    /// Instance header rewrite of `Client.request()` after a successful response.
    fn absorb(&self, resp: &HeaderMap) {
        let get = |name: &str| {
            let values: Vec<&str> = resp.get_all(name).iter().filter_map(|v| v.to_str().ok()).collect();
            (!values.is_empty()).then(|| values.join(", "))
        };
        let mut h = self.lock_headers();
        if let Some(v) = get("x-trino-set-catalog") {
            h.insert(H_CATALOG, v);
        } else if !h.contains_key(H_CATALOG) {
            if let Some(c) = &self.target.catalog {
                h.insert(H_CATALOG, c.clone());
            }
        }
        if let Some(v) = get("x-trino-set-schema") {
            h.insert(H_SCHEMA, v);
        } else if !h.contains_key(H_SCHEMA) {
            if let Some(s) = &self.target.schema {
                h.insert(H_SCHEMA, s.clone());
            }
        }
        if let Some(v) = get("x-trino-set-session") {
            h.insert(H_SESSION, v);
        }
        if resp.contains_key("x-trino-clear-session") {
            h.remove(H_SESSION);
        }
        if let Some(added) = get("x-trino-added-prepare") {
            let prep = h.get(H_PREPARED).filter(|p| !p.is_empty()).map(|p| format!("{p},")).unwrap_or_default();
            h.insert(H_PREPARED, format!("{prep}{added}"));
        }
        h.retain(|_, v| !v.is_empty());
    }

    /// Best-effort server-side cancellation, bounded so it can never hang.
    pub async fn cancel_quietly(&self, query_id: &str) {
        let deadline = Instant::now() + Duration::from_millis(TRINO_CANCEL_TIMEOUT_MS);
        let _ = self.request(Method::DELETE, &format!("/v1/query/{query_id}"), None, &[], Some(deadline)).await;
    }

    /// `runTrino`: runs a single statement and drains the whole result set.
    ///
    /// `target` overrides catalog/schema PER QUERY: the instance headers drift
    /// with `X-Trino-Set-Catalog` / `X-Trino-Set-Schema` response headers, so
    /// relying on them would differ between users sharing the same connection.
    /// When the caller passes none, the target the client was created with is used.
    pub async fn run(&self, sql: &str, target: Option<&TrinoTarget>, opts: RunTrinoOptions) -> DriverResult<TrinoResult> {
        let query = js_trim(js_trim(sql).trim_end_matches(';'));
        if query.is_empty() {
            return Err(DriverError::new("Empty SQL statement"));
        }
        let target = target.unwrap_or(&self.target);
        let mut extra = Vec::new();
        if let Some(c) = target.catalog.as_deref().filter(|c| !c.is_empty()) {
            extra.push((H_CATALOG, c.to_string()));
        }
        if let Some(s) = target.schema.as_deref().filter(|s| !s.is_empty()) {
            extra.push((H_SCHEMA, s.to_string()));
        }
        let timeout_ms = opts.timeout_ms.filter(|t| *t > 0);
        let deadline = timeout_ms.map(|t| Instant::now() + Duration::from_millis(t));

        let mut out = TrinoResult::default();
        match self.drain(query, &extra, deadline, opts.max_rows, &mut out).await {
            Ok(()) => {}
            Err(Fail::Deadline) => {
                if let Some(id) = out.query_id.clone() {
                    self.cancel_quietly(&id).await;
                }
                return Err(DriverError::new(format!(
                    "Délai dépassé ({} ms) en attendant le coordinateur Trino.",
                    timeout_ms.unwrap_or_default()
                )));
            }
            Err(Fail::Query(message)) | Err(Fail::Plain(message)) => return Err(DriverError::new(message)),
            Err(Fail::Transport(t)) => return Err(connection_error(&t, &self.server)),
        }

        if out.columns.is_empty() && !out.data.is_empty() {
            // A statement can return rows without column metadata (rare, but the
            // chunk carrying `columns` may have been skipped): positional names.
            let width = out.data.iter().map(Vec::len).max().unwrap_or(0);
            out.columns = (0..width).map(|i| QueryColumn::new(format!("_col{i}"), "unknown")).collect();
        }
        out.rows = out
            .data
            .iter()
            .map(|row| {
                let mut record = Row::new();
                for (i, col) in out.columns.iter().enumerate() {
                    let v = row.get(i).cloned().unwrap_or(Value::Null);
                    record.insert(col.name.clone(), v);
                }
                record
            })
            .collect();
        out.row_count = out.data.len() as u64;
        Ok(out)
    }

    async fn drain(
        &self,
        query: &str,
        extra: &[(&'static str, String)],
        deadline: Option<Instant>,
        max_rows: Option<usize>,
        out: &mut TrinoResult,
    ) -> Result<(), Fail> {
        let mut current = self.request(Method::POST, "/v1/statement", Some(query), extra, deadline).await?;
        // The POST response is never yielded as a chunk: read its id so a deadline
        // hit during the first round-trip can still cancel the statement.
        if let Some(id) = truthy_str(&current, "id") {
            out.query_id = Some(id);
        }
        let mut saw_chunk = false;

        loop {
            // QueryIterator.next(): follow nextUri, skipping empty pages that
            // still have a successor; stop when there is no nextUri.
            let mut finished = false;
            loop {
                let Some(next) = truthy_str(&current, "nextUri") else {
                    finished = true;
                    break;
                };
                current = self.request(Method::GET, &next, None, &[], deadline).await?;
                if data_of(&current).is_empty() && truthy_str(&current, "nextUri").is_some() {
                    continue;
                }
                break;
            }
            if finished {
                break;
            }

            let chunk = &current;
            saw_chunk = true;
            // Trino reports SQL failures with HTTP 200 — without this the caller
            // would silently receive an empty, "successful" result set.
            if let Some(message) = chunk_error(chunk) {
                return Err(Fail::Query(message));
            }
            if let Some(id) = truthy_str(chunk, "id") {
                out.query_id = Some(id);
            }
            if let Some(state) = chunk.get("stats").and_then(|s| truthy_str(s, "state")) {
                out.state = Some(state);
            }
            if let Some(n) = chunk.get("updateCount").and_then(Value::as_f64) {
                out.update_count = Some(n);
            }
            if out.columns.is_empty() {
                if let Some(cols) = chunk.get("columns").and_then(Value::as_array).filter(|c| !c.is_empty()) {
                    out.columns = cols
                        .iter()
                        .map(|c| {
                            let text = |k: &str| match c.get(k) {
                                None | Some(Value::Null) => String::new(),
                                Some(v) => dblumi_driver::value::js_string(v),
                            };
                            QueryColumn::new(text("name"), text("type"))
                        })
                        .collect();
                }
            }
            for raw in data_of(chunk) {
                if max_rows.is_some_and(|max| out.data.len() >= max) {
                    out.truncated = true;
                    break;
                }
                out.data.push(raw.as_array().cloned().unwrap_or_default());
            }
            if out.truncated {
                break;
            }
            if deadline.is_some_and(|d| Instant::now() > d) {
                return Err(Fail::Deadline);
            }
        }

        if out.truncated {
            if let Some(id) = out.query_id.clone() {
                self.cancel_quietly(&id).await;
            }
        }
        if !saw_chunk {
            // Nothing was yielded: the POST /v1/statement payload was not a Trino
            // response at all (reverse proxy, HTML error page, wrong port...).
            if let Some(message) = chunk_error(&current) {
                return Err(Fail::Query(message));
            }
            return Err(Fail::Plain(
                "Réponse inattendue du coordinateur Trino (payload /v1/statement invalide).".into(),
            ));
        }
        Ok(())
    }

    /// `pingTrino`: liveness probe that also validates BOTH halves of the target,
    /// so a typo fails at test time and not at browse time.
    pub async fn ping(&self, target: &TrinoTarget, timeout_ms: u64) -> DriverResult<()> {
        let none = TrinoTarget::default();
        let opts = RunTrinoOptions { timeout_ms: Some(timeout_ms), max_rows: None };
        self.run("SELECT 1", Some(&none), opts).await?;
        let Some(catalog) = target.catalog.as_deref().filter(|c| !c.is_empty()) else { return Ok(()) };
        let shown = self.run(&format!("SHOW SCHEMAS FROM {}", quote_trino_ident(catalog)), Some(&none), opts).await?;
        let Some(schema) = target.schema.as_deref().filter(|s| !s.is_empty()) else { return Ok(()) };
        // Trino normalises identifiers to lower case, so compare case-insensitively.
        let wanted = schema.to_lowercase();
        if !shown.data.iter().any(|row| cell_string(row.first()).to_lowercase() == wanted) {
            return Err(DriverError::new(format!("Schéma '{schema}' introuvable dans le catalogue '{catalog}'.")));
        }
        Ok(())
    }
}

/// `String(row[0] ?? '')`.
pub fn cell_string(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(v) => dblumi_driver::value::js_string(v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(catalog: Option<&str>, schema: Option<&str>) -> TrinoTarget {
        TrinoTarget { catalog: catalog.map(Into::into), schema: schema.map(Into::into) }
    }

    #[test]
    fn parses_targets() {
        assert_eq!(parse_trino_target(None), t(None, None));
        assert_eq!(parse_trino_target(Some("   ")), t(None, None));
        assert_eq!(parse_trino_target(Some("  hive  ")), t(Some("hive"), None));
        assert_eq!(parse_trino_target(Some("hive/default")), t(Some("hive"), Some("default")));
        assert_eq!(parse_trino_target(Some("hive.default")), t(Some("hive"), Some("default")));
        assert_eq!(parse_trino_target(Some("\"hive\"/\"default\"")), t(Some("hive"), Some("default")));
        assert_eq!(parse_trino_target(Some("hive//default")), t(Some("hive"), Some("default")));
        assert_eq!(parse_trino_target(Some("/hive/")), t(Some("hive"), None));
        assert_eq!(parse_trino_target(Some("//")), t(None, None));
        assert_eq!(parse_trino_target(Some("hive/default/extra")), t(Some("hive"), Some("default")));
        assert_eq!(parse_trino_target(Some("HIVE/DEFAULT")), t(Some("hive"), Some("default")));
        assert_eq!(parse_trino_target(Some("Hive.Default")), t(Some("hive"), Some("default")));
        assert_eq!(parse_trino_target(Some("\"Hive\"/\"MySchema\"")), t(Some("Hive"), Some("MySchema")));
    }

    #[test]
    fn quotes() {
        assert_eq!(quote_trino_ident("a\"b"), "\"a\"\"b\"");
        assert_eq!(quote_trino_string("a'b"), "'a''b'");
        assert_eq!(quote_trino_table("tbl"), "\"tbl\"");
        assert_eq!(quote_trino_table("hive.sch.tbl"), "\"hive\".\"sch\".\"tbl\"");
        assert_eq!(quote_trino_table("a\"b.c"), "\"a\"\"b\".\"c\"");
    }

    #[test]
    fn builds_server_urls() {
        assert_eq!(server_url(Some("coord"), None, false), "http://coord:8080");
        assert_eq!(server_url(Some("coord"), Some(8443), true), "https://coord:8443");
        assert_eq!(server_url(Some("https://coord/"), None, false), "http://coord:8080");
        assert_eq!(server_url(Some("::1"), None, false), "http://[::1]:8080");
        assert_eq!(server_url(Some("  "), Some(0), false), "http://localhost:8080");
    }

    #[test]
    fn client_headers() {
        let opts = TrinoClientOptions {
            host: Some("coord".into()),
            username: Some("   ".into()),
            password: Some(String::new()),
            database: Some("hive/default".into()),
            ..Default::default()
        };
        let c = TrinoClient::new(&opts).unwrap();
        let h = c.instance_headers();
        assert_eq!(h.get(H_USER).map(String::as_str), Some("dblumi"));
        assert_eq!(h.get(H_SOURCE).map(String::as_str), Some("dblumi"));
        assert_eq!(h.get(H_CATALOG).map(String::as_str), Some("hive"));
        assert_eq!(h.get(H_SCHEMA).map(String::as_str), Some("default"));
        assert!(c.password.is_none());
        let c = TrinoClient::new(&TrinoClientOptions { password: Some("pwd".into()), ..opts }).unwrap();
        assert_eq!(c.password.as_deref(), Some("pwd"));
    }

    #[test]
    fn maps_connection_errors() {
        let at = "http://trino:8080";
        assert!(connection_error(&Transport::Status(401), at).message.contains("Authentification refusée"));
        assert!(connection_error(&Transport::Status(403), at).message.contains("Accès refusé"));
        assert!(connection_error(&Transport::Status(502), at).message.contains("HTTP 502"));
        assert!(connection_error(&Transport::Refused, at).message.contains("Connexion refusée"));
        assert!(connection_error(&Transport::NotFound, at).message.contains("Hôte introuvable"));
    }
}
