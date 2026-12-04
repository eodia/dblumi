//! Port of `routes/query.ts` (`/api/v1/query`, `/batch`, `/count`): editor
//! statements, judged by the guardrail, streamed as Server-Sent Events.

use std::convert::Infallible;
use std::time::Instant;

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
use crate::history::{self, HistoryEntry, HistoryStatus};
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

    /// The client stopped listening (aborted the request).
    pub fn is_closed(&self) -> bool {
        self.0.is_closed()
    }

    /// Resolves once the client has gone away (the response body dropped).
    pub async fn closed(&self) {
        self.0.closed().await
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

pub(crate) fn guardrail_response(g: &Guardrail, message: String, index: Option<usize>, hint: &str) -> Response {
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

/// The connection, on the database the request names when it does (the
/// explorer runs a tab on a database other than the connection's).
async fn resolve(state: &AppState, id: &str, user: &AuthUser, database: Option<String>) -> Result<ResolvedConnection, Response> {
    exec::resolve_in(state, id, &user.id, database).await.map_err(|_| type_error(404, NOT_FOUND))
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
    let database = z.opt_string("database", None, None);
    let source = z.opt_one_of("source", &["editor", "table", "action"]);
    z.finish()?;
    let (connection_id, sql) = (connection_id.unwrap_or_default(), sql.unwrap_or_default());
    let source: &'static str = match source.as_deref() {
        Some("table") => "table",
        Some("action") => "action",
        _ => "editor",
    };
    // Next pages and grid sorts re-run a statement already recorded; opening a
    // table is browsing, not a statement the user wrote.
    let recorded = source != "table" && offset == 0.0 && sort.as_ref().is_none_or(Vec::is_empty);
    let sort: Vec<SortKey> = sort
        .unwrap_or_default()
        .into_iter()
        .map(|(column, d)| SortKey { column, direction: if d == "desc" { SortDirection::Desc } else { SortDirection::Asc } })
        .collect();

    let conn = match resolve(&state, &connection_id, &user, database).await {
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

    let level = guardrail.level;
    Ok(sse_response(move |tx| async move {
        let started = Instant::now();
        let outcome = async {
            // Inside the stream: a pool that cannot be created reaches the
            // editor as a readable error, not as an opaque 500.
            let pool = exec::statement_pool(&state, &conn, level).await?;
            exec::run_statement(pool.as_ref(), &statement, limit as u32, offset as u64, &sort, conn.target()).await
        }
        .await;
        if recorded {
            let mut entry = history_entry(&user.id, &conn, sql, source);
            match &outcome {
                Ok(result) => {
                    entry.duration_ms = result.duration_ms;
                    entry.row_count = Some(result.row_count);
                }
                Err(e) => entry.fail(e, started),
            }
            if tx.is_closed() {
                entry.status = HistoryStatus::Cancelled;
            }
            history::record(&state, entry);
        }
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

struct SseHooks {
    tx: SseSender,
    history: Option<BatchHistory>,
}

/// What the batch records in the history, statement by statement.
struct BatchHistory {
    state: AppState,
    user_id: String,
    conn: ResolvedConnection,
    statements: Vec<String>,
    /// The statement running, and since when.
    current: Option<(usize, Instant)>,
}

impl BatchHistory {
    fn entry(&self, index: usize) -> HistoryEntry {
        let sql = self.statements.get(index).cloned().unwrap_or_default();
        history_entry(&self.user_id, &self.conn, sql, "batch")
    }

    fn record(&self, mut entry: HistoryEntry, tx: &SseSender) {
        if tx.is_closed() {
            entry.status = HistoryStatus::Cancelled;
        }
        history::record(&self.state, entry);
    }

    /// The statement the batch failed on (the first one when none started:
    /// the connection itself failed).
    fn failed(&mut self, err: &DriverError, tx: &SseSender) {
        let (index, started) = self.current.take().unwrap_or((0, Instant::now()));
        let mut entry = self.entry(index);
        entry.fail(err, started);
        self.record(entry, tx);
    }
}

#[async_trait]
impl BatchHooks for SseHooks {
    async fn on_start(&mut self, index: usize) {
        if let Some(h) = &mut self.history {
            h.current = Some((index, Instant::now()));
        }
        self.tx.send("statement", json!({ "index": index }));
    }

    async fn on_result(&mut self, index: usize, result: ExecutionResult) {
        if let Some(h) = &mut self.history {
            h.current = None;
            let mut entry = h.entry(index);
            entry.duration_ms = result.duration_ms;
            entry.row_count = Some(result.row_count);
            h.record(entry, &self.tx);
        }
        self.tx.send_result(&result).await;
        let mut done = Map::new();
        done.insert("rowCount".into(), json!(result.row_count));
        done.insert("durationMs".into(), json!(result.duration_ms));
        if let Some(total) = result.total {
            done.insert("total".into(), json!(total));
        }
        self.tx.send("done", Value::Object(done));
    }
}

/// A successful entry for `sql` run by `user_id` on `conn`; the caller fills the outcome.
fn history_entry(user_id: &str, conn: &ResolvedConnection, sql: String, source: &'static str) -> HistoryEntry {
    HistoryEntry {
        user_id: user_id.to_string(),
        connection_id: conn.id.clone(),
        database: conn.target(),
        sql,
        status: HistoryStatus::Success,
        error: None,
        duration_ms: 0,
        row_count: None,
        source,
    }
}

async fn batch(State(state): State<AppState>, user: AuthUser, JsonBody(body): JsonBody) -> Result<Response, ApiError> {
    let mut z = Zod::new(&body);
    let connection_id = z.uuid("connectionId");
    let statements = z.string_array("statements", Some(1), Some(100_000), Some(1), Some(200));
    let limit = z.opt_int("limit", Some(1), Some(10_000)).unwrap_or(1000.0);
    let force = z.opt_bool("force").unwrap_or(false);
    let database = z.opt_string("database", None, None);
    z.finish()?;
    let (connection_id, statements) = (connection_id.unwrap_or_default(), statements.unwrap_or_default());

    let conn = match resolve(&state, &connection_id, &user, database).await {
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

    let level = worst.1.level;
    Ok(sse_response(move |tx| async move {
        let history = (state.config.query_history_limit > 0).then(|| BatchHistory {
            state: state.clone(),
            user_id: user.id.clone(),
            conn: conn.clone(),
            statements,
            current: None,
        });
        let mut hooks = SseHooks { tx: tx.clone(), history };
        let outcome = async {
            let pool = exec::statement_pool(&state, &conn, level).await?;
            exec::run_batch(pool.as_ref(), &parsed, limit as u32, conn.target(), &mut hooks).await
        }
        .await;
        if let Err(e) = outcome {
            log::warn!("Batch execution error (connectionId {}): {}", conn.id, e);
            if let Some(h) = &mut hooks.history {
                h.failed(&e, &tx);
            }
            tx.send_error(&e);
        }
    }))
}

// ── POST /query/count ──────────────────────────

async fn count(State(state): State<AppState>, user: AuthUser, JsonBody(body): JsonBody) -> Result<Response, ApiError> {
    let mut z = Zod::new(&body);
    let connection_id = z.uuid("connectionId");
    let sql = z.string("sql", Some(1), Some(100_000));
    let database = z.opt_string("database", None, None);
    z.finish()?;
    let (connection_id, sql) = (connection_id.unwrap_or_default(), sql.unwrap_or_default());

    let conn = match resolve(&state, &connection_id, &user, database).await {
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
