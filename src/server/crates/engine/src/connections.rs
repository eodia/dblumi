//! Port of `routes/connections.ts` (`/api/v1/connections/...`).

use axum::{
    extract::{Path, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use dblumi_base::{auth::AuthUser, params, validate::JsonBody, ApiError, AppState};
use dblumi_driver::{value::js_num, DbDriver};
use regex::Regex;
use serde_json::{json, Value};
use std::sync::LazyLock;
use std::time::Instant;

use crate::catalog::{
    self, connect_context, is_mongo_uri, is_redis_url, normalize_input, CatalogError, ConnectionError, ConnectionInput,
};
use crate::exec::{error_message, live_database_of, ResolvedConnection};
use crate::manager::manager;
use crate::zod::Zod;
use crate::{problem, type_error, DRIVER_NAMES};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/connections", get(list).post(create))
        .route("/api/v1/connections/test-raw", post(test_raw))
        .route("/api/v1/connections/{id}", get(get_one).put(update).delete(delete))
        .route("/api/v1/connections/{id}/test", post(test))
        .route("/api/v1/connections/{id}/schema", get(schema))
        .route("/api/v1/connections/{id}/table-count", post(table_count))
        .route("/api/v1/connections/{id}/function/{name}", get(function))
        .route("/api/v1/connections/{id}/databases", get(databases))
        .route("/api/v1/connections/{id}/switch-database", post(switch_database))
        .route("/api/v1/connections/{id}/create-database", post(create_database))
        .route("/api/v1/connections/{id}/shares", get(get_shares).put(put_shares))
        .route("/api/v1/connections/{id}/stats", get(stats))
        .route("/api/v1/connections/{id}/dump", post(dump))
}

type HandlerResult = Result<Response, ApiError>;

/// `connectionErrorResponse`: refused SQLite path / bad Redis URL → 400, else 404.
fn connection_error(e: CatalogError) -> HandlerResult {
    match e {
        CatalogError::Connection(ConnectionError { code, message }) if code == "FORBIDDEN_PATH" || code == "INVALID_HOST" => {
            Ok(problem(400, &message))
        }
        CatalogError::Connection(e) => Ok(problem(404, &e.message)),
        CatalogError::Api(e) => Err(e),
    }
}

/// `getConnection` errors other than ConnectionError are rethrown (500).
fn not_found_only(e: CatalogError) -> HandlerResult {
    match e {
        CatalogError::Connection(e) => Ok(problem(404, &e.message)),
        CatalogError::Api(e) => Err(e),
    }
}

/// `getPoolOptions`, where the Node routes answer ANY failure with `on_err`.
async fn resolve_or(state: &AppState, id: &str, user: &AuthUser, on_err: impl FnOnce() -> Response) -> Result<ResolvedConnection, Response> {
    crate::exec::resolve(state, id, &user.id).await.map_err(|_| on_err())
}

fn driver_names() -> Vec<&'static str> {
    DRIVER_NAMES.to_vec()
}

/// Fields of the create/update/test-raw schemas.
struct Fields {
    input: ConnectionInput,
}

fn read_fields(z: &mut Zod, required_name: bool, required_driver: bool, port_range: bool, nullable_options: bool) -> Fields {
    let mut input = ConnectionInput::default();
    let names = driver_names();
    if required_name {
        input.name = z.string("name", Some(1), Some(100));
    } else {
        input.name = z.opt_string("name", Some(1), Some(100));
    }
    let driver = if required_driver { z.one_of("driver", &names) } else { z.opt_one_of("driver", &names) };
    input.driver = driver.as_deref().and_then(DbDriver::parse);
    input.host = z.opt_string("host", Some(1), None);
    let port = if port_range { z.opt_int("port", Some(1), Some(65535)) } else { z.opt_int("port", None, None) };
    input.port = port.map(|p| p as i64);
    input.database = z.opt_string("database", None, None);
    input.username = z.opt_string("username", Some(1), None);
    input.password = z.opt_string("password", None, None);
    input.file_path = z.opt_string("filePath", Some(1), None);
    input.ssl = z.opt_bool("ssl");
    input.options = z.opt_record("options", nullable_options);
    Fields { input }
}

/// `refineConnectionFields`: the fields each driver requires.
fn refine(z: &mut Zod, input: &ConnectionInput, port: Option<f64>) {
    let Some(driver) = input.driver else { return };
    if driver == DbDriver::Sqlite {
        if input.file_path.as_deref().unwrap_or("").is_empty() {
            z.custom("filePath", "filePath requis pour SQLite");
        }
        return;
    }
    if input.host.as_deref().unwrap_or("").is_empty() {
        z.custom("host", "host requis");
    }
    let portless = driver == DbDriver::Snowflake
        || (driver == DbDriver::Mongodb && is_mongo_uri(input.host.as_deref()))
        || (driver == DbDriver::Redis && is_redis_url(input.host.as_deref()));
    if port.is_none_or(|p| p == 0.0) && !portless {
        z.custom("port", "port requis");
    }
    if input.username.as_deref().unwrap_or("").is_empty() && driver != DbDriver::Mongodb && driver != DbDriver::Redis {
        z.custom("username", "username requis");
    }
}

