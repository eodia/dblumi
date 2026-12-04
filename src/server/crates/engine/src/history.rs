//! The query history: every statement a user runs from the editor
//! (`/api/v1/query`, `/api/v1/query/batch`), recorded once it ran, and its
//! routes under `/api/v1/history`. Only the caller's own rows are ever read.
//!
//! Recording is fire-and-forget: a failure is logged and never reaches the
//! query. Each user keeps at most `QUERY_HISTORY_LIMIT` rows (0 = off).

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};

use axum::{
    extract::{Path, RawQuery, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use dblumi_base::{
    auth::AuthUser,
    db::{Conn, SqlResult, Value as SqlValue},
    params, time,
    validate::JsonBody,
    ApiError, AppState,
};
use serde_json::{json, Value};

use crate::type_error;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/history", get(list).delete(clear))
        .route("/api/v1/history/import", post(import))
        .route("/api/v1/history/{id}", delete(delete_one))
}

/// Longer statements are cut (on a character boundary).
pub const MAX_SQL_BYTES: usize = 100 * 1024;
const MAX_ERROR_BYTES: usize = 2 * 1024;
const DEFAULT_PAGE: i64 = 50;
const MAX_PAGE: i64 = 200;
/// Entries accepted by one `/history/import` (the browser kept 50).
pub const MAX_IMPORT: usize = 500;
const STATUSES: [&str; 3] = ["success", "error", "cancelled"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryStatus {
    Success,
    Error,
    Cancelled,
}

impl HistoryStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Error => "error",
            Self::Cancelled => "cancelled",
        }
    }
}

/// One statement to record.
#[derive(Clone, Debug)]
pub struct HistoryEntry {
    pub user_id: String,
    pub connection_id: String,
    pub database: Option<String>,
    pub sql: String,
    pub status: HistoryStatus,
    pub error: Option<String>,
    pub duration_ms: u64,
    pub row_count: Option<u64>,
    pub source: &'static str,
}

impl HistoryEntry {
    /// Marks the entry failed with `err`, timed from `started`.
    pub fn fail(&mut self, err: &dblumi_driver::DriverError, started: std::time::Instant) {
        self.status = HistoryStatus::Error;
        self.error = Some(err.message_or("Query execution failed"));
        self.duration_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
    }
}

/// `s` cut to at most `max` bytes, on a character boundary.
pub fn truncate_utf8(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Records `entry` in the background; never fails, never waits.
pub fn record(state: &AppState, entry: HistoryEntry) {
    let limit = state.config.query_history_limit;
    if limit == 0 || entry.sql.trim().is_empty() {
        return;
    }
    let db = state.db.clone();
    tokio::spawn(async move {
        if let Err(e) = db.call(move |c| insert(c, &entry, limit)).await {
            log::warn!("Query history not recorded: {e:?}");
        }
    });
}

/// Inserts one row; prunes the user's oldest rows now and then.
pub fn insert(c: &Conn, e: &HistoryEntry, limit: u32) -> SqlResult<()> {
    let sql = truncate_utf8(e.sql.trim(), MAX_SQL_BYTES);
    let error = e.error.as_deref().map(|m| truncate_utf8(m, MAX_ERROR_BYTES));
    // A connection deleted meanwhile leaves `connection_id` NULL (the FK would refuse it).
    c.execute(
        "INSERT INTO query_history (id, user_id, connection_id, connection_name, `database`, sql, status, error, \
         duration_ms, row_count, source, executed_at) \
         VALUES (?, ?, (SELECT id FROM connections WHERE id = ?), (SELECT name FROM connections WHERE id = ?), ?, ?, ?, ?, ?, ?, ?, ?)",
        params![
            uuid::Uuid::new_v4().to_string(),
            e.user_id.as_str(),
            e.connection_id.as_str(),
            e.connection_id.as_str(),
            e.database.clone(),
            sql,
            e.status.as_str(),
            error,
            e.duration_ms.min(i64::MAX as u64) as i64,
            e.row_count.map(|n| n.min(i64::MAX as u64) as i64),
            e.source,
            time::now_iso()
        ],
    )?;
    if prune_due(&e.user_id, limit) {
        prune(c, &e.user_id, limit)?;
    }
    Ok(())
}

/// Pruning costs an index scan of `limit` rows: done on a user's first insert
/// since startup, then every `limit / 20` inserts (1 to 100), so a user may
/// briefly hold up to 5 % more rows than the limit.
fn prune_due(user_id: &str, limit: u32) -> bool {
    static COUNTS: LazyLock<Mutex<HashMap<String, u32>>> = LazyLock::new(Default::default);
    let every = (limit / 20).clamp(1, 100);
    let mut counts = COUNTS.lock().unwrap_or_else(|p| p.into_inner());
    let n = counts.entry(user_id.to_string()).or_insert(0);
    let due = n.is_multiple_of(every);
    *n = n.wrapping_add(1);
    due
}

/// Keeps the user's `limit` newest rows.
pub fn prune(c: &Conn, user_id: &str, limit: u32) -> SqlResult<usize> {
    c.execute(
        "DELETE FROM query_history WHERE user_id = ? AND id IN (SELECT id FROM query_history WHERE user_id = ? \
         ORDER BY executed_at DESC, id DESC LIMIT ? OFFSET ?)",
        params![user_id, user_id, -1i64, i64::from(limit)],
    )
}

// ── GET /history ───────────────────────────────

fn query_param(query: Option<&str>, name: &str) -> Option<String> {
    url::form_urlencoded::parse(query?.as_bytes())
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.into_owned())
        .filter(|v| !v.is_empty())
}

