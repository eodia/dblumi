//! `POST /api/v1/compare/apply`: runs the statements of a generated (and
//! reviewed) migration script on the target, with the rights the user has to
//! write on it.
//!
//! `{ target, statements, mode, confirm? }` → `{ mode, transactional,
//! committed, rolledBack, results: [{ index, ok, durationMs, rowsAffected?,
//! error? }], stoppedAt?, durationMs }`.
//!
//! - `transaction`: one transaction, rolled back at the first error
//!   (PostgreSQL, SQLite, SQL Server: their DDL is transactional);
//! - `sequential`: one statement after the other, each committed, stopping at
//!   the first error (MySQL/MariaDB and Oracle commit DDL implicitly);
//! - `dry_run`: like `transaction`, always rolled back.
//!
//! A statement error is not an HTTP error: the response tells which one
//! failed and what was applied.

use std::time::{Duration, Instant};

use axum::extract::{DefaultBodyLimit, State};
use axum::routing::{post, MethodRouter};
use axum::Json;
use dblumi_base::{auth::AuthUser, validate::JsonBody, ApiError, AppState};
use dblumi_engine::dblumi_driver::{DbDriver, DriverError, Session};
use dblumi_engine::history::{self, HistoryEntry, HistoryStatus};
use dblumi_engine::{pool_of, ResolvedConnection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{non_empty, parse, resolve, supports, SideSpec};

/// Statements accepted by one run.
pub const MAX_STATEMENTS: usize = 5_000;
/// Text of one statement (a data script inserts rows one by one).
pub const MAX_STATEMENT_BYTES: usize = 1024 * 1024;
/// Request body of a run (the whole script).
const MAX_BODY_BYTES: usize = 64 * 1024 * 1024;
/// Longest a single statement may run (an index build on a big table).
const STATEMENT_TIMEOUT: Duration = Duration::from_secs(15 * 60);

pub(crate) fn route() -> MethodRouter<AppState> {
    post(apply).layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Transaction,
    Sequential,
    DryRun,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApplyRequest {
    target: SideSpec,
    statements: Vec<String>,
    mode: Mode,
    #[serde(default)]
    confirm: Option<String>,
}

/// DDL runs inside a transaction (and can be rolled back) on these drivers.
pub fn transactional(driver: DbDriver) -> bool {
    matches!(driver, DbDriver::Postgresql | DbDriver::Sqlite | DbDriver::Mssql)
}

fn begin_sql(driver: DbDriver) -> &'static str {
    if driver == DbDriver::Mssql { "BEGIN TRANSACTION" } else { "BEGIN" }
}

fn commit_sql(driver: DbDriver) -> &'static str {
    if driver == DbDriver::Mssql { "COMMIT TRANSACTION" } else { "COMMIT" }
}

fn rollback_sql(driver: DbDriver) -> &'static str {
    if driver == DbDriver::Mssql { "ROLLBACK TRANSACTION" } else { "ROLLBACK" }
}

/// `FORBIDDEN` (the permission checks) → 403, anything else → 400.
fn driver_failure(err: DriverError) -> ApiError {
    let status = if err.code.as_deref() == Some("FORBIDDEN") { 403 } else { 400 };
    ApiError::new(status, err.message_or("Erreur de la base de données."))
}

/// Why `statements` cannot be run at all (checked before touching the target).
fn check_statements(statements: &[String]) -> Result<(), ApiError> {
    if statements.is_empty() {
        return Err(ApiError::new(400, "Aucune instruction à exécuter."));
    }
    if statements.len() > MAX_STATEMENTS {
        return Err(ApiError::new(400, format!("{MAX_STATEMENTS} instructions au plus par exécution.")));
    }
    for (i, sql) in statements.iter().enumerate() {
        if sql.trim().is_empty() {
            return Err(ApiError::new(400, format!("Instruction {} : vide.", i + 1)));
        }
        if sql.len() > MAX_STATEMENT_BYTES {
            return Err(ApiError::new(400, format!("Instruction {} : trop longue (1 Mo au plus).", i + 1)));
        }
    }
    Ok(())
}

/// A production connection needs the database (or connection) name typed back.
fn check_confirmation(environment: Option<&str>, names: &[String], confirm: Option<&str>) -> Result<(), ApiError> {
    if !environment.is_some_and(|e| e.trim().eq_ignore_ascii_case("prod")) {
        return Ok(());
    }
    let typed = confirm.map(str::trim).unwrap_or_default();
    if !typed.is_empty() && names.iter().any(|n| n == typed) {
        return Ok(());
    }
    let expected = names.first().map(String::as_str).unwrap_or_default();
    Err(ApiError::new(400, format!("Connexion de production : saisissez « {expected} » pour confirmer la migration.")))
}