// ── GET / ──────────────────────────────────────

async fn list(State(state): State<AppState>, user: AuthUser) -> HandlerResult {
    let list = catalog::list_connections(&state, &user.id).await?;
    Ok(Json(json!({ "connections": list })).into_response())
}

// ── GET /:id ───────────────────────────────────

async fn get_one(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>) -> HandlerResult {
    match catalog::get_connection(&state, &id, &user.id).await {
        Ok(conn) => Ok(Json(json!({ "connection": conn })).into_response()),
        Err(e) => not_found_only(e),
    }
}

// ── POST / ─────────────────────────────────────

async fn create(State(state): State<AppState>, user: AuthUser, JsonBody(body): JsonBody) -> HandlerResult {
    let mut z = Zod::new(&body);
    let port = z.get("port").and_then(Value::as_f64);
    let Fields { mut input } = read_fields(&mut z, true, true, true, false);
    input.ssl = Some(input.ssl.unwrap_or(false));
    input.color = z.opt_string("color", None, None);
    input.environment = z.opt_string("environment", None, Some(50));
    if z.refinable() {
        refine(&mut z, &input, port);
    }
    z.finish()?;
    match catalog::create_connection(&state, input, &user.id).await {
        Ok(conn) => Ok((StatusCode::CREATED, Json(json!({ "connection": conn }))).into_response()),
        Err(e) => connection_error(e),
    }
}

// ── PUT /:id ───────────────────────────────────

async fn update(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>, JsonBody(body): JsonBody) -> HandlerResult {
    let mut z = Zod::new(&body);
    let Fields { mut input } = read_fields(&mut z, false, false, true, true);
    input.color = z.opt_string("color", None, None);
    input.environment = z.opt_string("environment", None, Some(50));
    z.finish()?;
    match catalog::update_connection(&state, &id, input, &user.id).await {
        Ok(conn) => Ok(Json(json!({ "connection": conn })).into_response()),
        Err(e) => connection_error(e),
    }
}

// ── DELETE /:id ────────────────────────────────

async fn delete(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>) -> HandlerResult {
    match catalog::delete_connection(&state, &id, &user.id).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(e) => not_found_only(e),
    }
}

// ── POST /:id/test ─────────────────────────────

async fn test(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>) -> HandlerResult {
    match catalog::test_connection(&state, &id, &user.id).await {
        Ok(result) => Ok(Json(result).into_response()),
        Err(e) => not_found_only(e),
    }
}

// ── POST /test-raw ─────────────────────────────

async fn test_raw(State(state): State<AppState>, _user: AuthUser, JsonBody(body): JsonBody) -> HandlerResult {
    let mut z = Zod::new(&body);
    let Fields { input } = read_fields(&mut z, false, true, false, false);
    z.finish()?;
    let driver = input.driver.unwrap_or(DbDriver::Postgresql);
    let temp_id = format!("_test_{}", uuid::Uuid::new_v4());
    let start = Instant::now();
    let ctx = connect_context(&state.config);
    let outcome = async {
        let input = normalize_input(input, driver, &ctx).map_err(|e| dblumi_driver::DriverError::new(e.message).with_code(e.code))?;
        let opts = input.pool_options(driver);
        let pool = manager().get_pool(&temp_id, &opts, &ctx).await?;
        pool.ping(opts.database.as_deref().filter(|d| !d.is_empty())).await
    }
    .await;
    manager().release(&temp_id);
    let latency = start.elapsed().as_millis() as u64;
    Ok(Json(match outcome {
        Ok(()) => json!({ "ok": true, "latencyMs": latency }),
        Err(e) => json!({ "ok": false, "latencyMs": latency, "error": error_message(&e, "Connection failed") }),
    })
    .into_response())
}

// ── GET /:id/schema ────────────────────────────

