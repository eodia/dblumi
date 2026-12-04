//! `POST /api/v1/transfer/ai-generate` (SSE: `progress`, `done`, `error`) and
//! `POST /api/v1/transfer/ai-generate/insert`.
#![allow(clippy::result_large_err)]

use axum::{
    extract::State,
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use dblumi_base::{auth::AuthUser, validate::JsonBody, ApiError, AppState};
use dblumi_copilot::provider::Provider;
use dblumi_engine::dblumi_driver::{
    async_trait, quote_ident, quote_table, DbDriver, DriverPool, DriverResult, SchemaItemType,
};
use dblumi_engine::{fetch_schema, pool_of, resolve_in, run_sql, sse_response, type_error, ResolvedConnection};
use serde_json::{json, Value};

use crate::ai_generate::{generate, insert_script, insert_statements, rows_from_client, spec_from_schema, RowModel, TableSpec, MAX_ROWS};
use crate::zod::{at, Seg, Zod};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/transfer/ai-generate", post(generate_rows))
        .route("/api/v1/transfer/ai-generate/insert", post(insert_rows))
}

/// Room for ~25 rows of a wide table.
const MAX_TOKENS: u32 = 8000;

struct AiModel(Provider);

#[async_trait]
impl RowModel for AiModel {
    async fn complete(&self, system: &str, user: &str) -> Result<String, String> {
        let messages = [("user".to_string(), user.to_string())];
        self.0.complete_with_max_tokens(system, &messages, MAX_TOKENS).await.map_err(|e| e.0)
    }
}

struct Target {
    connection_id: String,
    database: Option<String>,
    table: String,
}

fn parse_target(z: &mut Zod, obj: &serde_json::Map<String, Value>) -> Target {
    let key = |k: &'static str| vec![Seg::Key(k)];
    let connection_id = z.uuid(&key("connectionId"), obj.get("connectionId"));
    let table = z.string(&key("table"), obj.get("table"), Some(1), Some(500));
    Target {
        connection_id: connection_id.unwrap_or_default(),
        database: obj.get("database").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned),
        table: table.unwrap_or_default(),
    }
}

fn parse_columns(z: &mut Zod, obj: &serde_json::Map<String, Value>) -> Option<Vec<String>> {
    let path = vec![Seg::Key("columns")];
    let items = z.array(&path, obj.get("columns"), Some(1), Some(500))?;
    Some(
        items
            .iter()
            .enumerate()
            .filter_map(|(i, v)| z.string(&at(&path, Seg::Index(i)), Some(v), Some(1), Some(500)))
            .collect(),
    )
}

async fn connect(state: &AppState, user: &AuthUser, target: &Target) -> Result<ResolvedConnection, Response> {
    let Ok(conn) = resolve_in(state, &target.connection_id, &user.id, target.database.clone()).await else {
        return Err(type_error(404, "Connexion introuvable ou non autorisée."));
    };
    if !conn.driver().is_sql() {
        return Err(type_error(400, &format!("Génération de données non supportée pour {}.", conn.driver().label())));
    }
    Ok(conn)
}

fn first_cell(row: &serde_json::Map<String, Value>) -> Value {
    row.values().next().cloned().unwrap_or(Value::Null)
}

fn shorten(v: Value) -> Value {
    match v {
        Value::String(s) if s.chars().count() > 100 => Value::from(format!("{}…", s.chars().take(100).collect::<String>())),
        other => other,
    }
}

