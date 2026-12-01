//! Port of `routes/copilot.ts` (`POST /api/v1/copilot`) and of the
//! `POST /api/v1/import/map-columns` route of `routes/data-import.ts`.

use std::{
    sync::LazyLock,
    time::Instant,
};

use axum::{
    extract::State,
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use dblumi_base::{
    ai::{self, Quota},
    auth::AuthUser,
    db::Value as SqlValue,
    params,
    validate::JsonBody,
    ApiError, AppState,
};
use dblumi_engine::{
    catalog::js_trim, dblumi_driver::DbDriver, fetch_schema, live_database_of, resolve, sse_response, type_error,
    SseSender,
};
use regex::Regex;
use serde_json::{json, Value};

use crate::prompt::TabContext;
use crate::service::{self, Chunk, StreamError};

/// The hourly copilot quota (`takeAiQuota`): one per process, like Node.
static QUOTA: LazyLock<Quota> = LazyLock::new(Quota::default);

const MONGO_DEFAULT_DATABASE: &str = "test";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/copilot", post(copilot))
        .route("/api/v1/import/map-columns", post(map_columns))
}

// ── zod (the issue shapes of zod 3) ──

static UUID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$").unwrap()
});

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
    fn invalid_type(&mut self, path: Value, expected: &str, received: Option<&Value>) {
        let received = type_name(received);
        let message =
            if received == "undefined" { "Required".to_string() } else { format!("Expected {expected}, received {received}") };
        self.0.push(json!({
            "code": "invalid_type", "expected": expected, "received": received, "path": path, "message": message,
        }));
    }

    /// `z.string()` with an optional `.min(min)`.
    fn string(&mut self, path: Value, v: Option<&Value>, min: Option<usize>) -> Option<String> {
        let Some(Value::String(s)) = v else {
            self.invalid_type(path, "string", v);
            return None;
        };
        if let Some(min) = min {
            if s.encode_utf16().count() < min {
                self.0.push(json!({
                    "code": "too_small", "minimum": min, "type": "string", "inclusive": true, "exact": false,
                    "message": format!("String must contain at least {min} character(s)"), "path": path,
                }));
            }
        }
        Some(s.clone())
    }

    /// `z.enum(options)`.
    fn one_of(&mut self, path: Value, v: Option<&Value>, options: &[&str]) -> Option<String> {
        let expected = options.iter().map(|o| format!("'{o}'")).collect::<Vec<_>>().join(" | ");
        match v {
            Some(Value::String(s)) if options.contains(&s.as_str()) => Some(s.clone()),
            Some(Value::String(s)) => {
                self.0.push(json!({
                    "received": s, "code": "invalid_enum_value", "options": options, "path": path,
                    "message": format!("Invalid enum value. Expected {expected}, received '{s}'"),
                }));
                None
            }
            other => {
                let received = type_name(other);
                let message =
                    if received == "undefined" { "Required".to_string() } else { format!("Expected {expected}, received {received}") };
                self.0.push(json!({
                    "expected": expected, "received": received, "code": "invalid_type", "path": path, "message": message,
                }));
                None
            }
        }
    }

    /// `z.array(…).min(min).max(max)`: the items, length issues first.
    fn array<'a>(&mut self, key: &str, v: Option<&'a Value>, min: usize, max: Option<usize>) -> Option<&'a Vec<Value>> {
        let Some(Value::Array(items)) = v else {
            self.invalid_type(json!([key]), "array", v);
            return None;
        };
        if items.len() < min {
            self.0.push(json!({
                "code": "too_small", "minimum": min, "type": "array", "inclusive": true, "exact": false,
                "message": format!("Array must contain at least {min} element(s)"), "path": [key],
            }));
        }
        if let Some(max) = max {
            if items.len() > max {
                self.0.push(json!({
                    "code": "too_big", "maximum": max, "type": "array", "inclusive": true, "exact": false,
                    "message": format!("Array must contain at most {max} element(s)"), "path": [key],
                }));
            }
        }
        Some(items)
    }

    fn finish(self) -> Result<(), ApiError> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(ApiError::Invalid(json!({ "success": false, "error": { "issues": self.0, "name": "ZodError" } })))
        }
    }
}

struct CopilotInput {
    connection_id: String,
    messages: Vec<(String, String)>,
    context: Option<TabContext>,
}

/// `CopilotSchema`.
fn parse_copilot(body: &Value) -> Result<CopilotInput, ApiError> {
    let mut z = Issues::default();
    let Some(obj) = body.as_object() else {
        z.invalid_type(json!([]), "object", Some(body));
        z.finish()?;
        unreachable!();
    };

    let connection_id = z.string(json!(["connectionId"]), obj.get("connectionId"), None);
    if let Some(id) = &connection_id {
        if !UUID.is_match(id) {
            z.0.push(json!({ "validation": "uuid", "code": "invalid_string", "message": "Invalid uuid", "path": ["connectionId"] }));
        }
    }

    let mut messages = Vec::new();
    if let Some(items) = z.array("messages", obj.get("messages"), 1, None) {
        for (i, item) in items.iter().enumerate() {
            let Some(m) = item.as_object() else {
                z.invalid_type(json!(["messages", i]), "object", Some(item));
                continue;
            };
            let role = z.one_of(json!(["messages", i, "role"]), m.get("role"), &["user", "assistant"]);
            let content = z.string(json!(["messages", i, "content"]), m.get("content"), Some(1));
            if let (Some(role), Some(content)) = (role, content) {
                messages.push((role, content));
            }
        }
    }

    let context = match obj.get("context") {
        None => None,
        Some(Value::Object(c)) => {
            let tab_kind = z.one_of(json!(["context", "tabKind"]), c.get("tabKind"), &["query", "table", "function"]);
            let tab_name = z.string(json!(["context", "tabName"]), c.get("tabName"), None);
            let sql = z.string(json!(["context", "sql"]), c.get("sql"), None);
            match (tab_kind, tab_name, sql) {
                (Some(tab_kind), Some(tab_name), Some(sql)) => Some(TabContext { tab_kind, tab_name, sql }),
                _ => None,
            }
        }
        other => {
            z.invalid_type(json!(["context"]), "object", other);
            None
        }
    };

    z.finish()?;
    Ok(CopilotInput { connection_id: connection_id.unwrap_or_default(), messages, context })
}

