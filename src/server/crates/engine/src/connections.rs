//! Port of `routes/connections.ts` (`/api/v1/connections/...`).

use axum::{
    extract::{Path, Query, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use dblumi_base::{auth::AuthUser, decide, params, validate::JsonBody, ApiError, AppState};
use dblumi_driver::{value::js_num, DbDriver};
use regex::Regex;
use serde_json::{json, Value};
use std::sync::LazyLock;
use std::time::Instant;

use crate::catalog::{
    self, connect_context, is_mongo_uri, is_redis_url, normalize_input, CatalogError, ConnectionError, ConnectionInput,
    SshInput,
};
use crate::exec::{error_message, ResolvedConnection};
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
        .route("/api/v1/connections/{id}/drop-database", post(drop_database))
        .route("/api/v1/connections/{id}/rename-database", post(rename_database))
        .route("/api/v1/connections/{id}/duplicate", post(duplicate))
        .route("/api/v1/connections/{id}/shares", get(get_shares).put(put_shares))
        .route("/api/v1/connections/{id}/stats", get(stats))
        .route("/api/v1/connections/{id}/dump", post(dump))
}

type HandlerResult = Result<Response, ApiError>;

/// `connectionErrorResponse`: refused SQLite path / bad Redis URL → 400, else 404.
fn connection_error(e: CatalogError) -> HandlerResult {
    match e {
        CatalogError::Connection(ConnectionError { code, message }) if code == "FORBIDDEN_PATH" || code == "INVALID_HOST" || code == "INVALID_SSH" => {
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

/// [`resolve_or`] on the database a request names (`?database=` or the body's
/// `database`), see [`ResolvedConnection::with_database`].
async fn resolve_db_or(
    state: &AppState,
    id: &str,
    user: &AuthUser,
    database: Option<String>,
    on_err: impl FnOnce() -> Response,
) -> Result<ResolvedConnection, Response> {
    crate::exec::resolve_in(state, id, &user.id, database).await.map_err(|_| on_err())
}

/// `?database=` of a GET.
#[derive(serde::Deserialize, Default)]
struct DatabaseQuery {
    database: Option<String>,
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
    input.ssh = read_ssh(z);
    Fields { input }
}

/// `sshEnabled`, `sshHost`, `sshPort`, `sshUser`, `sshAuth` (`password` |
/// `key`), `sshPassword`, `sshPrivateKey`, `sshPassphrase`.
fn read_ssh(z: &mut Zod) -> SshInput {
    let ssh = SshInput {
        enabled: z.opt_bool("sshEnabled"),
        host: z.opt_string("sshHost", None, Some(255)),
        port: z.opt_int("sshPort", Some(1), Some(65535)).map(|p| p as i64),
        user: z.opt_string("sshUser", None, Some(255)),
        auth: z.opt_one_of("sshAuth", &["password", "key"]),
        password: z.opt_string("sshPassword", None, Some(1024)),
        private_key: z.opt_string("sshPrivateKey", None, Some(64 * 1024)),
        passphrase: z.opt_string("sshPassphrase", None, Some(1024)),
    };
    for (key, value) in [("sshHost", &ssh.host), ("sshUser", &ssh.user)] {
        if let Some(v) = value.as_deref().map(catalog::js_trim).filter(|v| !v.is_empty()) {
            if !crate::tunnel::is_safe_name(v) {
                z.custom(key, "caractères non autorisés");
            }
        }
    }
    ssh
}

/// `refineConnectionFields`: the fields each driver requires.
fn refine(z: &mut Zod, input: &ConnectionInput, port: Option<f64>) {
    let Some(driver) = input.driver else { return };
    if driver == DbDriver::Http {
        // An API collection: an optional base URL, checked by normalize_input.
        return;
    }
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

/// `?kind=`: database connections by default, `http` the API collections, `all` both.
#[derive(serde::Deserialize, Default)]
struct ListQuery {
    kind: Option<String>,
}

async fn list(State(state): State<AppState>, user: AuthUser, Query(q): Query<ListQuery>) -> HandlerResult {
    let list = catalog::list_connections(&state, &user.id).await?;
    let list: Vec<_> = match q.kind.as_deref() {
        Some("all") => list,
        Some("http") => list.into_iter().filter(|c| c.driver == DbDriver::Http).collect(),
        _ => list.into_iter().filter(|c| c.driver != DbDriver::Http).collect(),
    };
    Ok(Json(json!({ "connections": list })).into_response())
}

/// An API collection's base URL may be cleared with `""`, which the schema
/// refuses for a database host: taken out of the body, `Some("")` returned.
fn take_empty_host(body: &mut Value) -> Option<String> {
    let obj = body.as_object_mut()?;
    if obj.get("host").and_then(Value::as_str).is_some_and(|h| h.trim().is_empty()) {
        obj.remove("host");
        return Some(String::new());
    }
    None
}

/// A pictogram may be a small image (`img:data:…`), as for the folders.
pub(crate) const ICON_MAX: usize = 200_000;

/// `z.string().max(max).nullable().optional()`: `Some(None)` for `null`.
pub(crate) fn nullable_string(z: &mut Zod, key: &str, max: usize) -> Option<Option<String>> {
    match z.get(key) {
        None => None,
        Some(Value::Null) => Some(None),
        Some(_) => Some(z.opt_string(key, None, Some(max))),
    }
}

// ── GET /:id ───────────────────────────────────

async fn get_one(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>) -> HandlerResult {
    match catalog::get_connection(&state, &id, &user.id).await {
        Ok(conn) => Ok(Json(json!({ "connection": conn })).into_response()),
        Err(e) => not_found_only(e),
    }
}

// ── POST / ─────────────────────────────────────

async fn create(State(state): State<AppState>, user: AuthUser, JsonBody(mut body): JsonBody) -> HandlerResult {
    let http = body.get("driver").and_then(Value::as_str) == Some(DbDriver::Http.as_str());
    let empty_host = if http { take_empty_host(&mut body) } else { None };
    let mut z = Zod::new(&body);
    let port = z.get("port").and_then(Value::as_f64);
    let Fields { mut input } = read_fields(&mut z, true, true, true, false);
    input.host = input.host.or(empty_host);
    input.ssl = Some(input.ssl.unwrap_or(false));
    input.color = nullable_string(&mut z, "color", 20);
    input.icon = nullable_string(&mut z, "icon", ICON_MAX);
    input.environment = z.opt_string("environment", None, Some(50));
    if z.refinable() {
        refine(&mut z, &input, port);
    }
    z.finish()?;
    user.require(decide::CREATE_CONNECTIONS)?;
    match catalog::create_connection(&state, input, &user.id).await {
        Ok(conn) => Ok((StatusCode::CREATED, Json(json!({ "connection": conn }))).into_response()),
        Err(e) => connection_error(e),
    }
}

// ── PUT /:id ───────────────────────────────────

async fn update(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>, JsonBody(mut body): JsonBody) -> HandlerResult {
    let http = match body.get("driver").and_then(Value::as_str) {
        Some(d) => d == DbDriver::Http.as_str(),
        None => {
            let cid = id.clone();
            let stored = state
                .db
                .call(move |c| c.query_opt("SELECT driver FROM connections WHERE id = ?", params![cid], |s| s.read::<String, _>(0)))
                .await?;
            stored.as_deref() == Some(DbDriver::Http.as_str())
        }
    };
    let empty_host = if http { take_empty_host(&mut body) } else { None };
    let mut z = Zod::new(&body);
    let Fields { mut input } = read_fields(&mut z, false, false, true, true);
    input.host = input.host.or(empty_host);
    input.color = nullable_string(&mut z, "color", 20);
    input.icon = nullable_string(&mut z, "icon", ICON_MAX);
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

// ── POST /:id/duplicate ────────────────────────

async fn duplicate(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>, JsonBody(body): JsonBody) -> HandlerResult {
    let mut z = Zod::new(&body);
    let name = z.string("name", Some(1), Some(100));
    z.finish()?;
    user.require(decide::CREATE_CONNECTIONS)?;
    match catalog::duplicate_connection(&state, &id, &name.unwrap_or_default(), &user.id).await {
        Ok(conn) => Ok((StatusCode::CREATED, Json(json!({ "connection": conn }))).into_response()),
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

async fn test_raw(State(state): State<AppState>, user: AuthUser, JsonBody(body): JsonBody) -> HandlerResult {
    let mut z = Zod::new(&body);
    let Fields { input } = read_fields(&mut z, false, true, false, false);
    z.finish()?;
    if !user.has(decide::CREATE_CONNECTIONS) && !user.has(decide::MANAGE_CONNECTIONS) {
        return Err(ApiError::new(403, "Droit insuffisant."));
    }
    let driver = input.driver.unwrap_or(DbDriver::Postgresql);
    let temp_id = format!("_test_{}", uuid::Uuid::new_v4());
    let start = Instant::now();
    let ctx = connect_context(&state.config);
    let outcome = async {
        let to_driver = |e: ConnectionError| dblumi_driver::DriverError::new(e.message).with_code(e.code);
        let input = normalize_input(input, driver, &ctx).map_err(to_driver)?;
        let mut opts = input.pool_options(driver);
        opts.ssh = input.ssh_tunnel(driver).map_err(to_driver)?;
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

async fn schema(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>, Query(q): Query<DatabaseQuery>) -> HandlerResult {
    let conn = match resolve_db_or(&state, &id, &user, q.database, || type_error(404, "Connexion introuvable ou non autorisée.")).await {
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
    let database = z.opt_string("database", None, None);
    z.finish()?;
    let table = table.unwrap_or_default();
    let conn = match resolve_db_or(&state, &id, &user, database, || problem(404, "Connexion introuvable.")).await {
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

async fn function(
    State(state): State<AppState>,
    user: AuthUser,
    Path((id, name)): Path<(String, String)>,
    Query(q): Query<DatabaseQuery>,
) -> HandlerResult {
    let conn = match resolve_db_or(&state, &id, &user, q.database, || problem(404, "Connexion introuvable.")).await {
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

// ── POST /:id/drop-database ────────────────────

/// Owner, or holder of `manage_connections` with full access on it: a
/// shared connection runs with its owner's account.
/// The connection's own database cannot be dropped (its pool lives on it).
async fn drop_database(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>, JsonBody(body): JsonBody) -> HandlerResult {
    let mut z = Zod::new(&body);
    let name = z.string("name", Some(1), None);
    z.finish()?;
    let name = name.unwrap_or_default();
    let conn = match resolve_or(&state, &id, &user, || problem(404, "Connexion introuvable.")).await {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    if !conn.access.can_manage() || !conn.access.unrestricted() {
        return Ok(problem(404, "Connexion introuvable."));
    }
    let driver = conn.driver();
    if !driver.support().create_database {
        return Ok(problem(400, &format!("Suppression de base non supportée par {}.", driver.label())));
    }
    if conn.opts.database.as_deref() == Some(name.as_str()) {
        return Ok(problem(400, "La base par défaut de la connexion ne peut pas être supprimée."));
    }
    let pool = match crate::exec::pool_of(&state, &conn).await {
        Ok(p) => p,
        Err(e) => return Ok(problem(502, &error_message(&e, "Failed to drop database"))),
    };
    match pool.list_databases(conn.target().as_deref()).await {
        Ok(dbs) if dbs.iter().any(|d| d == &name) => {}
        Ok(_) => return Ok(problem(404, "Base introuvable.")),
        Err(e) => return Ok(problem(502, &error_message(&e, "Failed to drop database"))),
    }
    // Our own pool on that database would keep it busy.
    manager().release(&format!("{id}{}{name}", crate::exec::SCOPE_SEP));
    match pool.drop_database(&name).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(e) => Ok(problem(502, &error_message(&e, "Failed to drop database"))),
    }
}

// ── POST /:id/rename-database ──────────────────

/// Same rules as the drop: owner or manager with full access, never the connection's own
/// database, a name among the server's. PostgreSQL and SQL Server only.
async fn rename_database(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>, JsonBody(body): JsonBody) -> HandlerResult {
    let mut z = Zod::new(&body);
    let name = z.string("name", Some(1), None);
    let new_name = z.string("newName", Some(1), Some(63));
    z.finish()?;
    let (name, new_name) = (name.unwrap_or_default(), new_name.unwrap_or_default());
    let conn = match resolve_or(&state, &id, &user, || problem(404, "Connexion introuvable.")).await {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    if !conn.access.can_manage() || !conn.access.unrestricted() {
        return Ok(problem(404, "Connexion introuvable."));
    }
    let driver = conn.driver();
    if !matches!(driver, DbDriver::Postgresql | DbDriver::Mssql) {
        return Ok(problem(400, &format!("Renommage de base non supporté par {}.", driver.label())));
    }
    if !DB_NAME.is_match(&new_name) {
        return Ok(problem(400, "Nom invalide. Utilisez uniquement des lettres, chiffres, _ ou -."));
    }
    if conn.opts.database.as_deref() == Some(name.as_str()) {
        return Ok(problem(400, "La base par défaut de la connexion ne peut pas être renommée."));
    }
    let pool = match crate::exec::pool_of(&state, &conn).await {
        Ok(p) => p,
        Err(e) => return Ok(problem(502, &error_message(&e, "Failed to rename database"))),
    };
    match pool.list_databases(conn.target().as_deref()).await {
        Ok(dbs) if dbs.iter().any(|d| d == &new_name) => return Ok(problem(409, "Une base porte déjà ce nom.")),
        Ok(dbs) if dbs.iter().any(|d| d == &name) => {}
        Ok(_) => return Ok(problem(404, "Base introuvable.")),
        Err(e) => return Ok(problem(502, &error_message(&e, "Failed to rename database"))),
    }
    manager().release(&format!("{id}{}{name}", crate::exec::SCOPE_SEP));
    match pool.rename_database(&name, &new_name).await {
        Ok(()) => {
            // The queries saved on that database follow it.
            let (cid, old, new) = (id.clone(), name, new_name.clone());
            state
                .db
                .call(move |c| c.execute("UPDATE saved_queries SET database = ? WHERE connection_id = ? AND database = ?", params![new, cid, old]))
                .await?;
            Ok(Json(json!({ "name": new_name })).into_response())
        }
        Err(e) => Ok(problem(502, &error_message(&e, "Failed to rename database"))),
    }
}

// ── GET /:id/shares ────────────────────────────

async fn get_shares(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>) -> HandlerResult {
    if !catalog::can_manage_connection(&state, &id, &user.id).await? {
        return Ok(problem(404, "Connexion introuvable."));
    }
    let (groups, users) = state
        .db
        .call(move |c| {
            let groups = c.query_all(
                "SELECT g.id, g.name, g.color FROM groups g WHERE g.kind <> 'admin' AND g.id IN \
                 (SELECT group_id FROM data_permissions WHERE connection_id = ? AND access <> 'none') ORDER BY g.name",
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
    // Only the owner (or a connection manager) may change who can use the stored credentials.
    if !catalog::can_manage_connection(&state, &id, &user.id).await? {
        return Ok(problem(404, "Connexion introuvable."));
    }
    let (g, u) = (group_ids.clone(), user_ids.clone());
    state
        .db
        .call(move |c| {
            c.transaction(|tx| {
                // A group share is a connection-wide `ddl` grant; unsharing a
                // group drops all its permissions on the connection.
                let current = tx.query_all(
                    "SELECT DISTINCT group_id FROM data_permissions WHERE connection_id = ?",
                    params![id.as_str()],
                    |s| s.read::<String, _>(0),
                )?;
                for gid in current.iter().filter(|gid| !g.contains(gid)) {
                    for table in ["data_permissions", "column_permissions", "row_policies"] {
                        tx.execute(
                            &format!("DELETE FROM {table} WHERE connection_id = ? AND group_id = ?"),
                            params![id.as_str(), gid.as_str()],
                        )?;
                    }
                }
                for gid in &g {
                    if gid == decide::ADMIN_GROUP
                        || tx.query_opt("SELECT 1 FROM groups WHERE id = ?", params![gid.as_str()], |_| Ok(()))?.is_none()
                    {
                        continue;
                    }
                    let shared = tx
                        .query_opt(
                            "SELECT 1 FROM data_permissions WHERE connection_id = ? AND group_id = ? AND access <> 'none'",
                            params![id.as_str(), gid.as_str()],
                            |_| Ok(()),
                        )?
                        .is_some();
                    if !shared {
                        tx.execute(
                            "DELETE FROM data_permissions WHERE connection_id = ? AND group_id = ? \
                             AND database_name = '' AND schema_name = '' AND table_name = ''",
                            params![id.as_str(), gid.as_str()],
                        )?;
                        tx.execute(
                            "INSERT INTO data_permissions (id, group_id, connection_id, database_name, schema_name, table_name, access, updated_at) \
                             VALUES (?, ?, ?, '', '', '', 'ddl', ?)",
                            params![uuid::Uuid::new_v4().to_string(), gid.as_str(), id.as_str(), dblumi_base::time::now_iso()],
                        )?;
                    }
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

async fn stats(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>, Query(q): Query<DatabaseQuery>) -> HandlerResult {
    let conn = match resolve_db_or(&state, &id, &user, q.database, || problem(404, "Connexion introuvable.")).await {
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
    let database = z.opt_string("database", None, None);
    z.finish()?;
    let tables = tables.unwrap_or_default();
    let conn = match resolve_db_or(&state, &id, &user, database, || problem(404, "Connection not found.")).await {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    let result = async {
        let pool = crate::exec::pool_of(&state, &conn).await?;
        let target = conn.target();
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

