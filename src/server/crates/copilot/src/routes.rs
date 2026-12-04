//! Port of `routes/copilot.ts` (`POST /api/v1/copilot`) and of the
//! `POST /api/v1/import/map-columns` route of `routes/data-import.ts`.

use std::{
    sync::LazyLock,
    time::Instant,
};

use axum::{
    extract::{DefaultBodyLimit, State},
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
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

use crate::attachments;
use crate::conversations::{self, NewMessage};
use crate::prompt::TabContext;
use crate::service::{self, Chunk, StreamError};

/// The hourly copilot quota (`takeAiQuota`): one per process, like Node.
static QUOTA: LazyLock<Quota> = LazyLock::new(Quota::default);

const MONGO_DEFAULT_DATABASE: &str = "test";

/// Takes one message from `user_id`'s hourly copilot quota: the 429 to send
/// back when it is spent.
pub fn take_quota(state: &AppState, user_id: &str) -> Option<Response> {
    let settings = ai::settings(&state.config);
    let quota = QUOTA.take(user_id, settings.hourly_quota, Instant::now());
    if quota.allowed {
        return None;
    }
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
    Some(res)
}

pub fn routes() -> Router<AppState> {
    Router::new()
        // Up to 20 MB of files per message, in base64, with those of the messages before.
        .route("/api/v1/copilot", post(copilot).layer(DefaultBodyLimit::max(100 * 1024 * 1024)))
        .route("/api/v1/copilot/fix", post(crate::assist::fix))
        .route("/api/v1/copilot/explain", post(crate::assist::explain))
        .route("/api/v1/copilot/conversations", get(conversations::list).delete(conversations::delete_all))
        .route(
            "/api/v1/copilot/conversations/{id}",
            get(conversations::get).patch(conversations::rename).delete(conversations::delete),
        )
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

/// A message of the conversation: its role, its text, and the files attached to it.
struct InputMessage {
    role: String,
    content: String,
    attachments: Vec<Value>,
}

struct CopilotInput {
    connection_id: String,
    messages: Vec<InputMessage>,
    context: Option<TabContext>,
    /// The conversation to go on with: its history is read from the catalog,
    /// only the last message sent is new.
    conversation_id: Option<String>,
    /// A new answer to the conversation's last question (no message is sent).
    regenerate: bool,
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

    let conversation_id = match obj.get("conversationId") {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) if UUID.is_match(id) => Some(id.clone()),
        Some(Value::String(_)) => {
            z.0.push(json!({ "validation": "uuid", "code": "invalid_string", "message": "Invalid uuid", "path": ["conversationId"] }));
            None
        }
        other => {
            z.invalid_type(json!(["conversationId"]), "string", other);
            None
        }
    };
    let regenerate = match obj.get("regenerate") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        other => {
            z.invalid_type(json!(["regenerate"]), "boolean", other);
            false
        }
    };
    // A new answer to a kept conversation needs no message.
    let min_messages = if regenerate && conversation_id.is_some() { 0 } else { 1 };

    let mut messages = Vec::new();
    if let Some(items) = z.array("messages", obj.get("messages"), min_messages, None) {
        for (i, item) in items.iter().enumerate() {
            let Some(m) = item.as_object() else {
                z.invalid_type(json!(["messages", i]), "object", Some(item));
                continue;
            };
            let role = z.one_of(json!(["messages", i, "role"]), m.get("role"), &["user", "assistant"]);
            let attachments = match m.get("attachments") {
                None | Some(Value::Null) => Vec::new(),
                Some(Value::Array(a)) => a.clone(),
                other => {
                    z.invalid_type(json!(["messages", i, "attachments"]), "array", other);
                    Vec::new()
                }
            };
            // A message may be its files alone.
            let min = if attachments.is_empty() { Some(1) } else { None };
            let content = z.string(json!(["messages", i, "content"]), m.get("content"), min);
            if let (Some(role), Some(content)) = (role, content) {
                messages.push(InputMessage { role, content, attachments });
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
    Ok(CopilotInput { connection_id: connection_id.unwrap_or_default(), messages, context, conversation_id, regenerate })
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

/// A message sent: as the provider takes it, and as the catalog keeps it.
struct Prepared {
    provider: Value,
    stored: NewMessage,
}

/// The messages sent, read: one with files becomes the blocks of its files (their text, or
/// the image itself), then its own text.
async fn prepare(messages: Vec<InputMessage>) -> Result<Vec<Prepared>, String> {
    tokio::task::spawn_blocking(move || {
        messages
            .into_iter()
            .map(|m| {
                if m.attachments.is_empty() || m.role != "user" {
                    return Ok(Prepared {
                        provider: json!({ "role": m.role, "content": m.content }),
                        stored: NewMessage { role: m.role, content: m.content, ..NewMessage::default() },
                    });
                }
                let files = attachments::attachment_blocks(&m.attachments).map_err(|e| e.message)?;
                let mut blocks = files.clone();
                if !js_trim(&m.content).is_empty() {
                    blocks.push(json!({ "type": "text", "text": m.content }));
                }
                Ok(Prepared {
                    provider: json!({ "role": m.role, "content": blocks }),
                    stored: NewMessage {
                        role: m.role,
                        content: m.content,
                        files: conversations::shown_files(&m.attachments),
                        blocks: conversations::stored_blocks(&files),
                        error: None,
                    },
                })
            })
            .collect()
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The conversation an exchange is written to, and the history the model reads.
struct Kept {
    id: String,
    title: String,
    messages: Vec<Value>,
}

/// Opens (or starts) the conversation of an exchange and writes the messages sent to it.
/// `Ok(Err(response))`: the request is refused.
async fn keep_exchange(
    state: &AppState,
    user_id: &str,
    input_conversation: Option<String>,
    regenerate: bool,
    sent: Vec<Prepared>,
    connection_id: &str,
    database: &str,
) -> Result<Result<Kept, Response>, ApiError> {
    let (provider, stored): (Vec<Value>, Vec<NewMessage>) = sent.into_iter().map(|p| (p.provider, p.stored)).unzip();
    let (user_id, connection_id) = (user_id.to_string(), connection_id.to_string());
    let database = (!database.is_empty()).then(|| database.to_string());
    let opened = state
        .db
        .call(move |c| {
            let (id, title, before) = match input_conversation {
                Some(id) => {
                    let Some(found) = conversations::find(c, &id, &user_id)? else { return Ok(None) };
                    if regenerate {
                        conversations::drop_last_answer(c, &id)?;
                    }
                    let before = conversations::messages(c, &id)?;
                    conversations::set_context(c, &id, &connection_id, database.as_deref())?;
                    (id, found.title, before)
                }
                None => {
                    let first = stored.iter().find(|m| m.role == "user");
                    let title = conversations::auto_title(
                        first.map(|m| m.content.as_str()).unwrap_or(""),
                        first.map(|m| m.files.as_slice()).unwrap_or(&[]),
                    );
                    let id = conversations::create(c, &user_id, &title, Some(&connection_id), database.as_deref())?;
                    (id, title, Vec::new())
                }
            };
            conversations::append(c, &id, &stored)?;
            Ok(Some((id, title, before)))
        })
        .await?;
    let Some((id, title, before)) = opened else {
        return Ok(Err(type_error(404, conversations::NOT_FOUND)));
    };
    let messages = conversations::history(&before, provider);
    if messages.last().is_none_or(|m| m["role"] != "user") {
        return Ok(Err(type_error(400, "Aucune question à laquelle répondre dans cette conversation.")));
    }
    Ok(Ok(Kept { id, title, messages }))
}

async fn copilot(State(state): State<AppState>, user: AuthUser, JsonBody(body): JsonBody) -> Result<Response, ApiError> {
    let input = parse_copilot(&body)?;
    let mut sent = input.messages;
    // A kept conversation: its history is the catalog's, only the last message is new.
    if input.conversation_id.is_some() {
        if input.regenerate {
            sent.clear();
        } else {
            sent = sent.split_off(sent.len().saturating_sub(1));
        }
    }
    if !sent.is_empty() && sent.last().is_some_and(|m| m.role != "user") {
        return Ok(type_error(400, "Le dernier message doit venir de l'utilisateur."));
    }
    let prepared = match prepare(sent).await {
        Ok(m) => m,
        Err(message) => return Ok(type_error(400, &message)),
    };

    if let Some(res) = take_quota(&state, &user.id) {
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

    // Kept in the catalog when the copilot can answer; otherwise the stream only says why.
    let (conversation, messages) = if service::require_ai(&state.config).is_ok() {
        match keep_exchange(&state, &user.id, input.conversation_id, input.regenerate, prepared, &conn.id, &database).await? {
            Ok(kept) => (Some((kept.id, kept.title)), kept.messages),
            Err(refused) => return Ok(refused),
        }
    } else {
        (None, prepared.into_iter().map(|p| p.provider).collect::<Vec<_>>())
    };

    // An API collection has no schema to describe.
    let fetched = if driver == DbDriver::Http { Ok(Default::default()) } else { fetch_schema(&state, &conn).await };
    let (schema, functions) = match fetched {
        Ok(s) => (s.tables, s.functions),
        Err(err) => {
            log::warn!("Failed to fetch schema for copilot: {}", err.message_or("unknown error"));
            (Vec::new(), Vec::new())
        }
    };

    Ok(sse_response(move |tx: SseSender| async move {
        if let Some((id, title)) = &conversation {
            tx.send("conversation", json!({ "id": id, "title": title }));
        }
        let mut answer = String::new();
        let mut failure: Option<String> = None;
        // `None`: the client went away (stopped), and the provider's stream with it.
        let finished = {
            let mut emit = |chunk: Chunk| match chunk {
                Chunk::Text(text) => {
                    answer.push_str(&text);
                    tx.send("text", json!({ "text": text }));
                }
                Chunk::Done => tx.send("done", json!({})),
                Chunk::Error(message) => {
                    tx.send("error", json!({ "message": message }));
                    failure = Some(message);
                }
            };
            let work = service::stream_copilot_response(
                &state,
                &user.id,
                &messages,
                &schema,
                &functions,
                driver,
                &database,
                Some(&lang),
                input.context.as_ref(),
                &mut emit,
            );
            tokio::select! {
                result = work => Some(result),
                () = tx.closed() => None,
            }
        };
        match finished {
            Some(Ok(())) | None => {}
            Some(Err(StreamError::Copilot(message))) => {
                tx.send("error", json!({ "message": message }));
                failure = Some(message);
            }
            Some(Err(StreamError::Internal(message))) => {
                log::error!("Copilot stream error: {message}");
                tx.send("error", json!({ "message": message }));
                failure = Some(message);
            }
        }
        // The answer as the panel shows it; a stop before any word leaves none.
        if let Some((id, _)) = conversation {
            if answer.is_empty() && failure.is_none() {
                return;
            }
            let message = NewMessage { role: "assistant".into(), content: answer, error: failure, ..NewMessage::default() };
            if let Err(e) = state.db.call(move |c| conversations::append(c, &id, &[message])).await {
                log::error!("Copilot conversation not saved: {e:?}");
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