/// The outcome of one statement.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatementResult {
    pub index: usize,
    pub ok: bool,
    pub duration_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rows_affected: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyOutcome {
    pub mode: Mode,
    pub transactional: bool,
    pub committed: bool,
    pub rolled_back: bool,
    pub results: Vec<StatementResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stopped_at: Option<usize>,
    pub duration_ms: u64,
}

fn millis(started: Instant) -> u64 {
    started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64
}

fn error_text(err: &DriverError) -> String {
    let message = err.message_or("Erreur de la base de données.");
    match err.detail.as_deref().map(str::trim).filter(|d| !d.is_empty() && !message.contains(*d)) {
        Some(detail) => format!("{message} ({detail})"),
        None => message,
    }
}

fn is_dml(sql: &str) -> bool {
    let head: String = sql.trim_start().chars().take(7).collect::<String>().to_ascii_lowercase();
    ["insert", "update", "delete", "merge"].iter().any(|k| head.starts_with(k))
}

async fn run_one(session: &mut dyn Session, sql: &str) -> Result<u64, String> {
    match tokio::time::timeout(STATEMENT_TIMEOUT, session.query(sql, &[])).await {
        Ok(Ok(result)) => Ok(result.row_count),
        Ok(Err(e)) => Err(error_text(&e)),
        Err(_) => Err(format!("Délai dépassé ({} min).", STATEMENT_TIMEOUT.as_secs() / 60)),
    }
}

/// Runs the statements on one session; `Err` only when nothing could start
/// (the transaction itself refused).
pub async fn execute(session: &mut dyn Session, driver: DbDriver, statements: &[String], mode: Mode) -> Result<ApplyOutcome, String> {
    let started = Instant::now();
    let in_transaction = mode != Mode::Sequential;
    // Oracle sessions do not autocommit; a MySQL one may not either.
    let commit_each = mode == Mode::Sequential && matches!(driver, DbDriver::Oracle | DbDriver::Mysql);
    if in_transaction {
        run_one(session, begin_sql(driver)).await?;
    }
    let mut results = Vec::with_capacity(statements.len());
    let mut stopped_at = None;
    for (index, sql) in statements.iter().enumerate() {
        let t = Instant::now();
        let mut outcome = run_one(session, sql.trim()).await;
        if commit_each {
            outcome = match outcome {
                Ok(rows) => run_one(session, commit_sql(driver)).await.map(|_| rows),
                Err(e) => {
                    let _ = run_one(session, rollback_sql(driver)).await;
                    Err(e)
                }
            };
        }
        match outcome {
            Ok(rows) => {
                // DDL row counts are meaningless (SQLite repeats the last DML count).
                let rows_affected = is_dml(sql).then_some(rows);
                results.push(StatementResult { index, ok: true, duration_ms: millis(t), rows_affected, error: None })
            }
            Err(error) => {
                results.push(StatementResult { index, ok: false, duration_ms: millis(t), rows_affected: None, error: Some(error) });
                stopped_at = Some(index);
                break;
            }
        }
    }
    let (mut committed, mut rolled_back) = (false, false);
    if in_transaction {
        if stopped_at.is_none() && mode == Mode::Transaction {
            match run_one(session, commit_sql(driver)).await {
                Ok(_) => committed = true,
                Err(error) => {
                    // The commit itself failed (a deferred constraint): nothing was applied.
                    let index = statements.len().saturating_sub(1);
                    if let Some(last) = results.last_mut() {
                        last.ok = false;
                        last.error = Some(format!("COMMIT : {error}"));
                    }
                    stopped_at = Some(index);
                    let _ = run_one(session, rollback_sql(driver)).await;
                    rolled_back = true;
                }
            }
        } else {
            // A failed statement may already have ended the transaction (SQLite): ignored.
            let _ = run_one(session, rollback_sql(driver)).await;
            rolled_back = true;
        }
    } else {
        committed = results.iter().any(|r| r.ok);
    }
    Ok(ApplyOutcome { mode, transactional: in_transaction, committed, rolled_back, results, stopped_at, duration_ms: millis(started) })
}