/// `%`, `_` and `\` matched literally (`ESCAPE '\'`).
fn like_pattern(q: &str) -> String {
    let mut out = String::with_capacity(q.len() + 2);
    out.push('%');
    for ch in q.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('%');
    out
}

/// The cursor of the row after which a page starts: `executedAt|id`.
fn cursor_of(executed_at: &str, id: &str) -> String {
    format!("{executed_at}|{id}")
}

async fn list(State(state): State<AppState>, user: AuthUser, RawQuery(query): RawQuery) -> Result<Response, ApiError> {
    let q = query.as_deref();
    let connection_id = query_param(q, "connectionId");
    let status = query_param(q, "status");
    let search = query_param(q, "q");
    let before = query_param(q, "before");
    let limit = match query_param(q, "limit") {
        None => DEFAULT_PAGE,
        Some(raw) => match raw.trim().parse::<i64>() {
            Ok(n) if (1..=MAX_PAGE).contains(&n) => n,
            _ => return Ok(type_error(400, &format!("limit: an integer from 1 to {MAX_PAGE}"))),
        },
    };
    if let Some(s) = &status {
        if !STATUSES.contains(&s.as_str()) {
            return Ok(type_error(400, "status: success, error or cancelled"));
        }
    }
    if search.as_ref().is_some_and(|s| s.chars().count() > 500) {
        return Ok(type_error(400, "q: at most 500 characters"));
    }
    let before = match before {
        None => None,
        Some(c) => match c.split_once('|') {
            Some((at, id)) => Some((at.to_string(), id.to_string())),
            None => return Ok(type_error(400, "before: invalid cursor")),
        },
    };

    let mut sql = String::from(
        "SELECT h.id, h.connection_id, COALESCE(c.name, h.connection_name), c.driver, h.`database`, h.sql, h.status, \
         h.error, h.duration_ms, h.row_count, h.source, h.executed_at \
         FROM query_history h LEFT JOIN connections c ON c.id = h.connection_id WHERE h.user_id = ?",
    );
    let mut args: Vec<SqlValue> = vec![user.id.clone().into()];
    if let Some(id) = connection_id {
        sql.push_str(" AND h.connection_id = ?");
        args.push(id.into());
    }
    if let Some(s) = status {
        sql.push_str(" AND h.status = ?");
        args.push(s.into());
    }
    if let Some(s) = search {
        sql.push_str(" AND h.sql LIKE ? ESCAPE '\\'");
        args.push(like_pattern(&s).into());
    }
    if let Some((at, id)) = before {
        sql.push_str(" AND (h.executed_at < ? OR (h.executed_at = ? AND h.id < ?))");
        args.push(at.clone().into());
        args.push(at.into());
        args.push(id.into());
    }
    sql.push_str(" ORDER BY h.executed_at DESC, h.id DESC LIMIT ?");
    args.push((limit + 1).into());

    let mut rows = state
        .db
        .call(move |c| {
            c.query_all(&sql, &args, |s| {
                Ok(json!({
                    "id": s.read::<String, _>(0)?,
                    "connectionId": s.read::<Option<String>, _>(1)?,
                    "connectionName": s.read::<Option<String>, _>(2)?,
                    "driver": s.read::<Option<String>, _>(3)?,
                    "database": s.read::<Option<String>, _>(4)?,
                    "sql": s.read::<String, _>(5)?,
                    "status": s.read::<String, _>(6)?,
                    "error": s.read::<Option<String>, _>(7)?,
                    "durationMs": s.read::<i64, _>(8)?,
                    "rowCount": s.read::<Option<i64>, _>(9)?,
                    "source": s.read::<String, _>(10)?,
                    "executedAt": s.read::<String, _>(11)?,
                }))
            })
        })
        .await?;
    let next_cursor = if rows.len() as i64 > limit {
        rows.truncate(limit as usize);
        rows.last().map(|r| {
            cursor_of(r["executedAt"].as_str().unwrap_or_default(), r["id"].as_str().unwrap_or_default())
        })
    } else {
        None
    };
    Ok(Json(json!({ "entries": rows, "nextCursor": next_cursor })).into_response())
}

