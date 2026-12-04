//! The AI providers, spoken over HTTP like the official SDKs the Node API
//! uses (`@anthropic-ai/sdk`, `openai`): same endpoints, bodies, retries and
//! error messages. `lib/ai-fetch.ts`: `AI_PROVIDER_SSL_VERIFY=false` skips the
//! TLS certificate checks of these calls only.

use std::{
    sync::{LazyLock, OnceLock},
    time::Duration,
};

use dblumi_base::{ai::AiSettings, config::AiProviderName};
use dblumi_engine::catalog::js_trim;
use dblumi_engine::dblumi_driver::value::js_truthy;
use futures_util::StreamExt;
use regex::Regex;
use reqwest::{header::HeaderMap, Client, Response};
use serde_json::{json, Value};

/// A JS `Error`: only its message matters to the callers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiError(pub String);

impl std::fmt::Display for AiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for AiError {}

type AiResult<T> = Result<T, AiError>;

const MAX_RETRIES: u32 = 2;
/// The SDKs' default timeout (10 minutes), until the response headers.
const TIMEOUT: Duration = Duration::from_secs(600);
const ANTHROPIC_BASE_URL: &str = "https://api.anthropic.com";
const OPENAI_BASE_URL: &str = "https://api.openai.com/v1";

/// `aiFetch()`: one shared client per TLS mode. Like Node's `fetch`, the
/// environment proxies are not used.
fn client(ssl_verify: bool) -> AiResult<Client> {
    static SECURE: OnceLock<Client> = OnceLock::new();
    static INSECURE: OnceLock<Client> = OnceLock::new();
    let cell = if ssl_verify { &SECURE } else { &INSECURE };
    if let Some(c) = cell.get() {
        return Ok(c.clone());
    }
    let built = Client::builder()
        .no_proxy()
        .danger_accept_invalid_certs(!ssl_verify)
        .build()
        .map_err(|e| AiError(e.to_string()))?;
    Ok(cell.get_or_init(|| built).clone())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Family {
    Anthropic,
    OpenAi,
}

/// One provider call target: the Anthropic Messages API, or OpenAI's chat
/// completions (openai, mistral and openai-compatible).
pub struct Provider {
    family: Family,
    base_url: String,
    api_key: String,
    model: String,
    ssl_verify: bool,
}

impl Provider {
    /// `api_key`: the key to send (the user's own Anthropic key may replace the instance's).
    pub fn new(settings: &AiSettings, api_key: String) -> Self {
        let family = if settings.provider == AiProviderName::Anthropic { Family::Anthropic } else { Family::OpenAi };
        let default = if family == Family::Anthropic { ANTHROPIC_BASE_URL } else { OPENAI_BASE_URL };
        Self {
            family,
            base_url: settings.base_url.clone().filter(|u| !u.is_empty()).unwrap_or_else(|| default.to_string()),
            api_key,
            model: settings.model.clone(),
            ssl_verify: settings.ssl_verify,
        }
    }

    pub fn is_anthropic(&self) -> bool {
        self.family == Family::Anthropic
    }

    fn url(&self) -> String {
        let path = if self.is_anthropic() { "/v1/messages" } else { "/chat/completions" };
        if self.base_url.ends_with('/') {
            format!("{}{}", self.base_url, &path[1..])
        } else {
            format!("{}{}", self.base_url, path)
        }
    }

    fn headers(&self, streaming: bool) -> HeaderMap {
        let mut h = HeaderMap::new();
        let mut put = |k: &'static str, v: &str| {
            if let Ok(v) = v.parse() {
                h.insert(k, v);
            }
        };
        put("accept", "application/json");
        put("content-type", "application/json");
        put("x-stainless-timeout", "600");
        if self.is_anthropic() {
            put("anthropic-version", "2023-06-01");
            put("x-api-key", &self.api_key);
            if streaming {
                put("x-stainless-helper-method", "stream");
            }
        } else {
            put("authorization", &format!("Bearer {}", self.api_key));
        }
        h
    }

    /// The request body, with the parameters of copilot.service.ts.
    /// `messages`: `{ role, content }`, the content a text or Anthropic's blocks (`text`, `image`).
    fn body(&self, system: &str, messages: &[Value], max_tokens: u32, stream: bool) -> Value {
        let msgs: Vec<Value> =
            if self.is_anthropic() { messages.to_vec() } else { messages.iter().map(to_openai_message).collect() };
        if self.is_anthropic() {
            let mut b = json!({ "model": self.model, "max_tokens": max_tokens, "system": system, "messages": msgs });
            if stream {
                b["stream"] = json!(true);
            }
            b
        } else {
            let mut all = vec![json!({ "role": "system", "content": system })];
            all.extend(msgs);
            if stream {
                json!({ "model": self.model, "max_tokens": max_tokens, "stream": true, "messages": all })
            } else {
                json!({ "model": self.model, "max_tokens": max_tokens, "messages": all })
            }
        }
    }

    /// POST with the SDKs' retry policy: 2 retries on connection errors,
    /// timeouts, 408/409/429/5xx (or as `x-should-retry` says).
    async fn post(&self, body: &Value, streaming: bool) -> AiResult<Response> {
        let client = client(self.ssl_verify)?;
        let url = self.url();
        let mut retry_count = 0;
        loop {
            let remaining = MAX_RETRIES - retry_count;
            let request = client
                .post(&url)
                .headers(self.headers(streaming))
                .header("x-stainless-retry-count", retry_count.to_string())
                .body(body.to_string());
            let sent = tokio::time::timeout(TIMEOUT, request.send()).await;
            let response = match sent {
                Err(_) | Ok(Err(_)) => {
                    let timed_out = match &sent {
                        Err(_) => true,
                        Ok(Err(e)) => e.is_timeout(),
                        Ok(Ok(_)) => false,
                    };
                    if remaining > 0 {
                        tokio::time::sleep(default_retry_delay(retry_count)).await;
                        retry_count += 1;
                        continue;
                    }
                    return Err(AiError(if timed_out { "Request timed out." } else { "Connection error." }.into()));
                }
                Ok(Ok(r)) => r,
            };
            let status = response.status();
            if status.is_success() {
                return Ok(response);
            }
            if remaining > 0 && should_retry(&response) {
                let delay = retry_delay(response.headers()).unwrap_or_else(|| default_retry_delay(retry_count));
                drop(response);
                tokio::time::sleep(delay).await;
                retry_count += 1;
                continue;
            }
            let text = response.text().await.unwrap_or_else(|e| e.to_string());
            let parsed = serde_json::from_str::<Value>(&text).ok();
            let err_message = match &parsed {
                Some(v) if js_truthy(v) => None,
                _ => Some(text.as_str()),
            };
            // Anthropic's SDK reports the whole body, OpenAI's its `error` member.
            let error = match self.family {
                Family::Anthropic => parsed.clone(),
                Family::OpenAi => parsed.as_ref().and_then(|v| v.get("error")).cloned(),
            };
            return Err(AiError(make_message(Some(status.as_u16()), error.as_ref(), err_message)));
        }
    }

    /// Streams a chat answer; `on_text` receives each text delta.
    pub async fn stream(
        &self,
        system: &str,
        messages: &[Value],
        on_text: &mut (dyn FnMut(String) + Send),
    ) -> AiResult<()> {
        let body = self.body(system, messages, 4096, true);
        let response = self.post(&body, true).await?;
        match self.family {
            Family::Anthropic => read_anthropic_stream(response, on_text).await,
            Family::OpenAi => read_openai_stream(response, on_text).await,
        }
    }

    /// A non-streamed answer (`max_tokens: 2048`): its text, `'[]'` when empty.
    pub async fn complete(&self, system: &str, messages: &[(String, String)]) -> AiResult<String> {
        self.complete_with_max_tokens(system, messages, 2048).await
    }

    /// [`Provider::complete`] with a larger answer allowed (generated data).
    pub async fn complete_with_max_tokens(
        &self,
        system: &str,
        messages: &[(String, String)],
        max_tokens: u32,
    ) -> AiResult<String> {
        let messages: Vec<Value> =
            messages.iter().map(|(role, content)| json!({ "role": role, "content": content })).collect();
        let body = self.body(system, &messages, max_tokens, false);
        let response = self.post(&body, false).await?;
        let res = read_json_response(response).await?;
        let res = Some(&res);
        let text = if self.is_anthropic() {
            // `res.content[0]?.type === 'text' ? res.content[0].text : '[]'`
            let first = prop(prop(res, "content")?, "0")?;
            if opt_prop(first, "type").and_then(Value::as_str) == Some("text") {
                prop(first, "text")?.cloned()
            } else {
                Some(Value::String("[]".into()))
            }
        } else {
            // `res.choices[0]?.message?.content ?? '[]'`
            let first = prop(prop(res, "choices")?, "0")?;
            match opt_prop(opt_prop(first, "message"), "content") {
                None | Some(Value::Null) => Some(Value::String("[]".into())),
                Some(v) => Some(v.clone()),
            }
        };
        match text {
            Some(Value::String(s)) => Ok(s),
            None => Err(type_error("undefined", "replace")),
            Some(Value::Null) => Err(type_error("null", "replace")),
            Some(_) => Err(AiError("responseText.replace is not a function".into())),
        }
    }
}

