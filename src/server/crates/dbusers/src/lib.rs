//! # dblumi-dbusers — database users management
//!
//! Port of `src/api/src/routes/db-users.ts`, mounted at
//! `/api/v1/connections/{id}/db-users`: list the users/roles of a connection,
//! read their privileges, create, update (password, server and table
//! privileges, limits) and drop them, for the drivers whose
//! `DRIVER_SUPPORT.dbUsers` is set (PostgreSQL, MySQL, Oracle). Like Node,
//! any user who may use the connection may manage its database users.
//!
//! The SQL of each driver lives in [`ops`] and runs on one driver
//! [`dblumi_driver::Session`].

// Handlers return axum Response as their error type.
#![allow(clippy::result_large_err)]

pub mod ops;
pub mod sql;
mod zod;

use axum::{
    extract::{Path, RawQuery, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, put},
    Json, Router,
};
use dblumi_base::{auth::AuthUser, validate::JsonBody, ApiError, AppState};
use dblumi_driver::{DbDriver, DriverResult, Session};
use dblumi_engine::{pool_of, resolve, ResolvedConnection};
use serde_json::{json, Value};

pub use zod::parse_user_input;

/// One `{ database, table, privileges }` entry of `tablePrivileges`.
#[derive(Clone, Debug, PartialEq)]
pub struct TablePrivilege {
    pub database: String,
    pub table: String,
    pub privileges: Vec<String>,
}

/// `AdvancedSchema`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Advanced {
    pub max_queries_per_hour: Option<f64>,
    pub max_updates_per_hour: Option<f64>,
    pub max_connections_per_hour: Option<f64>,
    pub max_user_connections: Option<f64>,
    pub connection_limit: Option<f64>,
    pub profile: Option<String>,
}

/// The body of a create (`CreateSchema` without `username`) or an update
/// (`UpdateSchema`). `server_privileges` keeps the JS property order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UserInput {
    pub host: String,
    pub password: Option<String>,
    pub server_privileges: Vec<(String, bool)>,
    pub table_privileges: Vec<TablePrivilege>,
    pub advanced: Advanced,
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/connections/{id}/db-users", get(list).post(create))
        .route("/api/v1/connections/{id}/db-users/{username}/privileges", get(privileges))
        .route("/api/v1/connections/{id}/db-users/{username}", put(update).delete(drop_user))
}

/// Drivers without a database-user model served here. Trino delegates
/// authentication to its coordinator, SQLite has no users at all, and MongoDB
/// users are managed with its own commands (db.createUser…), not SQL GRANTs.
/// Refused before any pool is opened.
fn unsupported_detail(driver: DbDriver) -> Option<&'static str> {
    Some(match driver {
        DbDriver::Trino => "Trino délègue l'authentification et les droits au coordinateur (file-based access control, LDAP/OAuth2) : il n'expose ni CREATE USER ni catalogue de comptes.",
        DbDriver::Sqlite => "SQLite n'a pas de notion d'utilisateur : l'accès est celui du fichier.",
        DbDriver::Mongodb => "Les utilisateurs MongoDB se gèrent avec db.createUser() / db.updateUser() dans l’éditeur.",
        DbDriver::Mssql => "Les logins et utilisateurs SQL Server se gèrent en T-SQL dans l'éditeur (CREATE LOGIN, CREATE USER, ALTER ROLE … ADD MEMBER).",
        DbDriver::Snowflake => "Les utilisateurs et rôles Snowflake se gèrent en SQL dans l'éditeur (CREATE USER, GRANT ROLE).",
        DbDriver::Redis => "Les utilisateurs Redis (ACL) se gèrent avec ACL SETUSER / ACL LIST dans l'éditeur.",
        DbDriver::Http => "Une collection d'API n'est pas une base de données : elle n'a pas d'utilisateurs.",
        DbDriver::Postgresql | DbDriver::Mysql | DbDriver::Oracle => return None,
    })
}

/// Problem Details (RFC 9457) body for drivers that have no notion of database users.
fn unsupported_driver(driver: DbDriver) -> Response {
    let mut body = json!({
        "type": "https://dblumi.dev/errors/501",
        "title": format!("Gestion des utilisateurs non supportée pour {}.", driver.label()),
        "status": 501,
    });
    if let Some(detail) = unsupported_detail(driver) {
        body["detail"] = json!(detail);
    }
    (StatusCode::NOT_IMPLEMENTED, Json(body)).into_response()
}

fn message(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "message": message }))).into_response()
}

/// The access-checked connection of a supported driver, or the 404/501 answer.
async fn connection(state: &AppState, id: &str, user: &AuthUser) -> Result<ResolvedConnection, Response> {
    let conn = resolve(state, id, &user.id)
        .await
        .map_err(|_| message(StatusCode::NOT_FOUND, "Connection not found or unauthorized"))?;
    if !conn.driver().support().db_users {
        return Err(unsupported_driver(conn.driver()));
    }
    Ok(conn)
}

/// `c.req.query('host') ?? '%'` (first occurrence, `+` as a space).
fn host_param(query: Option<&str>) -> String {
    query
        .and_then(|q| url::form_urlencoded::parse(q.as_bytes()).find(|(k, _)| k == "host").map(|(_, v)| v.into_owned()))
        .unwrap_or_else(|| "%".to_string())
}

#[derive(Clone, Copy)]
enum Op<'a> {
    List,
    Privileges { username: &'a str, host: &'a str },
    Create { username: &'a str, input: &'a UserInput },
    Update { username: &'a str, input: &'a UserInput },
    Drop { username: &'a str, host: &'a str },
}