/// One history entry for the whole run (not one per statement: a data
/// migration would push everything else out of the user's history).
fn history_entry(user_id: &str, conn: &ResolvedConnection, statements: &[String], outcome: &ApplyOutcome) -> HistoryEntry {
    let mut sql = String::new();
    for s in statements.iter().take(outcome.results.len()) {
        if sql.len() > history::MAX_SQL_BYTES {
            break;
        }
        sql.push_str(s.trim());
        sql.push_str(";\n");
    }
    let failed = outcome.stopped_at.and_then(|i| outcome.results.get(i).map(|r| (i, r)));
    let status = match (failed, outcome.committed) {
        (Some(_), _) => HistoryStatus::Error,
        // A dry run: everything ran, nothing was kept.
        (None, false) => HistoryStatus::Cancelled,
        (None, true) => HistoryStatus::Success,
    };
    HistoryEntry {
        user_id: user_id.to_string(),
        connection_id: conn.id.clone(),
        database: conn.target(),
        sql,
        status,
        error: failed.map(|(i, r)| format!("Instruction {} : {}", i + 1, r.error.clone().unwrap_or_default())),
        duration_ms: outcome.duration_ms,
        row_count: Some(outcome.results.iter().filter_map(|r| r.rows_affected).sum()),
        source: if outcome.mode == Mode::DryRun { "migration_test" } else { "migration" },
    }
}

async fn apply(State(state): State<AppState>, user: AuthUser, JsonBody(body): JsonBody) -> Result<Json<Value>, ApiError> {
    let req: ApplyRequest = parse(body)?;
    check_statements(&req.statements)?;
    let conn = resolve(&state, &user, &req.target).await?;
    let driver = conn.driver();
    if !supports(driver) {
        return Err(ApiError::new(400, format!("Migration non supportée pour {}.", driver.label())));
    }
    if req.mode != Mode::Sequential && !transactional(driver) {
        return Err(ApiError::new(
            400,
            format!("{} valide chaque modification de structure aussitôt : utilisez l’exécution séquentielle.", driver.label()),
        ));
    }
    if conn.access.read_only() {
        return Err(ApiError::new(403, "Connexion en lecture seule : vous ne pouvez pas y exécuter de migration."));
    }
    let view = dblumi_engine::get_connection(&state, &conn.id, &user.id)
        .await
        .map_err(|_| ApiError::new(404, "Connexion introuvable ou non autorisée."))?;
    let mut names: Vec<String> = non_empty(&req.target.database).or_else(|| conn.target()).into_iter().collect();
    names.push(view.name.clone());
    check_confirmation(view.environment.as_deref(), &names, req.confirm.as_deref())?;

    let pool = pool_of(&state, &conn).await.map_err(driver_failure)?;
    let statements = req.statements;
    let mode = req.mode;
    // Spawned: a client going away must not cut a transaction in the middle.
    let task = tokio::spawn(async move {
        let mut session = pool.session().await.map_err(driver_failure)?;
        let outcome = execute(session.as_mut(), driver, &statements, mode).await;
        let discard = !matches!(&outcome, Ok(o) if o.stopped_at.is_none());
        session.close(discard).await;
        let outcome = outcome.map_err(|e| ApiError::new(400, e))?;
        Ok::<_, ApiError>((outcome, statements))
    });
    let (outcome, statements) = task.await.map_err(|e| ApiError::new(500, format!("Migration interrompue : {e}")))??;

    log::info!(
        "Migration ({:?}) on connection {} by user {}: {}/{} statements, committed: {}",
        outcome.mode,
        conn.id,
        user.id,
        outcome.results.iter().filter(|r| r.ok).count(),
        statements.len(),
        outcome.committed
    );
    history::record(&state, history_entry(&user.id, &conn, &statements, &outcome));
    Ok(Json(json!(outcome)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_needs_the_name_typed_back() {
        let names = vec!["shop".to_string(), "Shop (prod)".to_string()];
        assert!(check_confirmation(None, &names, None).is_ok());
        assert!(check_confirmation(Some("dev"), &names, None).is_ok());
        assert!(check_confirmation(Some("PROD"), &names, None).is_err());
        assert!(check_confirmation(Some("prod"), &names, Some("shopx")).is_err());
        assert!(check_confirmation(Some("prod"), &names, Some(" shop ")).is_ok());
        assert!(check_confirmation(Some("prod"), &names, Some("Shop (prod)")).is_ok());
    }

    #[test]
    fn statements_are_bounded() {
        assert!(check_statements(&[]).is_err());
        assert!(check_statements(&["SELECT 1".into(), "  ".into()]).is_err());
        assert!(check_statements(&vec!["SELECT 1".to_string(); MAX_STATEMENTS + 1]).is_err());
        assert!(check_statements(&["SELECT 1".into()]).is_ok());
    }
}