/// The spec of `table` with its live context: sample rows, existing unique
/// values and the referenced keys.
async fn load_spec(state: &AppState, conn: &ResolvedConnection, table: &str, columns: Option<&[String]>) -> Result<TableSpec, Response> {
    let driver = conn.driver();
    let schema = fetch_schema(state, conn).await.map_err(|e| type_error(400, &e.message_or("Connection failed")))?;
    let Some(item) = schema
        .tables
        .iter()
        .find(|t| t.name == table && t.kind == SchemaItemType::Table)
    else {
        return Err(type_error(404, "Table introuvable."));
    };
    if let Some(list) = columns {
        if let Some(missing) = list.iter().find(|n| !item.columns.iter().any(|c| &c.name == *n)) {
            return Err(type_error(400, &format!("Colonne inconnue : {missing}.")));
        }
    }
    let mut spec = spec_from_schema(driver, item, columns);
    if spec.columns.is_empty() {
        return Err(type_error(400, "Aucune colonne à remplir."));
    }
    let pool = pool_of(state, conn).await.map_err(|e| type_error(400, &e.message_or("Connection failed")))?;
    let target = conn.target();
    let quoted = quote_table(driver, table);
    if let Ok(res) = run_sql(pool.as_ref(), &format!("SELECT * FROM {quoted}"), 3, target.clone()).await {
        spec.sample_rows = res
            .rows
            .into_iter()
            .map(|r| r.into_iter().map(|(k, v)| (k, shorten(v))).collect())
            .collect();
    }
    for c in spec.columns.iter_mut() {
        if c.unique {
            let sql = format!("SELECT {} FROM {quoted}", quote_ident(driver, &c.name));
            if let Ok(res) = run_sql(pool.as_ref(), &sql, 5000, target.clone()).await {
                c.existing = res.rows.iter().map(first_cell).filter(|v| !v.is_null()).map(|v| match v {
                    Value::String(s) => s,
                    other => other.to_string(),
                }).collect();
            }
        }
        if let Some((ref_table, ref_column)) = c.references.clone() {
            let sql = format!(
                "SELECT DISTINCT {col} FROM {} WHERE {col} IS NOT NULL",
                quote_table(driver, &ref_table),
                col = quote_ident(driver, &ref_column)
            );
            if let Ok(res) = run_sql(pool.as_ref(), &sql, 200, target.clone()).await {
                c.fk_values = res.rows.iter().map(first_cell).filter(|v| !v.is_null()).collect();
            }
        }
    }
    Ok(spec)
}

