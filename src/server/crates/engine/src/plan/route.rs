//! `POST /api/v1/query/explain`: runs the driver's structured EXPLAIN on a
//! dedicated session and answers the normalised [`Plan`].

use std::sync::LazyLock;

use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use dblumi_base::{auth::AuthUser, validate::JsonBody, ApiError, AppState};
use dblumi_driver::{
    detect_guardrail, executor::without_trailing_noise, scan::{scan_options_for, split_statements}, DbDriver, DriverError,
    DriverResult, ExecutionResult, Session,
};
use regex::Regex;
use serde_json::{json, Map, Value};

use super::{mssql, mysql, oracle, pg, sqlite, Plan};
use crate::exec;
use crate::query::guardrail_response;
use crate::type_error;
use crate::zod::Zod;

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/v1/query/explain", post(explain))
}

/// Drivers with a visual plan.
pub fn supports(driver: DbDriver) -> bool {
    matches!(driver, DbDriver::Postgresql | DbDriver::Mysql | DbDriver::Sqlite | DbDriver::Mssql | DbDriver::Oracle)
}

/// Drivers whose plan can be ANALYZEd (the statement is executed).
pub fn supports_analyze(driver: DbDriver) -> bool {
    matches!(driver, DbDriver::Postgresql | DbDriver::Mysql)
}

static LEADING_EXPLAIN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?is)^\s*EXPLAIN\b(?:\s*\([^)]*\)|\s+(?:ANALYZE|ANALYSE|VERBOSE|QUERY\s+PLAN|FORMAT\s*=\s*\w+|PLAN(?:\s+SET\s+STATEMENT_ID\s*=\s*'[^']*')?\s+FOR)\b)*\s*",
    )
    .unwrap()
});

/// The statement without an EXPLAIN prefix the user may have typed.
pub fn strip_explain(sql: &str) -> &str {
    match LEADING_EXPLAIN.find(sql) {
        Some(m) => &sql[m.end()..],
        None => sql,
    }
}

fn error(status: u16, err: &DriverError) -> Response {
    let mut body = Map::new();
    body.insert("type".into(), json!("error"));
    body.insert("message".into(), json!(err.message_or("Plan d'exécution indisponible.")));
    if let Some(detail) = err.detail.as_deref().filter(|d| !d.is_empty()) {
        body.insert("detail".into(), json!(detail));
    }
    (StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST), Json(Value::Object(body))).into_response()
}

async fn explain(State(state): State<AppState>, user: AuthUser, JsonBody(body): JsonBody) -> Result<Response, ApiError> {
    let mut z = Zod::new(&body);
    let connection_id = z.uuid("connectionId");
    let sql = z.string("sql", Some(1), Some(100_000));
    let analyze = z.opt_bool("analyze").unwrap_or(false);
    let force = z.opt_bool("force").unwrap_or(false);
    let database = z.opt_string("database", None, None);
    z.finish()?;
    let (connection_id, sql) = (connection_id.unwrap_or_default(), sql.unwrap_or_default());

    let conn = match exec::resolve_in(&state, &connection_id, &user.id, database).await {
        Ok(c) => c,
        Err(_) => return Ok(type_error(404, "Connexion introuvable ou non autorisée.")),
    };
    let driver = conn.driver();
    if !supports(driver) {
        return Ok(type_error(400, &format!("Plan visuel non disponible pour {}.", driver.label())));
    }
    if analyze && !supports_analyze(driver) {
        return Ok(type_error(400, "ANALYZE n'est disponible que pour PostgreSQL et MySQL."));
    }
    let statements = split_statements(&sql, scan_options_for(Some(driver)));
    let [statement] = statements.as_slice() else {
        return Ok(type_error(400, "Sélectionnez une seule instruction à expliquer."));
    };
    let target = without_trailing_noise(strip_explain(&statement.text), driver);
    if target.is_empty() {
        return Ok(type_error(400, "Aucune instruction à expliquer."));
    }
    if analyze {
        // ANALYZE executes the statement: same confirmation as running it.
        let guardrail = detect_guardrail(&target, Some(driver));
        if guardrail.level > 0 && !force {
            let message = guardrail.message.clone();
            return Ok(guardrail_response(&guardrail, message, None, "Renvoyer avec { force: true } pour confirmer."));
        }
    }

    let outcome = async {
        let pool = exec::pool_of(&state, &conn).await?;
        let mut session = pool.session().await?;
        let result = run_plan(session.as_mut(), driver, &target, analyze).await;
        // SHOWPLAN / PLAN_TABLE leave session state behind; errors may too.
        let discard = result.is_err() || matches!(driver, DbDriver::Mssql | DbDriver::Oracle);
        session.close(discard).await;
        result
    }
    .await;
    match outcome {
        Ok(plan) => Ok(Json(plan).into_response()),
        Err(e) => {
            log::warn!("Explain error (connectionId {}): {}", conn.id, e);
            Ok(error(400, &e))
        }
    }
}