/// A message of Anthropic's shape, as chat completions take it: its texts joined, or
/// text and `image_url` parts when it holds an image.
fn to_openai_message(m: &Value) -> Value {
    let Some(Value::Array(blocks)) = m.get("content") else { return m.clone() };
    let mut parts = Vec::new();
    for b in blocks {
        match b.get("type").and_then(Value::as_str) {
            Some("text") => parts.push(json!({ "type": "text", "text": b.get("text") })),
            Some("image") => {
                let media = b.pointer("/source/media_type").and_then(Value::as_str).unwrap_or("image/png");
                let data = b.pointer("/source/data").and_then(Value::as_str).unwrap_or("");
                parts.push(json!({ "type": "image_url", "image_url": { "url": format!("data:{media};base64,{data}") } }));
            }
            _ => {}
        }
    }
    let content = if parts.iter().any(|p| p["type"] == "image_url") {
        Value::Array(parts)
    } else {
        Value::String(parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n\n"))
    };
    json!({ "role": m.get("role"), "content": content })
}

fn should_retry(response: &Response) -> bool {
    match response.headers().get("x-should-retry").and_then(|v| v.to_str().ok()) {
        Some("true") => return true,
        Some("false") => return false,
        _ => {}
    }
    let s = response.status().as_u16();
    s == 408 || s == 409 || s == 429 || s >= 500
}

/// `retry-after-ms`, then `retry-after` (seconds or an HTTP date).
fn retry_delay(headers: &HeaderMap) -> Option<Duration> {
    let get = |k: &str| headers.get(k).and_then(|v| v.to_str().ok()).filter(|v| !v.is_empty());
    let mut millis = get("retry-after-ms").and_then(js_parse_float);
    if millis.is_none_or(|m| m == 0.0) {
        if let Some(h) = get("retry-after") {
            millis = Some(match js_parse_float(h) {
                Some(secs) => secs * 1000.0,
                None => chrono::DateTime::parse_from_rfc2822(h)
                    .map(|d| (d.timestamp_millis() - chrono::Utc::now().timestamp_millis()) as f64)
                    .unwrap_or(0.0),
            });
        }
    }
    millis.map(timer)
}

fn default_retry_delay(retry_count: u32) -> Duration {
    let secs = (0.5 * 2f64.powi(retry_count as i32)).min(8.0);
    let jitter = 1.0 - rand::random::<f64>() * 0.25;
    Duration::from_secs_f64(secs * jitter)
}

/// JS `parseFloat`: the longest numeric prefix, `None` for NaN.
fn js_parse_float(s: &str) -> Option<f64> {
    static NUM: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[+-]?(Infinity|[0-9]+\.?[0-9]*([eE][+-]?[0-9]+)?|\.[0-9]+([eE][+-]?[0-9]+)?)").unwrap());
    let m = NUM.find(js_trim(s))?.as_str();
    match m.trim_start_matches(['+', '-']) {
        "Infinity" => Some(if m.starts_with('-') { f64::NEG_INFINITY } else { f64::INFINITY }),
        _ => m.parse().ok(),
    }
}

/// Node's `setTimeout(ms)`: out-of-range delays become 1 ms.
fn timer(ms: f64) -> Duration {
    if !(1.0..=2_147_483_647.0).contains(&ms) {
        return Duration::from_millis(if ms.is_nan() || ms < 1.0 { 0 } else { 1 });
    }
    Duration::from_secs_f64(ms / 1000.0)
}

/// `APIError.makeMessage` of both SDKs.
fn make_message(status: Option<u16>, error: Option<&Value>, message: Option<&str>) -> String {
    let error = error.filter(|e| js_truthy(e));
    let msg: Option<String> = match error {
        Some(e) => match e.get("message").filter(|m| js_truthy(m)) {
            Some(Value::String(s)) => Some(s.clone()),
            Some(m) => Some(m.to_string()),
            None => Some(e.to_string()),
        },
        None => message.map(str::to_string),
    }
    .filter(|m| !m.is_empty());
    match (status, msg) {
        (Some(s), Some(m)) => format!("{s} {m}"),
        (Some(s), None) => format!("{s} status code (no body)"),
        (None, Some(m)) => m,
        (None, None) => "(no status code or body)".into(),
    }
}

fn type_error(of: &str, key: &str) -> AiError {
    AiError(format!("Cannot read properties of {of} (reading '{key}')"))
}

/// `value[key]`: a TypeError on `undefined`/`null`.
fn prop<'a>(v: Option<&'a Value>, key: &str) -> AiResult<Option<&'a Value>> {
    match v {
        None => Err(type_error("undefined", key)),
        Some(Value::Null) => Err(type_error("null", key)),
        Some(Value::Object(m)) => Ok(m.get(key)),
        Some(Value::Array(a)) => Ok(key.parse::<usize>().ok().and_then(|i| a.get(i))),
        Some(_) => Ok(None),
    }
}

