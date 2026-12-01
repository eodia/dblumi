//! Port of `routes/query.ts` (`/api/v1/query`, `/batch`, `/count`): editor
//! statements, judged by the guardrail, streamed as Server-Sent Events.

use std::convert::Infallible;

use axum::{
    body::{Body, Bytes},
    extract::State,
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use dblumi_base::{auth::AuthUser, validate::JsonBody, ApiError, AppState};
use dblumi_driver::{
    async_trait, value::js_num, BatchHooks, DbDriver, DriverError, ExecutionResult, Guardrail, SortDirection, SortKey,
    Statement,
};
use serde_json::{json, Map, Value};
use tokio::sync::mpsc;

use crate::exec::{self, ResolvedConnection};
use crate::type_error;
use crate::zod::Zod;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/query", post(query))
        .route("/api/v1/query/batch", post(batch))
        .route("/api/v1/query/count", post(count))
}

const NOT_FOUND: &str = "Connexion introuvable ou non autorisée.";
const ROWS_PER_EVENT: usize = 100;

/// One SSE event, as Hono's `writeSSE` writes it.
pub fn sse_event(event: &str, data: &Value) -> Bytes {
    Bytes::from(format!("event: {event}\ndata: {data}\n\n"))
}

/// Sends the events of a stream; a closed client is ignored (the work goes on,
/// like in Node).
#[derive(Clone)]
pub struct SseSender(mpsc::UnboundedSender<Bytes>);

impl SseSender {
    pub fn send(&self, event: &str, data: Value) {
        let _ = self.0.send(sse_event(event, &data));
    }

    /// `columns`, `rows` (by 100) — the `done` event is up to the caller.
    pub async fn send_result(&self, result: &ExecutionResult) {
        let columns = serde_json::to_value(&result.columns).unwrap_or(Value::Null);
        self.send("columns", columns);
        for chunk in result.rows.chunks(ROWS_PER_EVENT) {
            self.send("rows", Value::Array(chunk.iter().cloned().map(Value::Object).collect()));
            tokio::task::yield_now().await;
        }
    }

    /// `error { message, detail? }`.
    pub fn send_error(&self, err: &DriverError) {
        let mut body = Map::new();
        body.insert("message".into(), json!(err.message_or("Connection or query failed")));
        if let Some(detail) = err.detail.as_deref().filter(|d| !d.is_empty()) {
            body.insert("detail".into(), json!(detail));
        }
        self.send("error", Value::Object(body));
    }
}

/// An SSE response whose events are produced by `work` (spawned: the
/// statement keeps running when the client goes away, as in Node).
pub fn sse_response<F, Fut>(work: F) -> Response
where
    F: FnOnce(SseSender) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let (tx, rx) = mpsc::unbounded_channel::<Bytes>();
    tokio::spawn(work(SseSender(tx)));
    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|bytes| (Ok::<_, Infallible>(bytes), rx))
    });
    let mut res = Response::new(Body::from_stream(stream));
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    h.insert(header::CONNECTION, HeaderValue::from_static("keep-alive"));
    res
}

fn guardrail_response(g: &Guardrail, message: String, index: Option<usize>, hint: &str) -> Response {
    let mut body = Map::new();
    body.insert("type".into(), json!("guardrail"));
    body.insert("level".into(), json!(g.level));
    body.insert("message".into(), json!(message));
    if !g.details.is_empty() {
        body.insert("details".into(), json!(g.details));
    }
    if let Some(index) = index {
        body.insert("index".into(), json!(index));
    }
    body.insert("hint".into(), json!(hint));
    (StatusCode::UNPROCESSABLE_ENTITY, Json(Value::Object(body))).into_response()
}

async fn resolve(state: &AppState, id: &str, user: &AuthUser) -> Result<ResolvedConnection, Response> {
    exec::resolve(state, id, &user.id).await.map_err(|_| type_error(404, NOT_FOUND))
}

// ── POST /query ────────────────────────────────

async fn query(State(state): State<AppState>, user: AuthUser, JsonBody(body): JsonBody) -> Result<Response, ApiError> {
    let mut z = Zod::new(&body);
    let connection_id = z.uuid("connectionId");
    let sql = z.string("sql", Some(1), Some(100_000));
    let limit = z.opt_int("limit", Some(1), Some(10_000)).unwrap_or(1000.0);
    let offset = z.opt_int("offset", Some(0), None).unwrap_or(0.0);
    let force = z.opt_bool("force").unwrap_or(false);
    let sort = z.opt_sort("sort");
    z.finish()?;
    let (connection_id, sql) = (connection_id.unwrap_or_default(), sql.unwrap_or_default());
    let sort: Vec<SortKey> = sort
        .unwrap_or_default()
        .into_iter()
        .map(|(column, d)| SortKey { column, direction: if d == "desc" { SortDirection::Desc } else { SortDirection::Asc } })
        .collect();

    let conn = match resolve(&state, &connection_id, &user).await {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };

    let (statement, guardrail) = match exec::prepare(conn.driver(), &sql) {
        Ok(p) => p,
        Err(e) => return Ok(type_error(400, &e.0)),
    };
    if guardrail.level > 0 && !force {
        let message = guardrail.message.clone();
        return Ok(guardrail_response(&guardrail, message, None, "Renvoyer la requête avec { force: true } pour confirmer."));
    }

    Ok(sse_response(move |tx| async move {
        let outcome = async {
            // Inside the stream: a pool that cannot be created reaches the
            // editor as a readable error, not as an opaque 500.
            let pool = exec::pool_of(&state, &conn).await?;
            exec::run_statement(pool.as_ref(), &statement, limit as u32, offset as u64, &sort, conn.target()).await
        }
        .await;
        match outcome {
            Ok(result) => {
                tx.send_result(&result).await;
                let mut done = Map::new();
                done.insert("rowCount".into(), json!(result.row_count));
                // Total of the whole result when the driver knows it (Snowflake, Redis).
                if let Some(total) = result.total {
                    done.insert("total".into(), json!(total));
                }
                done.insert("durationMs".into(), json!(result.duration_ms));
                tx.send("done", Value::Object(done));
            }
            Err(e) => {
                log::warn!("Query execution error (connectionId {}): {}", conn.id, e);
                tx.send_error(&e);
            }
        }
    }))
}