/// `sourceColumns`, then `targetColumns` as `(name, dataType)`.
type MapColumnsInput = (Vec<String>, Vec<(String, String)>);

/// `MapColumnsSchema`.
fn parse_map_columns(body: &Value) -> Result<MapColumnsInput, ApiError> {
    let mut z = Issues::default();
    let Some(obj) = body.as_object() else {
        z.invalid_type(json!([]), "object", Some(body));
        z.finish()?;
        unreachable!();
    };

    let mut sources = Vec::new();
    if let Some(items) = z.array("sourceColumns", obj.get("sourceColumns"), 1, Some(500)) {
        for (i, item) in items.iter().enumerate() {
            if let Some(s) = z.string(json!(["sourceColumns", i]), Some(item), None) {
                sources.push(s);
            }
        }
    }

    let mut targets = Vec::new();
    if let Some(items) = z.array("targetColumns", obj.get("targetColumns"), 1, Some(500)) {
        for (i, item) in items.iter().enumerate() {
            let Some(t) = item.as_object() else {
                z.invalid_type(json!(["targetColumns", i]), "object", Some(item));
                continue;
            };
            let name = z.string(json!(["targetColumns", i, "name"]), t.get("name"), None);
            let data_type = z.string(json!(["targetColumns", i, "dataType"]), t.get("dataType"), None);
            if let (Some(name), Some(data_type)) = (name, data_type) {
                targets.push((name, data_type));
            }
        }
    }

    z.finish()?;
    Ok((sources, targets))
}

// ── POST /api/v1/copilot ──

async fn copilot(State(state): State<AppState>, user: AuthUser, JsonBody(body): JsonBody) -> Result<Response, ApiError> {
    let input = parse_copilot(&body)?;

    let settings = ai::settings(&state.config);
    let quota = QUOTA.take(&user.id, settings.hourly_quota, Instant::now());
    if !quota.allowed {
        let limit = quota.limit.map(|l| l.to_string()).unwrap_or_else(|| "undefined".into());
        let minutes = quota.retry_after_sec.div_ceil(60);
        let mut res = (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({
                "type": "error",
                "code": "AI_QUOTA_EXCEEDED",
                "message": format!("Quota du copilot atteint ({limit} messages par heure). Réessayez dans {minutes} min."),
            })),
        )
            .into_response();
        if let Ok(v) = HeaderValue::from_str(&quota.retry_after_sec.to_string()) {
            res.headers_mut().insert(header::RETRY_AFTER, v);
        }
        return Ok(res);
    }

    // Resolve connection
    let Ok(conn) = resolve(&state, &input.connection_id, &user.id).await else {
        return Ok(type_error(404, "Connexion introuvable."));
    };

    // Fetch user language preference
    let id = user.id.clone();
    let lang = state
        .db
        .call(move |c| c.query_opt("SELECT language FROM users WHERE id = ?", params![id], |s| s.read::<SqlValue, _>(0)))
        .await?;
    let lang = match lang {
        Some(SqlValue::String(s)) => s,
        _ => "en".to_string(),
    };

    let driver = conn.driver();
    let live = live_database_of(&conn.id, conn.opts.database.as_deref());
    let database = if driver == DbDriver::Mongodb {
        let trimmed = live.as_deref().map(js_trim).unwrap_or("");
        if trimmed.is_empty() { MONGO_DEFAULT_DATABASE.to_string() } else { trimmed.to_string() }
    } else {
        live.unwrap_or_default()
    };
    let (schema, functions) = match fetch_schema(&state, &conn).await {
        Ok(s) => (s.tables, s.functions),
        Err(err) => {
            log::warn!("Failed to fetch schema for copilot: {}", err.message_or("unknown error"));
            (Vec::new(), Vec::new())
        }
    };

    Ok(sse_response(move |tx: SseSender| async move {
        let mut emit = |chunk: Chunk| match chunk {
            Chunk::Text(text) => tx.send("text", json!({ "text": text })),
            Chunk::Done => tx.send("done", json!({})),
            Chunk::Error(message) => tx.send("error", json!({ "message": message })),
        };
        let result = service::stream_copilot_response(
            &state,
            &user.id,
            &input.messages,
            &schema,
            &functions,
            driver,
            &database,
            Some(&lang),
            input.context.as_ref(),
            &mut emit,
        )
        .await;
        match result {
            Ok(()) => {}
            Err(StreamError::Copilot(message)) => tx.send("error", json!({ "message": message })),
            Err(StreamError::Internal(message)) => {
                log::error!("Copilot stream error: {message}");
                tx.send("error", json!({ "message": message }));
            }
        }
    }))
}

// ── POST /api/v1/import/map-columns ──

async fn map_columns(State(state): State<AppState>, user: AuthUser, JsonBody(body): JsonBody) -> Result<Response, ApiError> {
    let (sources, targets) = parse_map_columns(&body)?;
    match service::map_columns_with_ai(&state, &user.id, &sources, &targets).await {
        Ok(mapping) => Ok(Json(json!({ "mapping": mapping })).into_response()),
        Err(message) => {
            log::warn!("Column mapping AI error: {message}");
            Ok(type_error(500, &message))
        }
    }
}