/// `value?.[key]`.
fn opt_prop<'a>(v: Option<&'a Value>, key: &str) -> Option<&'a Value> {
    match v {
        None | Some(Value::Null) => None,
        _ => prop(v, key).ok().flatten(),
    }
}

/// `JSON.parse`, with V8's messages for the common failures.
pub fn json_parse(text: &str) -> AiResult<Value> {
    serde_json::from_str(text).map_err(|e| {
        if e.is_eof() {
            return AiError("Unexpected end of JSON input".into());
        }
        // The character serde stopped at (line and column are 1-based).
        let at = text
            .split('\n')
            .nth(e.line().saturating_sub(1))
            .and_then(|l| l.chars().nth(e.column().saturating_sub(1)))
            .unwrap_or(' ');
        let snippet: String = text.chars().take(32).collect();
        let snippet = if text.chars().count() > 32 { format!("{snippet}...") } else { snippet };
        AiError(format!("Unexpected token '{at}', \"{snippet}\" is not valid JSON"))
    })
}

async fn read_json_response(response: Response) -> AiResult<Value> {
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let text = response.text().await.map_err(|_| AiError("terminated".into()))?;
    let mime = content_type.split(';').next().unwrap_or("").trim();
    if mime == "application/json" || content_type.contains("+json") {
        json_parse(&text)
    } else {
        Ok(Value::String(text))
    }
}