async fn dispatch(s: &mut dyn Session, driver: DbDriver, op: &Op<'_>) -> DriverResult<Value> {
    use DbDriver::{Mysql, Postgresql};
    let done = |r: DriverResult<()>| r.map(|_| Value::Null);
    match (*op, driver) {
        (Op::List, Postgresql) => ops::list_users_pg(s).await,
        (Op::List, Mysql) => ops::list_users_mysql(s).await,
        (Op::List, _) => ops::list_users_oracle(s).await,
        (Op::Privileges { username, .. }, Postgresql) => ops::get_privileges_pg(s, username).await,
        (Op::Privileges { username, host }, Mysql) => ops::get_privileges_mysql(s, username, host).await,
        (Op::Privileges { username, .. }, _) => ops::get_privileges_oracle(s, username).await,
        (Op::Create { username, input }, Postgresql) => done(ops::create_user_pg(s, username, input).await),
        (Op::Create { username, input }, Mysql) => done(ops::create_user_mysql(s, username, input).await),
        (Op::Create { username, input }, _) => done(ops::create_user_oracle(s, username, input).await),
        (Op::Update { username, input }, Postgresql) => done(ops::update_user_pg(s, username, input).await),
        (Op::Update { username, input }, Mysql) => done(ops::update_user_mysql(s, username, input).await),
        (Op::Update { username, input }, _) => done(ops::update_user_oracle(s, username, input).await),
        (Op::Drop { username, .. }, Postgresql) => done(ops::drop_user_pg(s, username).await),
        (Op::Drop { username, host }, Mysql) => done(ops::drop_user_mysql(s, username, host).await),
        (Op::Drop { username, .. }, _) => done(ops::drop_user_oracle(s, username).await),
    }
}

/// Opens the pool, takes one session, runs the operation and gives the
/// session back (discarded after an error).
async fn run(state: &AppState, conn: &ResolvedConnection, op: Op<'_>) -> DriverResult<Value> {
    let pool = pool_of(state, conn).await?;
    let driver = conn.driver();
    if driver == DbDriver::Oracle {
        if let Op::Create { input, .. } | Op::Update { input, .. } = op {
            ops::check_oracle_password(input.password.as_deref())?;
        }
    }
    let mut session = pool.session().await?;
    let result = dispatch(session.as_mut(), driver, &op).await;
    session.close(result.is_err()).await;
    result
}

async fn list(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>) -> Response {
    let conn = match connection(&state, &id, &user).await {
        Ok(c) => c,
        Err(res) => return res,
    };
    match run(&state, &conn, Op::List).await {
        Ok(v) => Json(v).into_response(),
        Err(err) => {
            log::warn!("db-users list error (connection {id}): {}", err.message);
            message(StatusCode::UNPROCESSABLE_ENTITY, &err.message)
        }
    }
}

async fn privileges(
    State(state): State<AppState>,
    user: AuthUser,
    Path((id, username)): Path<(String, String)>,
    RawQuery(query): RawQuery,
) -> Response {
    let host = host_param(query.as_deref());
    let conn = match connection(&state, &id, &user).await {
        Ok(c) => c,
        Err(res) => return res,
    };
    match run(&state, &conn, Op::Privileges { username: &username, host: &host }).await {
        Ok(v) => Json(v).into_response(),
        Err(err) => {
            log::warn!("db-users privileges error (connection {id}, user {username}): {}", err.message);
            message(StatusCode::UNPROCESSABLE_ENTITY, &err.message)
        }
    }
}

async fn create(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    JsonBody(body): JsonBody,
) -> Result<Response, ApiError> {
    let (username, input) = parse_user_input(&body, true)?;
    let username = username.unwrap_or_default();
    let conn = match connection(&state, &id, &user).await {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    Ok(match run(&state, &conn, Op::Create { username: &username, input: &input }).await {
        Ok(_) => (StatusCode::CREATED, Json(json!({ "ok": true }))).into_response(),
        Err(err) => {
            log::warn!("db-users create error (connection {id}): {}", err.message);
            message(StatusCode::UNPROCESSABLE_ENTITY, &err.message)
        }
    })
}

async fn update(
    State(state): State<AppState>,
    user: AuthUser,
    Path((id, username)): Path<(String, String)>,
    JsonBody(body): JsonBody,
) -> Result<Response, ApiError> {
    let (_, input) = parse_user_input(&body, false)?;
    let conn = match connection(&state, &id, &user).await {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    Ok(match run(&state, &conn, Op::Update { username: &username, input: &input }).await {
        Ok(_) => Json(json!({ "ok": true })).into_response(),
        Err(err) => {
            log::warn!("db-users update error (connection {id}, user {username}): {}", err.message);
            message(StatusCode::UNPROCESSABLE_ENTITY, &err.message)
        }
    })
}

async fn drop_user(
    State(state): State<AppState>,
    user: AuthUser,
    Path((id, username)): Path<(String, String)>,
    RawQuery(query): RawQuery,
) -> Response {
    let host = host_param(query.as_deref());
    let conn = match connection(&state, &id, &user).await {
        Ok(c) => c,
        Err(res) => return res,
    };
    match run(&state, &conn, Op::Drop { username: &username, host: &host }).await {
        Ok(_) => StatusCode::NO_CONTENT.into_response(),
        Err(err) => {
            log::warn!("db-users drop error (connection {id}, user {username}): {}", err.message);
            message(StatusCode::UNPROCESSABLE_ENTITY, &err.message)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_defaults_to_any() {
        assert_eq!(host_param(None), "%");
        assert_eq!(host_param(Some("x=1")), "%");
        assert_eq!(host_param(Some("host=")), "");
        assert_eq!(host_param(Some("host=10.0.0.%25&host=b")), "10.0.0.%");
        assert_eq!(host_param(Some("host=a+b")), "a b");
    }
}