async fn schema(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>) -> HandlerResult {
    let conn = match resolve_or(&state, &id, &user, || type_error(404, "Connexion introuvable ou non autorisée.")).await {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    match crate::exec::fetch_schema(&state, &conn).await {
        Ok(schema) => Ok(Json(schema).into_response()),
        Err(e) => {
            let message = error_message(&e, "Connection failed");
            log::warn!("Schema fetch failed (connectionId {id}): {message}");
            Ok(type_error(502, &message))
        }
    }
}

// ── POST /:id/table-count ──────────────────────

async fn table_count(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>, JsonBody(body): JsonBody) -> HandlerResult {
    let mut z = Zod::new(&body);
    let table = z.string("table", Some(1), None);
    z.finish()?;
    let table = table.unwrap_or_default();
    let conn = match resolve_or(&state, &id, &user, || problem(404, "Connexion introuvable.")).await {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    let result = async {
        let pool = crate::exec::pool_of(&state, &conn).await?;
        pool.table_count(&table, conn.target().as_deref()).await
    }
    .await;
    match result {
        Ok(count) => Ok(Json(json!({ "count": js_num(count) })).into_response()),
        Err(e) => Ok(problem(502, &error_message(&e, "Query failed"))),
    }
}

// ── GET /:id/function/:name ────────────────────

async fn function(State(state): State<AppState>, user: AuthUser, Path((id, name)): Path<(String, String)>) -> HandlerResult {
    let conn = match resolve_or(&state, &id, &user, || problem(404, "Connexion introuvable.")).await {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    let driver = conn.driver();
    if !driver.support().functions {
        return Ok(problem(501, &format!("Introspection de fonctions non supportée par {}.", driver.label())));
    }
    let result = async {
        let pool = crate::exec::pool_of(&state, &conn).await?;
        pool.function_info(&name).await
    }
    .await;
    match result {
        Ok(Some(f)) => Ok(Json(json!({ "function": f })).into_response()),
        Ok(None) => Ok(problem(404, "Fonction introuvable.")),
        Err(e) => Ok(problem(502, &error_message(&e, "Failed to get function"))),
    }
}

// ── GET /:id/databases ─────────────────────────

async fn databases(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>) -> HandlerResult {
    let conn = match resolve_or(&state, &id, &user, || problem(404, "Connexion introuvable.")).await {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    if conn.driver() == DbDriver::Sqlite {
        return Ok(Json(json!({ "databases": [] })).into_response());
    }
    let result = async {
        let pool = crate::exec::pool_of(&state, &conn).await?;
        pool.list_databases(conn.target().as_deref()).await
    }
    .await;
    match result {
        Ok(dbs) => Ok(Json(json!({ "databases": dbs })).into_response()),
        Err(e) => Ok(problem(502, &error_message(&e, "Failed to list databases"))),
    }
}

// ── POST /:id/switch-database ──────────────────

async fn switch_database(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>, JsonBody(body): JsonBody) -> HandlerResult {
    let mut z = Zod::new(&body);
    let database = z.string("database", Some(1), None);
    z.finish()?;
    let database = database.unwrap_or_default();
    // Access is checked BEFORE the pool is touched.
    let conn = match resolve_or(&state, &id, &user, || problem(404, "Connexion introuvable.")).await {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    // Runtime only: the new database is not persisted on the connection.
    manager().release(&id);
    let mut opts = conn.opts.clone();
    opts.database = Some(database.clone());
    crate::exec::get_pool(&state, &id, &opts).await.map_err(|e| ApiError::internal(e.message_or("switch-database failed")))?;
    Ok(Json(json!({ "database": database })).into_response())
}

// ── POST /:id/create-database ──────────────────

static DB_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-zA-Z0-9_-]+$").unwrap());

async fn create_database(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>, JsonBody(body): JsonBody) -> HandlerResult {
    let mut z = Zod::new(&body);
    let name = z.string("name", Some(1), Some(63));
    z.finish()?;
    let name = name.unwrap_or_default();
    let conn = match resolve_or(&state, &id, &user, || problem(404, "Connexion introuvable.")).await {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    let driver = conn.driver();
    if !driver.support().create_database {
        return Ok(problem(400, &format!("Création de base non supportée par {}.", driver.label())));
    }
    if !DB_NAME.is_match(&name) {
        return Ok(problem(400, "Nom invalide. Utilisez uniquement des lettres, chiffres, _ ou -."));
    }
    let result = async {
        let pool = crate::exec::pool_of(&state, &conn).await?;
        pool.create_database(&name).await
    }
    .await;
    match result {
        Ok(()) => Ok((StatusCode::CREATED, Json(json!({ "name": name }))).into_response()),
        Err(e) => Ok(problem(502, &error_message(&e, "Failed to create database"))),
    }
}

// ── GET /:id/shares ────────────────────────────

async fn get_shares(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>) -> HandlerResult {
    if !catalog::can_manage_connection(&state, &id, &user.id, &user.role).await? {
        return Ok(problem(404, "Connexion introuvable."));
    }
    let (groups, users) = state
        .db
        .call(move |c| {
            let groups = c.query_all(
                "SELECT g.id, g.name, g.color FROM connection_groups cg INNER JOIN groups g ON cg.group_id = g.id \
                 WHERE cg.connection_id = ?",
                params![id.as_str()],
                |s| Ok(json!({ "id": s.read::<String, _>(0)?, "name": s.read::<String, _>(1)?, "color": s.read::<Option<String>, _>(2)? })),
            )?;
            let users = c.query_all(
                "SELECT u.id, u.name, u.email FROM connection_users cu INNER JOIN users u ON cu.user_id = u.id \
                 WHERE cu.connection_id = ?",
                params![id.as_str()],
                |s| Ok(json!({ "id": s.read::<String, _>(0)?, "name": s.read::<String, _>(1)?, "email": s.read::<String, _>(2)? })),
            )?;
            Ok((groups, users))
        })
        .await?;
    Ok(Json(json!({ "groups": groups, "users": users })).into_response())
}

// ── PUT /:id/shares ────────────────────────────

async fn put_shares(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>, JsonBody(body): JsonBody) -> HandlerResult {
    let mut z = Zod::new(&body);
    let group_ids = z.string_array("groupIds", None, None, None, None);
    let user_ids = z.string_array("userIds", None, None, None, None);
    z.finish()?;
    let (group_ids, user_ids) = (group_ids.unwrap_or_default(), user_ids.unwrap_or_default());
    // Only the owner (or an admin) may change who can use the stored credentials.
    if !catalog::can_manage_connection(&state, &id, &user.id, &user.role).await? {
        return Ok(problem(404, "Connexion introuvable."));
    }
    let (g, u) = (group_ids.clone(), user_ids.clone());
    state
        .db
        .call(move |c| {
            c.transaction(|tx| {
                tx.execute("DELETE FROM connection_groups WHERE connection_id = ?", params![id.as_str()])?;
                for gid in &g {
                    tx.execute(
                        "INSERT INTO connection_groups (connection_id, group_id) VALUES (?, ?) ON CONFLICT DO NOTHING",
                        params![id.as_str(), gid.as_str()],
                    )?;
                }
                tx.execute("DELETE FROM connection_users WHERE connection_id = ?", params![id.as_str()])?;
                for uid in &u {
                    tx.execute(
                        "INSERT INTO connection_users (connection_id, user_id) VALUES (?, ?) ON CONFLICT DO NOTHING",
                        params![id.as_str(), uid.as_str()],
                    )?;
                }
                Ok(())
            })
        })
        .await?;
    Ok(Json(json!({ "groupIds": group_ids, "userIds": user_ids })).into_response())
}

// ── GET /:id/stats ─────────────────────────────

async fn stats(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>) -> HandlerResult {
    let conn = match resolve_or(&state, &id, &user, || problem(404, "Connexion introuvable.")).await {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    let result = async {
        let pool = crate::exec::pool_of(&state, &conn).await?;
        pool.stats(conn.target().as_deref()).await
    }
    .await;
    match result {
        Ok(stats) => Ok(Json(stats).into_response()),
        Err(e) => Ok(problem(502, &error_message(&e, "Stats unavailable"))),
    }
}

// ── POST /:id/dump ─────────────────────────────

async fn dump(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>, JsonBody(body): JsonBody) -> HandlerResult {
    let mut z = Zod::new(&body);
    let tables = z.string_array("tables", Some(1), None, Some(1), None);
    let include_data = z.opt_bool("includeData").unwrap_or(false);
    z.finish()?;
    let tables = tables.unwrap_or_default();
    let conn = match resolve_or(&state, &id, &user, || problem(404, "Connection not found.")).await {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    let result = async {
        let pool = crate::exec::pool_of(&state, &conn).await?;
        let target = live_database_of(&conn.id, conn.opts.database.as_deref());
        let mut parts = Vec::with_capacity(tables.len());
        for table in &tables {
            parts.push(pool.dump_table(table, include_data, target.as_deref()).await?);
        }
        Ok::<_, dblumi_driver::DriverError>(parts.join("\n\n"))
    }
    .await;
    match result {
        Ok(text) => {
            // mongosh script, redis-cli commands, or SQL.
            let (kind, file) = match conn.driver() {
                DbDriver::Mongodb => ("text/javascript", "dump.js"),
                DbDriver::Redis => ("text/plain", "dump.redis"),
                _ => ("text/sql", "dump.sql"),
            };
            Ok((
                [
                    (header::CONTENT_TYPE, format!("{kind}; charset=utf-8")),
                    (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{file}\"")),
                ],
                text,
            )
                .into_response())
        }
        Err(e) => Ok(problem(502, &error_message(&e, "Dump failed"))),
    }
}