// ── Server-Sent Events, decoded like the SDKs' `SSEDecoder` ──

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseMessage {
    pub event: Option<String>,
    pub data: String,
}

#[derive(Default)]
pub struct SseDecoder {
    line: Vec<u8>,
    skip_lf: bool,
    event: Option<String>,
    data: Vec<String>,
}

impl SseDecoder {
    /// Feeds bytes; the complete messages they end.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<SseMessage> {
        let mut out = Vec::new();
        for &b in bytes {
            if self.skip_lf {
                self.skip_lf = false;
                if b == b'\n' {
                    continue;
                }
            }
            match b {
                b'\n' | b'\r' => {
                    self.skip_lf = b == b'\r';
                    let line = String::from_utf8_lossy(&std::mem::take(&mut self.line)).into_owned();
                    if let Some(m) = self.decode(&line) {
                        out.push(m);
                    }
                }
                _ => self.line.push(b),
            }
        }
        out
    }

    fn decode(&mut self, line: &str) -> Option<SseMessage> {
        if line.is_empty() {
            if self.event.as_deref().unwrap_or("").is_empty() && self.data.is_empty() {
                return None;
            }
            let m = SseMessage { event: self.event.take(), data: std::mem::take(&mut self.data).join("\n") };
            return Some(m);
        }
        if line.starts_with(':') {
            return None;
        }
        let (field, value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        match field {
            "event" => self.event = Some(value.to_string()),
            "data" => self.data.push(value.to_string()),
            _ => {}
        }
        None
    }
}