/// First column of the first row.
fn first_cell(result: &ExecutionResult) -> Option<Value> {
    let row = result.rows.first()?;
    match result.columns.first() {
        Some(col) => row.get(&col.name).cloned(),
        None => row.values().next().cloned(),
    }
}

fn parsed(r: Result<Plan, String>) -> DriverResult<Plan> {
    r.map_err(DriverError::new)
}

fn cell_text(result: &ExecutionResult) -> DriverResult<String> {
    match first_cell(result) {
        Some(Value::String(s)) => Ok(s),
        Some(Value::Null) | None => Err(DriverError::new("La base n'a renvoyé aucun plan.")),
        Some(other) => Ok(other.to_string()),
    }
}

/// Runs `inner` between BEGIN and ROLLBACK: ANALYZE of a write changes nothing.
async fn rolled_back(session: &mut dyn Session, begin: &str, sql: &str) -> DriverResult<ExecutionResult> {
    session.query(begin, &[]).await?;
    let result = session.query(sql, &[]).await;
    let rollback = session.query("ROLLBACK", &[]).await;
    let result = result?;
    rollback?;
    Ok(result)
}

async fn run_plan(session: &mut dyn Session, driver: DbDriver, sql: &str, analyze: bool) -> DriverResult<Plan> {
    match driver {
        DbDriver::Postgresql => {
            let result = if analyze {
                rolled_back(session, "BEGIN", &format!("EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON) {sql}")).await?
            } else {
                session.query(&format!("EXPLAIN (FORMAT JSON) {sql}"), &[]).await?
            };
            let cell = first_cell(&result).ok_or_else(|| DriverError::new("La base n'a renvoyé aucun plan."))?;
            parsed(pg::parse(&cell, analyze))
        }
        DbDriver::Mysql => {
            if analyze {
                let result = rolled_back(session, "START TRANSACTION", &format!("EXPLAIN ANALYZE {sql}")).await?;
                parsed(mysql::parse_tree(&cell_text(&result)?, true))
            } else {
                let result = session.query(&format!("EXPLAIN FORMAT=JSON {sql}"), &[]).await?;
                parsed(mysql::parse_json(&Value::String(cell_text(&result)?)))
            }
        }
        DbDriver::Sqlite => {
            let result = session.query(&format!("EXPLAIN QUERY PLAN {sql}"), &[]).await?;
            parsed(sqlite::parse(&sqlite::rows_of(&result.rows)))
        }
        DbDriver::Mssql => {
            // SHOWPLAN_XML must be alone in its batch; the statement is then compiled, not run.
            session.query("SET SHOWPLAN_XML ON", &[]).await?;
            let result = session.query(sql, &[]).await;
            let off = session.query("SET SHOWPLAN_XML OFF", &[]).await;
            let xml = cell_text(&result?)?;
            off?;
            parsed(mssql::parse(&xml))
        }
        DbDriver::Oracle => {
            let id = format!("dblumi_{}", &uuid::Uuid::new_v4().simple().to_string()[..20]);
            session.query(&format!("EXPLAIN PLAN SET STATEMENT_ID = '{id}' FOR {sql}"), &[]).await?;
            let result = session.query(oracle::PLAN_TABLE_SQL, &[json!(id)]).await;
            let _ = session.query("DELETE FROM plan_table WHERE statement_id = :1", &[json!(id)]).await;
            parsed(oracle::parse(&result?.rows))
        }
        other => Err(DriverError::unsupported("Plan visuel", other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_a_typed_explain_prefix() {
        assert_eq!(strip_explain("SELECT 1"), "SELECT 1");
        assert_eq!(strip_explain("EXPLAIN SELECT 1"), "SELECT 1");
        assert_eq!(strip_explain("explain analyze verbose select 1"), "select 1");
        assert_eq!(strip_explain("EXPLAIN (ANALYZE, FORMAT JSON) SELECT 1"), "SELECT 1");
        assert_eq!(strip_explain("EXPLAIN FORMAT=JSON SELECT 1"), "SELECT 1");
        assert_eq!(strip_explain("EXPLAIN QUERY PLAN SELECT 1"), "SELECT 1");
        assert_eq!(strip_explain("EXPLAIN PLAN FOR SELECT 1 FROM dual"), "SELECT 1 FROM dual");
        assert_eq!(strip_explain("EXPLAIN PLAN SET STATEMENT_ID = 'x' FOR SELECT 1 FROM dual"), "SELECT 1 FROM dual");
        assert_eq!(strip_explain("EXPLAINED"), "EXPLAINED");
    }
}