// ── DELETE /history/{id}, DELETE /history ──────

async fn delete_one(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>) -> Result<Response, ApiError> {
    let deleted = state
        .db
        .call(move |c| c.execute("DELETE FROM query_history WHERE id = ? AND user_id = ?", params![id, user.id]))
        .await?;
    if deleted == 0 {
        return Ok(type_error(404, "Entrée d'historique introuvable."));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn clear(State(state): State<AppState>, user: AuthUser, RawQuery(query): RawQuery) -> Result<Response, ApiError> {
    let connection_id = query_param(query.as_deref(), "connectionId");
    let deleted = state
        .db
        .call(move |c| match connection_id {
            Some(conn) => c.execute(
                "DELETE FROM query_history WHERE user_id = ? AND connection_id = ?",
                params![user.id, conn],
            ),
            None => c.execute("DELETE FROM query_history WHERE user_id = ?", params![user.id]),
        })
        .await?;
    Ok(Json(json!({ "deleted": deleted })).into_response())
}

// ── POST /history/import ───────────────────────

/// One entry of the former browser history (`dblumi:qhistory`).
struct Imported {
    sql: String,
    connection_id: Option<String>,
    executed_at: String,
    duration_ms: i64,
}

fn parse_import(body: &Value) -> Result<Vec<Imported>, String> {
    let entries = body.get("entries").and_then(Value::as_array).ok_or("entries: an array is required")?;
    if entries.len() > MAX_IMPORT {
        return Err(format!("entries: at most {MAX_IMPORT}"));
    }
    let mut out = Vec::with_capacity(entries.len());
    for (i, e) in entries.iter().enumerate() {
        let sql = e.get("sql").and_then(Value::as_str).map(str::trim).unwrap_or_default();
        // Entries that cannot be read are skipped: the browser data is best-effort.
        if sql.is_empty() {
            continue;
        }
        let executed_at = match e.get("executedAt").and_then(Value::as_str).and_then(time::parse) {
            Some(t) => time::iso(t),
            None => return Err(format!("entries[{i}].executedAt: an ISO date is required")),
        };
        out.push(Imported {
            sql: truncate_utf8(sql, MAX_SQL_BYTES).to_string(),
            connection_id: e.get("connectionId").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string),
            executed_at,
            duration_ms: e.get("durationMs").and_then(Value::as_f64).filter(|d| d.is_finite() && *d >= 0.0).unwrap_or(0.0)
                as i64,
        });
    }
    Ok(out)
}

async fn import(State(state): State<AppState>, user: AuthUser, JsonBody(body): JsonBody) -> Result<Response, ApiError> {
    let entries = match parse_import(&body) {
        Ok(e) => e,
        Err(message) => return Ok(type_error(400, &message)),
    };
    let limit = state.config.query_history_limit;
    if limit == 0 || entries.is_empty() {
        return Ok(Json(json!({ "imported": 0 })).into_response());
    }
    // Only connections the user may still use are linked (no name leaks through an id).
    let accessible: HashSet<String> =
        crate::catalog::list_connections(&state, &user.id).await?.into_iter().map(|c| c.id).collect();
    let imported = state
        .db
        .call(move |c| {
            c.transaction(|tx| {
                let mut n = 0usize;
                for e in &entries {
                    // Idempotent: an entry imported twice is kept once.
                    let exists = tx
                        .query_opt(
                            "SELECT 1 FROM query_history WHERE user_id = ? AND executed_at = ? AND sql = ?",
                            params![user.id.as_str(), e.executed_at.as_str(), e.sql.as_str()],
                            |_| Ok(()),
                        )?
                        .is_some();
                    if exists {
                        continue;
                    }
                    let conn = e.connection_id.clone().filter(|id| accessible.contains(id));
                    tx.execute(
                        "INSERT INTO query_history (id, user_id, connection_id, connection_name, sql, status, duration_ms, source, executed_at) \
                         VALUES (?, ?, ?, (SELECT name FROM connections WHERE id = ?), ?, 'success', ?, 'import', ?)",
                        params![
                            uuid::Uuid::new_v4().to_string(),
                            user.id.as_str(),
                            conn.clone(),
                            conn,
                            e.sql.as_str(),
                            e.duration_ms,
                            e.executed_at.as_str()
                        ],
                    )?;
                    n += 1;
                }
                prune(tx, &user.id, limit)?;
                Ok(n)
            })
        })
        .await?;
    Ok(Json(json!({ "imported": imported })).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncates_on_char_boundaries() {
        assert_eq!(truncate_utf8("abc", 10), "abc");
        assert_eq!(truncate_utf8("aé", 2), "a");
        assert_eq!(truncate_utf8("aéb", 3), "aé");
    }

    #[test]
    fn escapes_like_wildcards() {
        assert_eq!(like_pattern("a%b_c\\"), "%a\\%b\\_c\\\\%");
    }
}