/// Every SSE message of a response body, in order.
async fn for_each_sse(response: Response, mut f: impl FnMut(SseMessage) -> AiResult<bool>) -> AiResult<()> {
    let mut decoder = SseDecoder::default();
    let mut body = response.bytes_stream();
    while let Some(chunk) = body.next().await {
        // undici's message when the connection drops mid-body.
        let chunk = chunk.map_err(|_| AiError("terminated".into()))?;
        for m in decoder.push(&chunk) {
            if !f(m)? {
                return Ok(());
            }
        }
    }
    Ok(())
}

/// `client.messages.stream(...)` iterated for `text_delta`s, with the event
/// order checks of the SDK's `MessageStream`.
async fn read_anthropic_stream(response: Response, on_text: &mut (dyn FnMut(String) + Send)) -> AiResult<()> {
    const KNOWN: [&str; 7] = [
        "completion",
        "message_start",
        "message_delta",
        "message_stop",
        "content_block_start",
        "content_block_delta",
        "content_block_stop",
    ];
    let mut started = false;
    for_each_sse(response, |sse| {
        let event = sse.event.as_deref().unwrap_or("");
        if event == "error" {
            let error = match serde_json::from_str::<Value>(&sse.data) {
                Ok(v) if !v.is_null() => v,
                _ => Value::String(sse.data.clone()),
            };
            return Err(AiError(make_message(None, Some(&error), None)));
        }
        if !KNOWN.contains(&event) {
            return Ok(true);
        }
        let data = json_parse(&sse.data)?;
        let kind = data.get("type").and_then(Value::as_str).unwrap_or("undefined").to_string();
        if !started {
            if kind != "message_start" {
                return Err(AiError(format!("Unexpected event order, got {kind} before \"message_start\"")));
            }
            started = true;
            return Ok(true);
        }
        if kind == "message_start" {
            return Err(AiError("Unexpected event order, got message_start before receiving \"message_stop\"".into()));
        }
        if kind == "content_block_delta" && data["delta"]["type"] == "text_delta" {
            if let Some(text) = data["delta"]["text"].as_str() {
                on_text(text.to_string());
            }
        }
        Ok(true)
    })
    .await?;
    if !started {
        return Err(AiError("request ended without sending any chunks".into()));
    }
    Ok(())
}

