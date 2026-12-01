//! The Snowflake REST protocol as snowflake-sdk 3.3.0 speaks it: login,
//! query with in-progress polling, session renewal, result chunks, logout.
//! Results are requested in the JSON format (no Arrow decoding).

use std::collections::HashMap;
use std::io::Read;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use dblumi_driver::value::js_string;
use dblumi_driver::{DriverError, DriverResult};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::auth::KeyPairAuth;
use crate::convert::{Context, RowType};
use crate::options::{Auth, SessionConfig};

/// Statement still running: fetch `getResultUrl` again.
const QUERY_IN_PROGRESS: [&str; 2] = ["333333", "333334"];
const SESSION_EXPIRED: &str = "390112";
const CLIENT_APP_ID: &str = "JavaScript";
const CLIENT_APP_VERSION: &str = "3.3.0";
/// Snowflake answers an in-progress query after ~45 s: no single request lasts longer.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(300);
const CHUNK_ATTEMPTS: u32 = 3;

pub fn http_client() -> DriverResult<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .connect_timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| DriverError::new(format!("Snowflake HTTP client: {e}")))
}

/// `{ data, code, message, success }` of every Snowflake endpoint.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Envelope {
    data: Value,
    code: Value,
    message: Value,
    success: bool,
}

impl Envelope {
    fn code(&self) -> Option<String> {
        (!self.code.is_null()).then(|| js_string(&self.code))
    }