// ── POST /query/batch ──────────────────────────

struct SseHooks(SseSender);

#[async_trait]
impl BatchHooks for SseHooks {
    async fn on_start(&mut self, index: usize) {
        self.0.send("statement", json!({ "index": index }));
    }

    async fn on_result(&mut self, _index: usize, result: ExecutionResult) {
        self.0.send_result(&result).await;
        let mut done = Map::new();
        done.insert("rowCount".into(), json!(result.row_count));
        done.insert("durationMs".into(), json!(result.duration_ms));
        if let Some(total) = result.total {
            done.insert("total".into(), json!(total));
        }
        self.0.send("done", Value::Object(done));
    }
}

async fn batch(State(state): State<AppState>, user: AuthUser, JsonBody(body): JsonBody) -> Result<Response, ApiError> {
    let mut z = Zod::new(&body);
    let connection_id = z.uuid("connectionId");
    let statements = z.string_array("statements", Some(1), Some(100_000), Some(1), Some(200));
    let limit = z.opt_int("limit", Some(1), Some(10_000)).unwrap_or(1000.0);
    let force = z.opt_bool("force").unwrap_or(false);
    z.finish()?;
    let (connection_id, statements) = (connection_id.unwrap_or_default(), statements.unwrap_or_default());

    let conn = match resolve(&state, &connection_id, &user).await {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };

    let mut parsed: Vec<Statement> = Vec::with_capacity(statements.len());
    let mut worst: (usize, Guardrail) = (0, Guardrail::default());
    for (index, sql) in statements.iter().enumerate() {
        match exec::prepare(conn.driver(), sql) {
            Ok((statement, guardrail)) => {
                parsed.push(statement);
                if guardrail.level > worst.1.level {
                    worst = (index, guardrail);
                }
            }
            Err(e) => {
                return Ok((
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "type": "error", "message": format!("Instruction {} : {}", index + 1, e.0), "index": index })),
                )
                    .into_response())
            }
        }
    }
    if worst.1.level > 0 && !force {
        let (index, g) = worst;
        let message = if statements.len() > 1 { format!("Instruction {} — {}", index + 1, g.message) } else { g.message.clone() };
        return Ok(guardrail_response(&g, message, Some(index), "Renvoyer le lot avec { force: true } pour confirmer."));
    }

    Ok(sse_response(move |tx| async move {
        let mut hooks = SseHooks(tx.clone());
        let outcome = async {
            let pool = exec::pool_of(&state, &conn).await?;
            exec::run_batch(pool.as_ref(), &parsed, limit as u32, conn.target(), &mut hooks).await
        }
        .await;
        if let Err(e) = outcome {
            log::warn!("Batch execution error (connectionId {}): {}", conn.id, e);
            tx.send_error(&e);
        }
    }))
}

// ── POST /query/count ──────────────────────────

async fn count(State(state): State<AppState>, user: AuthUser, JsonBody(body): JsonBody) -> Result<Response, ApiError> {
    let mut z = Zod::new(&body);
    let connection_id = z.uuid("connectionId");
    let sql = z.string("sql", Some(1), Some(100_000));
    z.finish()?;
    let (connection_id, sql) = (connection_id.unwrap_or_default(), sql.unwrap_or_default());

    let conn = match resolve(&state, &connection_id, &user).await {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    // Snowflake and Redis report the total with the result itself.
    if matches!(conn.driver(), DbDriver::Snowflake | DbDriver::Redis) {
        return Ok(Json(json!({ "total": null })).into_response());
    }
    let outcome = async {
        let pool = exec::pool_of(&state, &conn).await?;
        pool.count(&sql, conn.target().as_deref()).await
    }
    .await;
    let total = match outcome {
        Ok(Some(n)) if n.is_finite() => js_num(n),
        Ok(_) => Value::Null,
        Err(e) => {
            log::debug!("Row count unavailable (connectionId {}): {}", conn.id, e);
            Value::Null
        }
    };
    Ok(Json(json!({ "total": total })).into_response())
}