async fn generate_rows(State(state): State<AppState>, user: AuthUser, JsonBody(body): JsonBody) -> Result<Response, ApiError> {
    let mut z = Zod::new();
    let root: &[Seg] = &[];
    let Some(obj) = z.object(root, Some(&body)) else {
        z.finish()?;
        unreachable!();
    };
    let target = parse_target(&mut z, obj);
    let columns = if obj.get("columns").is_some() { parse_columns(&mut z, obj) } else { None };
    let instructions =
        z.string(&[Seg::Key("instructions")], obj.get("instructions").or(Some(&Value::from(""))), None, Some(2000));
    let use_ai = z.boolean_or(&[Seg::Key("useAi")], obj.get("useAi"), true).unwrap_or(true);
    let row_count = obj.get("rowCount").and_then(Value::as_u64);
    if row_count.is_none() {
        z.invalid_type(&[Seg::Key("rowCount")], "number", obj.get("rowCount"));
    }
    z.finish()?;
    let count = row_count.unwrap_or(0) as usize;
    if !(1..=MAX_ROWS).contains(&count) {
        return Ok(type_error(400, &format!("Le nombre de lignes doit être compris entre 1 et {MAX_ROWS}.")));
    }

    let conn = match connect(&state, &user, &target).await {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let spec = match load_spec(&state, &conn, &target.table, columns.as_deref()).await {
        Ok(s) => s,
        Err(res) => return Ok(res),
    };
    let model = match dblumi_copilot::service::require_ai(&state.config) {
        Ok(settings) if use_ai => Some(AiModel(dblumi_copilot::service::provider_for(&state, &user.id, &settings).await?)),
        _ => None,
    };
    let instructions = instructions.unwrap_or_default();
    let seed = uuid::Uuid::new_v4().as_u128() as u64;

    Ok(sse_response(move |tx| async move {
        let on_progress = |n: usize| tx.send("progress", json!({ "generated": n, "total": count }));
        let ai = model.is_some();
        let result = generate(&spec, count, &instructions, model.as_ref().map(|m| m as &dyn RowModel), seed, &on_progress).await;
        match result {
            Ok(out) => tx.send(
                "done",
                json!({
                    "table": spec.table,
                    "columns": out.columns,
                    "sql": insert_script(&spec, &out.rows),
                    "rows": out.rows,
                    "warnings": out.warnings,
                    "ai": ai,
                }),
            ),
            Err(message) => {
                log::warn!("AI data generation failed: {message}");
                tx.send("error", json!({ "message": message }));
            }
        }
    }))
}

fn transaction_sql(driver: DbDriver) -> (Option<&'static str>, &'static str, &'static str) {
    match driver {
        DbDriver::Mysql => (Some("START TRANSACTION"), "COMMIT", "ROLLBACK"),
        DbDriver::Mssql => (Some("BEGIN TRANSACTION"), "COMMIT TRANSACTION", "ROLLBACK TRANSACTION"),
        DbDriver::Oracle => (None, "COMMIT", "ROLLBACK"),
        _ => (Some("BEGIN"), "COMMIT", "ROLLBACK"),
    }
}

/// The statements in one transaction where the driver has sessions, else
/// one after the other.
async fn execute(pool: &dyn DriverPool, target: Option<String>, statements: &[String]) -> DriverResult<()> {
    let driver = pool.kind();
    let Ok(mut session) = pool.session().await else {
        for sql in statements {
            run_sql(pool, sql, 0, target.clone()).await?;
        }
        return Ok(());
    };
    let (begin, commit, rollback) = transaction_sql(driver);
    let result = async {
        if let Some(begin) = begin {
            session.query(begin, &[]).await?;
        }
        for sql in statements {
            session.query(sql, &[]).await?;
        }
        session.query(commit, &[]).await.map(|_| ())
    }
    .await;
    if result.is_err() {
        let _ = session.query(rollback, &[]).await;
    }
    session.close(result.is_err()).await;
    result
}

async fn insert_rows(State(state): State<AppState>, user: AuthUser, JsonBody(body): JsonBody) -> Result<Response, ApiError> {
    if !user.has(dblumi_base::decide::GENERATE_DATA) {
        return Ok(type_error(403, "Droit insuffisant."));
    }
    let mut z = Zod::new();
    let root: &[Seg] = &[];
    let Some(obj) = z.object(root, Some(&body)) else {
        z.finish()?;
        unreachable!();
    };
    let target = parse_target(&mut z, obj);
    let columns = parse_columns(&mut z, obj);
    let mut rows = Vec::new();
    let path = vec![Seg::Key("rows")];
    if let Some(items) = z.array(&path, obj.get("rows"), Some(1), Some(MAX_ROWS)) {
        for (i, item) in items.iter().enumerate() {
            let row_path = at(&path, Seg::Index(i));
            if let Some(cells) = z.array(&row_path, Some(item), None, Some(500)) {
                for (j, cell) in cells.iter().enumerate() {
                    z.scalar(&at(&row_path, Seg::Index(j)), cell);
                }
                rows.push(cells.clone());
            }
        }
    }
    z.finish()?;
    let columns = columns.unwrap_or_default();

    let conn = match connect(&state, &user, &target).await {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let spec = match load_spec(&state, &conn, &target.table, Some(&columns)).await {
        Ok(s) => s,
        Err(res) => return Ok(res),
    };
    let rows = rows_from_client(&spec, &columns, &rows);
    let statements = insert_statements(&spec, &rows);
    let pool = match pool_of(&state, &conn).await {
        Ok(p) => p,
        Err(err) => return Ok(type_error(400, &err.message_or("Connection failed"))),
    };
    match execute(pool.as_ref(), conn.target(), &statements).await {
        Ok(()) => Ok(Json(json!({ "inserted": rows.len() })).into_response()),
        Err(err) => Ok(type_error(400, &err.message_or("Insert failed"))),
    }
}