    fn error(&self) -> DriverError {
        let message = match &self.message {
            Value::Null => "Snowflake request failed.".to_string(),
            m => js_string(m),
        };
        let err = DriverError::new(message);
        match self.code() {
            Some(c) => err.with_code(c),
            None => err,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct ChunkInfo {
    pub url: String,
    #[serde(rename = "rowCount")]
    pub row_count: u64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Parameter {
    name: String,
    value: Value,
}

/// `data` of a query response.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct QueryData {
    pub rowtype: Vec<RowType>,
    rowset: Vec<Vec<Value>>,
    rowset_base64: Option<String>,
    pub returned: Option<u64>,
    pub statement_type_id: Option<i64>,
    version: Value,
    parameters: Vec<Parameter>,
    chunks: Vec<ChunkInfo>,
    chunk_headers: Option<HashMap<String, String>>,
    qrmk: Option<String>,
    query_result_format: Option<String>,
}

pub type RawRow = Vec<Option<String>>;

fn raw_row(cells: &[Value]) -> RawRow {
    cells
        .iter()
        .map(|c| match c {
            Value::Null => None,
            Value::String(s) => Some(s.clone()),
            other => Some(js_string(other)),
        })
        .collect()
}

impl QueryData {
    pub fn context(&self) -> Context {
        Context {
            parameters: self.parameters.iter().map(|p| (p.name.clone(), p.value.clone())).collect(),
            version: match &self.version {
                Value::Null => "undefined".into(),
                v => js_string(v),
            },
        }
    }

    /// `getNumRows()`: the rows of the whole result.
    pub fn total(&self) -> u64 {
        self.returned
            .unwrap_or_else(|| self.rowset.len() as u64 + self.chunks.iter().map(|c| c.row_count).sum::<u64>())
    }

    /// `getNumUpdatedRows()` for DML (insert, update, delete, merge, multi-table
    /// insert): the sum of every cell of the result.
    pub fn updated_rows(&self) -> Option<u64> {
        let id = self.statement_type_id?;
        if ![0x3100, 0x3200, 0x3300, 0x3400, 0x3500].contains(&id) {
            return None;
        }
        let sum: f64 = self.rowset.iter().flatten().map(|c| js_string(c).trim().parse::<f64>().unwrap_or(0.0)).sum();
        Some(sum.max(0.0) as u64)
    }

    fn chunk_headers(&self) -> HeaderMap {
        let mut headers = HeaderMap::new();
        let pairs: Vec<(String, String)> = match (&self.chunk_headers, &self.qrmk) {
            (Some(h), _) => h.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            (None, Some(qrmk)) => vec![
                ("x-amz-server-side-encryption-customer-algorithm".into(), "AES256".into()),
                ("x-amz-server-side-encryption-customer-key".into(), qrmk.clone()),
            ],
            (None, None) => vec![],
        };
        for (k, v) in pairs {
            if let (Ok(k), Ok(v)) = (HeaderName::from_bytes(k.as_bytes()), HeaderValue::from_str(&v)) {
                headers.insert(k, v);
            }
        }
        headers
    }
}

fn network_error(e: reqwest::Error) -> DriverError {
    let e = e.without_url();
    let mut msg = e.to_string();
    let mut source = std::error::Error::source(&e);
    while let Some(s) = source {
        msg = format!("{msg}: {s}");
        source = s.source();
    }
    DriverError::new(msg).with_code("401001")
}

struct Tokens {
    session: String,
    master: String,
}

/// One logged-in Snowflake session.
pub struct Session {
    http: reqwest::Client,
    base_url: String,
    tokens: Mutex<Tokens>,
    sequence: AtomicU64,
}

fn token_header(token: &str) -> DriverResult<HeaderValue> {
    HeaderValue::from_str(&format!("Snowflake Token=\"{token}\""))
        .map_err(|_| DriverError::new("Invalid Snowflake session token"))
}

fn request_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

async fn read_envelope(resp: reqwest::Response) -> DriverResult<Envelope> {
    let status = resp.status();
    if !status.is_success() {
        return Err(DriverError::new("Request to Snowflake failed.")
            .with_code("401002")
            .with_detail(format!("HTTP {status}")));
    }
    let bytes = resp.bytes().await.map_err(network_error)?;
    serde_json::from_slice::<Envelope>(&maybe_gunzip(&bytes)?)
        .map_err(|e| DriverError::new(format!("Invalid response from Snowflake: {e}")).with_code("401002"))
}

fn maybe_gunzip(bytes: &[u8]) -> DriverResult<Vec<u8>> {
    if bytes.starts_with(&[0x1f, 0x8b]) {
        let mut out = Vec::new();
        flate2::read::MultiGzDecoder::new(bytes)
            .read_to_end(&mut out)
            .map_err(|e| DriverError::new(format!("Invalid gzip data from Snowflake: {e}")))?;
        Ok(out)
    } else {
        Ok(bytes.to_vec())
    }
}

impl Session {
    /// `POST /session/v1/login-request` (`connection.connectAsync()`).
    pub async fn login(http: reqwest::Client, cfg: &SessionConfig) -> DriverResult<Session> {
        let mut data = json!({
            "ACCOUNT_NAME": cfg.account,
            "LOGIN_NAME": cfg.username,
            "CLIENT_APP_ID": CLIENT_APP_ID,
            "CLIENT_APP_VERSION": CLIENT_APP_VERSION,
            "CLIENT_ENVIRONMENT": { "APPLICATION": cfg.application },
            "SESSION_PARAMETERS": { "CLIENT_SESSION_KEEP_ALIVE": true, "QUERY_RESULT_FORMAT": "JSON" },
        });
        match &cfg.auth {
            Auth::Password(p) => data["PASSWORD"] = json!(p),
            Auth::KeyPair(pem) => {
                let jwt = KeyPairAuth::from_pem(pem)?.jwt(&cfg.account, &cfg.username, now_ms())?;
                data["AUTHENTICATOR"] = json!("SNOWFLAKE_JWT");
                data["TOKEN"] = json!(jwt);
            }
        }
        let mut query = vec![("requestId", request_id())];
        for (k, v) in [
            ("warehouse", &cfg.warehouse),
            ("databaseName", &cfg.database),
            ("schemaName", &cfg.schema),
            ("roleName", &cfg.role),
        ] {
            if let Some(v) = v {
                query.push((k, v.clone()));
            }
        }
        let resp = http
            .post(format!("{}/session/v1/login-request", cfg.base_url))
            .query(&query)
            .header(ACCEPT, "application/json")
            .header(CONTENT_TYPE, "application/json")
            .json(&json!({ "data": data }))
            .send()
            .await
            .map_err(network_error)?;
        let env = read_envelope(resp).await?;
        if !env.success {
            return Err(env.error());
        }
        let token = env.data.get("token").and_then(Value::as_str).unwrap_or_default().to_string();
        let master = env.data.get("masterToken").and_then(Value::as_str).unwrap_or_default().to_string();
        Ok(Session {
            http,
            base_url: cfg.base_url.clone(),
            tokens: Mutex::new(Tokens { session: token, master }),
            sequence: AtomicU64::new(0),
        })
    }

    fn session_token(&self) -> String {
        self.tokens.lock().map(|t| t.session.clone()).unwrap_or_default()
    }

    fn headers(&self, token: &str) -> DriverResult<HeaderMap> {
        let mut h = HeaderMap::new();
        h.insert(AUTHORIZATION, token_header(token)?);
        h.insert(ACCEPT, HeaderValue::from_static("application/snowflake"));
        h.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        Ok(h)
    }

    /// `POST /session/token-request` with the master token.
    async fn renew(&self) -> DriverResult<()> {
        let (old, master) = {
            let t = self.tokens.lock().map_err(|_| DriverError::new("Snowflake session poisoned"))?;
            (t.session.clone(), t.master.clone())
        };
        let resp = self
            .http
            .post(format!("{}/session/token-request", self.base_url))
            .query(&[("requestId", request_id())])
            .headers(self.headers(&master)?)
            .json(&json!({ "requestType": "RENEW", "oldSessionToken": old }))
            .send()
            .await
            .map_err(network_error)?;
        let env = read_envelope(resp).await?;
        if !env.success {
            return Err(env.error());
        }
        let session = env.data.get("sessionToken").and_then(Value::as_str).unwrap_or_default().to_string();
        let master = env.data.get("masterToken").and_then(Value::as_str).map(str::to_string);
        if let Ok(mut t) = self.tokens.lock() {
            t.session = session;
            if let Some(m) = master {
                t.master = m;
            }
        }
        Ok(())
    }

    /// One authenticated request, renewing an expired session token once.
    async fn send(&self, post: Option<&Value>, url: &str) -> DriverResult<Envelope> {
        let mut renewed = false;
        loop {
            let headers = self.headers(&self.session_token())?;
            let req = match post {
                Some(body) => self.http.post(url).json(body),
                None => self.http.get(url),
            };
            let env = read_envelope(req.headers(headers).send().await.map_err(network_error)?).await?;
            if !renewed && !env.success && env.code().as_deref() == Some(SESSION_EXPIRED) {
                self.renew().await?;
                renewed = true;
                continue;
            }
            return Ok(env);
        }
    }

    /// `POST /queries/v1/query-request`, then `getResultUrl` while the statement runs.
    pub async fn query(&self, sql: &str) -> DriverResult<QueryData> {
        let body = json!({
            "disableOfflineChunks": false,
            "sqlText": sql,
            "parameters": { "QUERY_RESULT_FORMAT": "JSON" },
            "asyncExec": false,
            "sequenceId": self.sequence.fetch_add(1, Ordering::SeqCst) + 1,
            "querySubmissionTime": now_ms(),
        });
        let url = format!("{}/queries/v1/query-request?requestId={}", self.base_url, request_id());
        let mut env = self.send(Some(&body), &url).await?;
        while env.success && env.code().is_some_and(|c| QUERY_IN_PROGRESS.contains(&c.as_str())) {
            let Some(path) = env.data.get("getResultUrl").and_then(Value::as_str).map(str::to_string) else {
                break;
            };
            env = self.send(None, &format!("{}{path}", self.base_url)).await?;
        }
        if !env.success {
            return Err(env.error());
        }
        let data: QueryData = serde_json::from_value(env.data)
            .map_err(|e| DriverError::new(format!("Invalid query response from Snowflake: {e}")))?;
        if data.rowset_base64.as_ref().is_some_and(|s| !s.is_empty())
            || data.query_result_format.as_deref().is_some_and(|f| f.eq_ignore_ascii_case("arrow"))
        {
            return Err(DriverError::new("Snowflake returned an Arrow result; only the JSON result format is supported."));
        }
        Ok(data)
    }

    /// Raw rows `start..end` of a result: the inline rowset, then the chunks
    /// that overlap the range (`statement.streamRows({ start, end })`).
    pub async fn rows(&self, data: &QueryData, start: u64, end: u64) -> DriverResult<Vec<RawRow>> {
        let mut out = Vec::new();
        let mut first = 0u64;
        let inline = data.rowset.len() as u64;
        if inline > 0 && start < inline && end > 0 {
            let to = end.min(inline);
            out.extend(data.rowset[start as usize..to as usize].iter().map(|r| raw_row(r)));
        }
        first += inline;
        let headers = data.chunk_headers();
        for chunk in &data.chunks {
            let last = first + chunk.row_count;
            if end > first && start < last {
                let rows = self.chunk(&chunk.url, &headers).await?;
                let from = start.saturating_sub(first) as usize;
                let to = ((end.min(last) - first) as usize).min(rows.len());
                out.extend(rows.get(from..to).unwrap_or_default().iter().map(|r| raw_row(r)));
            }
            first = last;
            if first >= end {
                break;
            }
        }
        Ok(out)
    }

    async fn chunk(&self, url: &str, headers: &HeaderMap) -> DriverResult<Vec<Vec<Value>>> {
        let mut attempt = 0;
        loop {
            attempt += 1;
            match self.try_chunk(url, headers).await {
                Err(e) if attempt < CHUNK_ATTEMPTS && e.code.as_deref() != Some("402003") => {
                    tokio::time::sleep(Duration::from_millis(200 * u64::from(attempt))).await;
                    log::debug!("Snowflake chunk download retry {attempt}: {}", e.message);
                }
                other => return other,
            }
        }
    }

    async fn try_chunk(&self, url: &str, headers: &HeaderMap) -> DriverResult<Vec<Vec<Value>>> {
        let resp = self.http.get(url).headers(headers.clone()).send().await.map_err(network_error)?;
        let xml = resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.contains("application/xml"));
        if !resp.status().is_success() || xml {
            return Err(DriverError::new("Request to S3/Blob failed.")
                .with_code("402002")
                .with_detail(format!("HTTP {}", resp.status())));
        }
        let bytes = resp.bytes().await.map_err(network_error)?;
        let body = maybe_gunzip(&bytes)?;
        let mut text = Vec::with_capacity(body.len() + 2);
        text.push(b'[');
        text.extend_from_slice(&body);
        text.push(b']');
        serde_json::from_slice(&text)
            .map_err(|e| DriverError::new(format!("Invalid result chunk from Snowflake: {e}")).with_code("402003"))
    }

    /// `connection.destroy()`: `POST /session?delete=true`. Errors are ignored.
    pub async fn close(&self) {
        let Ok(headers) = self.headers(&self.session_token()) else { return };
        let url = format!("{}/session", self.base_url);
        let res = self
            .http
            .post(url)
            .query(&[("delete", "true".to_string()), ("requestId", request_id())])
            .headers(headers)
            .send()
            .await;
        if let Err(e) = res {
            log::debug!("Snowflake logout failed: {}", e.without_url());
        }
    }
}