/// `client.chat.completions.create({ stream: true })` iterated for
/// `choices[0].delta.content`.
async fn read_openai_stream(response: Response, on_text: &mut (dyn FnMut(String) + Send)) -> AiResult<()> {
    let mut done = false;
    for_each_sse(response, |sse| {
        if done {
            return Ok(true);
        }
        if sse.data.starts_with("[DONE]") {
            done = true;
            return Ok(true);
        }
        let data = json_parse(&sse.data)?;
        let thread = sse.event.as_deref().is_some_and(|e| e.starts_with("thread."));
        let chunk = if !thread {
            if js_truthy(&data) {
                if let Some(error) = data.get("error").filter(|e| js_truthy(e)) {
                    return Err(AiError(make_message(None, Some(error), None)));
                }
            }
            data
        } else {
            if sse.event.as_deref() == Some("error") {
                let message = data.get("message").and_then(Value::as_str);
                return Err(AiError(make_message(None, data.get("error"), message)));
            }
            json!({ "event": sse.event, "data": data })
        };
        // `chunk.choices[0]?.delta?.content ?? ''`
        let first = prop(prop(Some(&chunk), "choices")?, "0")?;
        if let Some(Value::String(text)) = opt_prop(opt_prop(first, "delta"), "content") {
            if !text.is_empty() {
                on_text(text.clone());
            }
        }
        Ok(true)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sse_decoder_handles_split_lines_and_crlf() {
        let mut d = SseDecoder::default();
        assert!(d.push(b"event: ping\r\ndata: {\"a\"").is_empty());
        let out = d.push(b":1}\r\n\r\n: comment\n\ndata: x\ndata:y\n\n");
        assert_eq!(
            out,
            vec![
                SseMessage { event: Some("ping".into()), data: "{\"a\":1}".into() },
                SseMessage { event: None, data: "x\ny".into() },
            ]
        );
    }

    #[test]
    fn error_messages_match_the_sdks() {
        let body = json!({ "type": "error", "error": { "type": "authentication_error", "message": "invalid x-api-key" } });
        assert_eq!(
            make_message(Some(401), Some(&body), None),
            r#"401 {"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#
        );
        assert_eq!(make_message(Some(400), Some(&json!({ "message": "bad" })), None), "400 bad");
        assert_eq!(make_message(Some(502), None, Some("")), "502 status code (no body)");
        assert_eq!(make_message(Some(502), None, Some("Bad gateway")), "502 Bad gateway");
        assert_eq!(make_message(None, Some(&json!("oops")), None), "\"oops\"");
    }

    #[test]
    fn retry_delays() {
        let mut h = HeaderMap::new();
        h.insert("retry-after-ms", "250".parse().unwrap());
        assert_eq!(retry_delay(&h), Some(Duration::from_millis(250)));
        let mut h = HeaderMap::new();
        h.insert("retry-after", "2".parse().unwrap());
        assert_eq!(retry_delay(&h), Some(Duration::from_secs(2)));
        assert_eq!(retry_delay(&HeaderMap::new()), None);
        assert_eq!(js_parse_float("1.5s"), Some(1.5));
        assert_eq!(js_parse_float("abc"), None);
        let d = default_retry_delay(1);
        assert!(d <= Duration::from_secs(1) && d >= Duration::from_millis(750));
    }

    #[test]
    fn urls_follow_the_sdks() {
        let mut s = dblumi_base::ai::settings(&dblumi_base::Config::for_tests());
        s.provider = AiProviderName::Anthropic;
        assert_eq!(Provider::new(&s, "k".into()).url(), "https://api.anthropic.com/v1/messages");
        s.base_url = Some("http://proxy/".into());
        assert_eq!(Provider::new(&s, "k".into()).url(), "http://proxy/v1/messages");
        s.provider = AiProviderName::Mistral;
        s.base_url = Some("https://api.mistral.ai/v1".into());
        assert_eq!(Provider::new(&s, "k".into()).url(), "https://api.mistral.ai/v1/chat/completions");
        s.provider = AiProviderName::OpenAi;
        s.base_url = None;
        assert_eq!(Provider::new(&s, "k".into()).url(), "https://api.openai.com/v1/chat/completions");
    }
}
