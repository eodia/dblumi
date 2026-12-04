//! Schema and data comparison between two connections of the same driver
//! (PostgreSQL, MySQL, SQL Server, Oracle, SQLite), like the structure / data
//! synchronization of desktop clients. The compare routes only read; the
//! generated statements are run on the target by `/compare/apply` (see
//! [`apply`]) with the user's write rights, or opened in an editor tab.
//!
//! `POST /api/v1/compare/schema` `{source, target, options}` → `{diff, script, statements}`
//! `POST /api/v1/compare/data` `{source, target, tables, options}` → `{tables, script, statements}`
//! `POST /api/v1/compare/apply` `{target, statements, mode, confirm?}` → `{results, …}`
//! where a side is `{connectionId, database?, schema?}`.

pub mod apply;
pub mod data;
pub mod diff;
pub mod introspect;
pub mod model;
pub mod script;

use std::sync::Arc;

use axum::{extract::State, routing::post, Json, Router};
use dblumi_base::{auth::AuthUser, validate::JsonBody, ApiError, AppState};
use dblumi_engine::dblumi_driver::{DbDriver, DriverError, DriverPool};
use dblumi_engine::{pool_of, resolve_in, ResolvedConnection};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::data::{DataOptions, TableData};
use crate::model::Snapshot;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/compare/schema", post(compare_schema))
        .route("/api/v1/compare/data", post(compare_data))
        .route("/api/v1/compare/apply", apply::route())
}

pub fn supports(driver: DbDriver) -> bool {
    matches!(driver, DbDriver::Postgresql | DbDriver::Mysql | DbDriver::Mssql | DbDriver::Oracle | DbDriver::Sqlite)
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SideSpec {
    connection_id: String,
    #[serde(default)]
    database: Option<String>,
    #[serde(default)]
    schema: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct SchemaOptions {
    include_drops: bool,
    include_views: Option<bool>,
    /// The objects to migrate (`name` or `schema.name`); absent = all.
    objects: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SchemaRequest {
    source: SideSpec,
    target: SideSpec,
    #[serde(default)]
    options: SchemaOptions,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct DataRequestOptions {
    max_rows: Option<usize>,
    sample_size: Option<usize>,
    chunk_size: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DataRequest {
    source: SideSpec,
    target: SideSpec,
    tables: Vec<String>,
    #[serde(default)]
    options: DataRequestOptions,
}

fn parse<T: serde::de::DeserializeOwned>(body: Value) -> Result<T, ApiError> {
    serde_json::from_value(body).map_err(|e| ApiError::new(400, format!("Requête invalide : {e}")))
}

fn driver_error(err: DriverError) -> ApiError {
    ApiError::new(400, err.message_or("Erreur de la base de données."))
}

fn non_empty(s: &Option<String>) -> Option<String> {
    s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

/// One side, resolved and read.
struct Side {
    pool: Arc<dyn DriverPool>,
    snapshot: Snapshot,
}

async fn resolve(state: &AppState, user: &AuthUser, spec: &SideSpec) -> Result<ResolvedConnection, ApiError> {
    resolve_in(state, &spec.connection_id, &user.id, non_empty(&spec.database))
        .await
        .map_err(|_| ApiError::new(404, "Connexion introuvable ou non autorisée."))
}

/// Resolves both sides (the user's own connections only) and checks they can be compared.
async fn resolve_pair(
    state: &AppState,
    user: &AuthUser,
    source: &SideSpec,
    target: &SideSpec,
) -> Result<(ResolvedConnection, ResolvedConnection, DbDriver), ApiError> {
    let s = resolve(state, user, source).await?;
    let t = resolve(state, user, target).await?;
    let driver = s.driver();
    if t.driver() != driver {
        return Err(ApiError::new(400, "La source et la cible doivent utiliser le même type de base de données."));
    }
    if !supports(driver) {
        return Err(ApiError::new(400, format!("Comparaison non supportée pour {}.", driver.label())));
    }
    Ok((s, t, driver))
}

/// Reads the schema of a side, on a session closed before the other side is
/// read (both sides may share a single-connection SQLite pool).
async fn read_side(state: &AppState, conn: &ResolvedConnection, spec: &SideSpec) -> Result<Side, ApiError> {
    let driver = conn.driver();
    let pool = pool_of(state, conn).await.map_err(driver_error)?;
    let mut session = pool.session().await.map_err(driver_error)?;
    let database = non_empty(&spec.database).or_else(|| conn.target());
    let result = async {
        let schema = match non_empty(&spec.schema) {
            Some(s) => s,
            None => introspect::default_schema(session.as_mut(), driver, database.as_deref()).await?,
        };
        introspect::snapshot(session.as_mut(), driver, &schema).await
    }
    .await;
    session.close(result.is_err()).await;
    let snapshot = result.map_err(driver_error)?;
    Ok(Side { pool, snapshot })
}

async fn compare_schema(State(state): State<AppState>, user: AuthUser, JsonBody(body): JsonBody) -> Result<Json<Value>, ApiError> {
    let req: SchemaRequest = parse(body)?;
    let (s, t, driver) = resolve_pair(&state, &user, &req.source, &req.target).await?;
    let source = read_side(&state, &s, &req.source).await?;
    let target = read_side(&state, &t, &req.target).await?;
    let include_views = req.options.include_views.unwrap_or(true);
    // The source as if it lived in the target schema: its qualified references
    // to its own objects do not count as differences nor leak into the script.
    let retargeted = source.snapshot.retargeted(driver, &target.snapshot.schema);
    let diff = diff::diff(driver, &retargeted, &target.snapshot, include_views);
    let options = script::ScriptOptions { include_drops: req.options.include_drops, objects: req.options.objects };
    let migration = script::generate(driver, &retargeted, &target.snapshot, &diff, &options);
    Ok(Json(json!({
        "driver": driver,
        "sourceSchema": source.snapshot.schema,
        "targetSchema": target.snapshot.schema,
        "diff": diff,
        "script": migration.script,
        "statements": migration.statements,
    })))
}

async fn compare_data(State(state): State<AppState>, user: AuthUser, JsonBody(body): JsonBody) -> Result<Json<Value>, ApiError> {
    let req: DataRequest = parse(body)?;
    let mut names: Vec<String> = Vec::new();
    for name in req.tables.iter().map(|n| n.trim()).filter(|n| !n.is_empty()) {
        if !names.iter().any(|n| n == name) {
            names.push(name.to_string());
        }
    }
    if names.is_empty() {
        return Err(ApiError::new(400, "Choisissez au moins une table."));
    }
    if names.len() > 500 {
        return Err(ApiError::new(400, "500 tables au plus par comparaison."));
    }
    let defaults = DataOptions::default();
    let options = DataOptions {
        max_rows: req.options.max_rows.unwrap_or(defaults.max_rows).clamp(1, data::MAX_ROWS_LIMIT),
        sample_size: req.options.sample_size.unwrap_or(defaults.sample_size).min(1_000),
        chunk_size: req.options.chunk_size.unwrap_or(defaults.chunk_size).clamp(1, 50_000),
    };

    let (s, t, driver) = resolve_pair(&state, &user, &req.source, &req.target).await?;
    let source = read_side(&state, &s, &req.source).await?;
    let target = read_side(&state, &t, &req.target).await?;

    let mut results: Vec<(TableData, data::Changes)> = Vec::new();
    for name in &names {
        let plan = match data::plan_table(&source.snapshot, &target.snapshot, name) {
            Ok(plan) => plan,
            Err(message) => {
                results.push((TableData::error(name, message), data::Changes::default()));
                continue;
            }
        };
        let outcome = data::compare_table(
            source.pool.as_ref(),
            target.pool.as_ref(),
            driver,
            &source.snapshot.schema,
            &target.snapshot.schema,
            &plan,
            &options,
        )
        .await;
        match outcome {
            Ok(result) => results.push(result),
            Err(err) => {
                log::warn!("Data comparison of {name} failed: {err}");
                results.push((TableData::error(name, err.message_or("Erreur de la base de données.")), data::Changes::default()));
            }
        }
    }
    let migration = data::sync(driver, &target.snapshot, &results);
    let tables: Vec<&TableData> = results.iter().map(|(d, _)| d).collect();
    Ok(Json(json!({
        "driver": driver,
        "sourceSchema": source.snapshot.schema,
        "targetSchema": target.snapshot.schema,
        "maxRows": options.max_rows,
        "tables": tables,
        "script": migration.script,
        "statements": migration.statements,
    })))
}
