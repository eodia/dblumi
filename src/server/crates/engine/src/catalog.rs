//! Port of `services/connection.service.ts`: the connection catalog (rows of
//! `connections`), who may see/manage a connection (owner, direct share,
//! group share, admin), password encryption, driver-specific input clean-ups,
//! and the decrypted [`PoolOptions`] every database route starts from.

use std::collections::BTreeMap;
use std::sync::LazyLock;
use std::time::Instant;

use dblumi_base::db::{Conn, SqlResult, Statement as SqlStatement, Value as SqlValue};
use dblumi_base::{crypto, params, time, ApiError, AppState, Config};
use dblumi_driver::{ConnectContext, DbDriver, PoolOptions};
use regex::Regex;
use serde::Serialize;
use serde_json::{json, Map, Value};

use crate::manager::manager;

/// `ConnectionError` of the service: `NOT_FOUND`, `FORBIDDEN_PATH` (SQLite
/// file refused) or `INVALID_HOST` (unparsable Redis URL).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectionError {
    pub code: &'static str,
    pub message: String,
}

impl ConnectionError {
    pub fn not_found() -> Self {
        Self { code: "NOT_FOUND", message: "Connexion introuvable.".into() }
    }
}

/// Errors of the catalog functions: a [`ConnectionError`] the routes map to a
/// 404/400 problem, or an unexpected failure (catalog database, decryption).
#[derive(Debug)]
pub enum CatalogError {
    Connection(ConnectionError),
    Api(ApiError),
}

impl From<ApiError> for CatalogError {
    fn from(e: ApiError) -> Self {
        CatalogError::Api(e)
    }
}

impl From<ConnectionError> for CatalogError {
    fn from(e: ConnectionError) -> Self {
        CatalogError::Connection(e)
    }
}

pub type CatalogResult<T> = Result<T, CatalogError>;

/// A connection as the API shows it (`ConnectionView`): never the password.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionView {
    pub id: String,
    pub name: String,
    pub driver: DbDriver,
    pub host: Option<String>,
    pub port: Option<i64>,
    pub database: Option<String>,
    pub username: Option<String>,
    pub file_path: Option<String>,
    pub ssl: bool,
    pub options: Option<Value>,
    pub color: Option<String>,
    pub environment: Option<String>,
    pub created_by: String,
    pub created_at: String,
    pub updated_at: String,
}

/// A full `connections` row.
#[derive(Clone, Debug)]
pub struct ConnectionRow {
    pub id: String,
    pub name: String,
    pub driver: String,
    pub host: Option<String>,
    pub port: Option<i64>,
    pub database: Option<String>,
    pub username: Option<String>,
    pub password_encrypted: Option<Vec<u8>>,
    pub file_path: Option<String>,
    pub ssl: bool,
    /// The parsed `options` JSON (`null` when absent).
    pub options: Value,
    pub color: Option<String>,
    pub environment: Option<String>,
    pub created_by: String,
    pub created_at: String,
    pub updated_at: String,
}

const COLUMNS: &str = "id, name, driver, host, port, database, username, password_encrypted, file_path, ssl, options, \
                       color, environment, created_by, created_at, updated_at";

fn read_row(s: &SqlStatement) -> SqlResult<ConnectionRow> {
    let options = s.read::<Option<String>, _>(10)?;
    Ok(ConnectionRow {
        id: s.read(0)?,
        name: s.read(1)?,
        driver: s.read(2)?,
        host: s.read(3)?,
        port: s.read(4)?,
        database: s.read(5)?,
        username: s.read(6)?,
        password_encrypted: s.read(7)?,
        file_path: s.read(8)?,
        ssl: s.read::<Option<i64>, _>(9)?.unwrap_or(0) != 0,
        options: options.and_then(|o| serde_json::from_str(&o).ok()).unwrap_or(Value::Null),
        color: s.read(11)?,
        environment: s.read(12)?,
        created_by: s.read(13)?,
        created_at: s.read(14)?,
        updated_at: s.read(15)?,
    })
}

impl ConnectionRow {
    pub fn driver(&self) -> DbDriver {
        DbDriver::parse(&self.driver).unwrap_or(DbDriver::Postgresql)
    }

    pub fn to_view(&self) -> ConnectionView {
        ConnectionView {
            id: self.id.clone(),
            name: self.name.clone(),
            driver: self.driver(),
            host: self.host.clone(),
            port: self.port,
            database: self.database.clone(),
            username: self.username.clone(),
            file_path: self.file_path.clone(),
            ssl: self.ssl,
            options: (!self.options.is_null()).then(|| self.options.clone()),
            color: self.color.clone(),
            environment: self.environment.clone(),
            created_by: self.created_by.clone(),
            created_at: self.created_at.clone(),
            updated_at: self.updated_at.clone(),
        }
    }

    /// `buildPoolOptions`: the password is left out for SQLite.
    pub fn pool_options(&self, password: String) -> PoolOptions {
        let driver = self.driver();
        let mut opts = PoolOptions::new(driver);
        opts.ssl = self.ssl;
        opts.host = self.host.clone();
        opts.port = self.port;
        opts.database = self.database.clone();
        opts.username = self.username.clone();
        opts.file_path = self.file_path.clone();
        if let Value::Object(map) = &self.options {
            if !map.is_empty() {
                opts.options = Some(options_map(map));
            }
        }
        if driver != DbDriver::Sqlite {
            opts.password = Some(password);
        }
        opts
    }
}

fn options_map(map: &Map<String, Value>) -> BTreeMap<String, String> {
    map.iter()
        .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
        .collect()
}

/// What the create/update/test-raw bodies carry. `None` = absent from the body.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ConnectionInput {
    pub name: Option<String>,
    pub driver: Option<DbDriver>,
    pub host: Option<String>,
    pub port: Option<i64>,
    pub database: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub file_path: Option<String>,
    pub ssl: Option<bool>,
    /// `Some(None)`: explicitly `null` (update only).
    pub options: Option<Option<Map<String, Value>>>,
    pub color: Option<String>,
    pub environment: Option<String>,
}

impl ConnectionInput {
    /// The pool options of an unsaved connection (test-raw).
    pub fn pool_options(&self, driver: DbDriver) -> PoolOptions {
        let mut opts = PoolOptions::new(driver);
        opts.host = self.host.clone();
        opts.port = self.port;
        opts.database = self.database.clone();
        opts.username = self.username.clone();
        opts.password = self.password.clone();
        opts.file_path = self.file_path.clone();
        opts.ssl = self.ssl.unwrap_or(false);
        opts.options = self.options.clone().flatten().map(|m| options_map(&m));
        opts
    }
}

/// The connect context of the server configuration (SQLite path rules).
pub fn connect_context(config: &Config) -> ConnectContext {
    ConnectContext { database_path: config.database_path.clone(), sqlite_allowed_dir: config.sqlite_allowed_dir.clone() }
}

static REDIS_URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^rediss?://").unwrap());
static MONGO_URI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^mongodb(\+srv)?://").unwrap());
static MONGO_URI_PARTS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)^(mongodb(?:\+srv)?)://(.*)$").unwrap());

/// JS `String.prototype.trim` (ASCII and Unicode white space, BOM).
pub fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

/// `isMongoUri` of lib/mongo.ts.
pub fn is_mongo_uri(host: Option<&str>) -> bool {
    host.is_some_and(|h| !h.is_empty() && MONGO_URI.is_match(js_trim(h)))
}

/// `/^rediss?:\/\//i.test(host.trim())`.
pub fn is_redis_url(host: Option<&str>) -> bool {
    host.is_some_and(|h| REDIS_URL.is_match(js_trim(h)))
}

/// `decodeURIComponent`, `None` on a malformed escape or invalid UTF-8.
pub fn decode_uri_component(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// `splitMongoHostCredentials` of lib/mongo.ts: credentials inside a MongoDB
/// URI host are moved out of it (they end at the LAST '@' before the query).
pub fn split_mongo_host_credentials(host: &str) -> (String, Option<String>, Option<String>) {
    let trimmed = js_trim(host);
    let Some(m) = MONGO_URI_PARTS.captures(trimmed) else { return (trimmed.to_string(), None, None) };
    let scheme = &m[1];
    let rest = m.get(2).map_or("", |r| r.as_str());
    let before_query = match rest.find('?') {
        Some(q) => &rest[..q],
        None => rest,
    };
    let Some(at) = before_query.rfind('@') else { return (trimmed.to_string(), None, None) };
    let userinfo = &rest[..at];
    let (raw_user, raw_pass) = match userinfo.find(':') {
        Some(sep) => (&userinfo[..sep], Some(&userinfo[sep + 1..])),
        None => (userinfo, None),
    };
    let safe = |v: &str| decode_uri_component(v).unwrap_or_else(|| v.to_string());
    let username = Some(safe(raw_user)).filter(|u| !u.is_empty());
    let password = raw_pass.map(safe);
    (format!("{scheme}://{}", &rest[at + 1..]), username, password)
}

/// `normalizeConnectionInput`: Redis URL split into fields, SQLite path check,
/// MongoDB URI credentials moved to the dedicated fields.
pub fn normalize_input(mut input: ConnectionInput, driver: DbDriver, ctx: &ConnectContext) -> Result<ConnectionInput, ConnectionError> {
    if driver == DbDriver::Redis && input.host.as_deref().is_some_and(|h| !h.is_empty()) && is_redis_url(input.host.as_deref()) {
        let invalid = || ConnectionError { code: "INVALID_HOST", message: "URL Redis invalide.".into() };
        let url = url::Url::parse(js_trim(input.host.as_deref().unwrap_or_default())).map_err(|_| invalid())?;
        let db = url.path().strip_prefix('/').unwrap_or(url.path()).to_string();
        let hostname = url.host_str().unwrap_or("");
        let hostname = hostname.strip_prefix('[').unwrap_or(hostname);
        let hostname = hostname.strip_suffix(']').unwrap_or(hostname);
        input.host = Some(hostname.to_string());
        if let Some(port) = url.port() {
            input.port = Some(port as i64);
        }
        if !db.is_empty() && input.database.as_deref().unwrap_or("").is_empty() {
            input.database = Some(db);
        }
        if !url.username().is_empty() && input.username.as_deref().unwrap_or("").is_empty() {
            input.username = Some(decode_uri_component(url.username()).ok_or_else(invalid)?);
        }
        if let Some(pw) = url.password().filter(|p| !p.is_empty()) {
            if input.password.as_deref().unwrap_or("").is_empty() {
                input.password = Some(decode_uri_component(pw).ok_or_else(invalid)?);
            }
        }
        if url.scheme() == "rediss" {
            input.ssl = Some(true);
        }
        return Ok(input);
    }
    if driver == DbDriver::Sqlite {
        if let Some(path) = &input.file_path {
            dblumi_drv_sqlite::assert_path_allowed(path, &ctx.database_path, ctx.sqlite_allowed_dir.as_deref())
                .map_err(|e| ConnectionError { code: "FORBIDDEN_PATH", message: e.message })?;
        }
    }
    if driver == DbDriver::Mongodb && input.host.as_deref().is_some_and(|h| !h.is_empty()) && is_mongo_uri(input.host.as_deref()) {
        let (host, username, password) = split_mongo_host_credentials(input.host.as_deref().unwrap_or_default());
        input.host = Some(host);
        if let Some(u) = username {
            if input.username.as_deref().unwrap_or("").is_empty() {
                input.username = Some(u);
            }
        }
        if let Some(p) = password {
            if input.password.as_deref().unwrap_or("").is_empty() {
                input.password = Some(p);
            }
        }
    }
    Ok(input)
}

/// `cleanOptions`: non-empty string settings, trimmed; `None` when none is left.
pub fn clean_options(options: Option<&Map<String, Value>>) -> Option<Map<String, Value>> {
    let options = options?;
    let out: Map<String, Value> = options
        .iter()
        .filter_map(|(k, v)| v.as_str().filter(|s| !js_trim(s).is_empty()).map(|s| (k.clone(), json!(js_trim(s)))))
        .collect();
    (!out.is_empty()).then_some(out)
}

fn options_text(options: &Option<Map<String, Value>>) -> Option<String> {
    options.as_ref().map(|m| Value::Object(m.clone()).to_string())
}

fn select_row(c: &Conn, id: &str) -> SqlResult<Option<ConnectionRow>> {
    c.query_opt(&format!("SELECT {COLUMNS} FROM connections WHERE id = ?"), params![id], read_row)
}

fn select_owned_row(c: &Conn, id: &str, user_id: &str) -> SqlResult<Option<ConnectionRow>> {
    c.query_opt(&format!("SELECT {COLUMNS} FROM connections WHERE id = ? AND created_by = ?"), params![id, user_id], read_row)
}

/// The row of a connection the user may use: own, shared with them, or shared
/// with one of their groups.
fn accessible_row(c: &Conn, id: &str, user_id: &str) -> SqlResult<Option<ConnectionRow>> {
    if let Some(row) = select_owned_row(c, id, user_id)? {
        return Ok(Some(row));
    }
    let shared = c
        .query_opt(
            "SELECT connection_id FROM connection_users WHERE connection_id = ? AND user_id = ?",
            params![id, user_id],
            |_| Ok(()),
        )?
        .is_some();
    if shared {
        if let Some(row) = select_row(c, id)? {
            return Ok(Some(row));
        }
    }
    let by_group = c
        .query_opt(
            "SELECT cg.connection_id FROM connection_groups cg \
             INNER JOIN user_groups ug ON cg.group_id = ug.group_id \
             WHERE cg.connection_id = ? AND ug.user_id = ?",
            params![id, user_id],
            |_| Ok(()),
        )?
        .is_some();
    if by_group {
        return select_row(c, id);
    }
    Ok(None)
}

/// `listConnections`: own + group-shared + user-shared connections.
pub async fn list_connections(state: &AppState, user_id: &str) -> Result<Vec<ConnectionView>, ApiError> {
    let user_id = user_id.to_string();
    let rows = state
        .db
        .call(move |c| {
            c.query_all(
                &format!(
                    "SELECT {COLUMNS} FROM connections WHERE created_by = ?1 \
                     OR id IN (SELECT cg.connection_id FROM connection_groups cg \
                               WHERE cg.group_id IN (SELECT group_id FROM user_groups WHERE user_id = ?1)) \
                     OR id IN (SELECT connection_id FROM connection_users WHERE user_id = ?1)"
                ),
                params![user_id],
                read_row,
            )
        })
        .await?;
    Ok(rows.iter().map(ConnectionRow::to_view).collect())
}

/// `getConnection`: the connection if the user may use it, else `NOT_FOUND`.
pub async fn get_connection(state: &AppState, id: &str, user_id: &str) -> CatalogResult<ConnectionView> {
    Ok(get_accessible_row(state, id, user_id).await?.to_view())
}

/// The full row (with the encrypted password) of a connection the user may use.
pub async fn get_accessible_row(state: &AppState, id: &str, user_id: &str) -> CatalogResult<ConnectionRow> {
    let (id, user_id) = (id.to_string(), user_id.to_string());
    state
        .db
        .call(move |c| accessible_row(c, &id, &user_id))
        .await?
        .ok_or_else(|| ConnectionError::not_found().into())
}

/// `canManageConnection`: the owner, or an admin.
pub async fn can_manage_connection(state: &AppState, id: &str, user_id: &str, role: &str) -> Result<bool, ApiError> {
    let id = id.to_string();
    let owner = state
        .db
        .call(move |c| c.query_opt("SELECT created_by FROM connections WHERE id = ?", params![id], |s| s.read::<String, _>(0)))
        .await?;
    Ok(owner.is_some_and(|o| o == user_id || role == "admin"))
}

/// `createConnection`. `input.name` and `input.driver` are required.
pub async fn create_connection(state: &AppState, input: ConnectionInput, user_id: &str) -> CatalogResult<ConnectionView> {
    let driver = input.driver.ok_or_else(|| ApiError::internal("driver required"))?;
    let input = normalize_input(input, driver, &connect_context(&state.config))?;
    let id = uuid::Uuid::new_v4().to_string();
    let now = time::now_iso();
    let password_encrypted: Option<Vec<u8>> = (driver != DbDriver::Sqlite)
        .then(|| crypto::encrypt(&state.config.encryption_key, input.password.as_deref().unwrap_or("")));
    let options = options_text(&clean_options(input.options.clone().flatten().as_ref()));
    let (cid, uid) = (id.clone(), user_id.to_string());
    state
        .db
        .call(move |c| {
            c.execute(
                "INSERT INTO connections (id, name, driver, host, port, database, username, password_encrypted, \
                 file_path, ssl, options, color, environment, visibility, created_by, created_at, updated_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'private', ?, ?, ?)",
                &[
                    SqlValue::from(cid),
                    SqlValue::from(input.name.unwrap_or_default()),
                    SqlValue::from(driver.as_str()),
                    SqlValue::from(input.host),
                    SqlValue::from(input.port),
                    SqlValue::from(input.database),
                    SqlValue::from(input.username),
                    SqlValue::from(password_encrypted),
                    SqlValue::from(input.file_path),
                    SqlValue::from(input.ssl.unwrap_or(false) as i64),
                    SqlValue::from(options),
                    SqlValue::from(input.color),
                    SqlValue::from(input.environment),
                    SqlValue::from(uid),
                    SqlValue::from(now.clone()),
                    SqlValue::from(now),
                ],
            )
        })
        .await?;
    get_connection(state, &id, user_id).await
}

/// `updateConnection`: owner only. Releases the pool when a setting it was
/// built from changed (not for a rename or a colour change).
pub async fn update_connection(state: &AppState, id: &str, input: ConnectionInput, user_id: &str) -> CatalogResult<ConnectionView> {
    let (cid, uid) = (id.to_string(), user_id.to_string());
    let existing = state
        .db
        .call(move |c| select_owned_row(c, &cid, &uid))
        .await?
        .ok_or_else(ConnectionError::not_found)?;
    let driver = input.driver.unwrap_or_else(|| existing.driver());
    let input = normalize_input(input, driver, &connect_context(&state.config))?;

    let mut sets: Vec<&'static str> = vec!["updated_at = ?"];
    let mut values: Vec<SqlValue> = vec![SqlValue::from(time::now_iso())];
    let mut affects_pool = false;
    macro_rules! set {
        ($col:literal, $new:expr, $old:expr) => {
            if let Some(v) = $new {
                if Some(&v) != $old.as_ref() {
                    affects_pool = true;
                }
                sets.push(concat!($col, " = ?"));
                values.push(SqlValue::from(v));
            }
        };
    }
    if let Some(name) = input.name {
        sets.push("name = ?");
        values.push(SqlValue::from(name));
    }
    set!("driver", input.driver.map(|d| d.as_str().to_string()), Some(existing.driver.clone()));
    set!("host", input.host, existing.host);
    set!("port", input.port, existing.port);
    set!("database", input.database, existing.database);
    set!("username", input.username, existing.username);
    set!("file_path", input.file_path, existing.file_path);
    set!("ssl", input.ssl.map(|b| b as i64), Some(existing.ssl as i64));
    if let Some(options) = &input.options {
        let cleaned = clean_options(options.as_ref());
        let new_json = cleaned.clone().map(Value::Object).unwrap_or(Value::Null).to_string();
        let old_json = existing.options.to_string();
        if new_json != old_json {
            affects_pool = true;
        }
        sets.push("options = ?");
        values.push(SqlValue::from(options_text(&cleaned)));
    }
    if let Some(color) = input.color {
        sets.push("color = ?");
        values.push(SqlValue::from(color));
    }
    if let Some(environment) = input.environment {
        sets.push("environment = ?");
        values.push(SqlValue::from(environment));
    }
    // An empty password means "unchanged", never "clear it".
    if let Some(password) = input.password.filter(|p| !p.is_empty()) {
        if driver != DbDriver::Sqlite {
            affects_pool = true;
            sets.push("password_encrypted = ?");
            values.push(SqlValue::from(crypto::encrypt(&state.config.encryption_key, &password)));
        }
    }
    values.push(SqlValue::from(id.to_string()));
    let sql = format!("UPDATE connections SET {} WHERE id = ?", sets.join(", "));
    state.db.call(move |c| c.execute(&sql, &values)).await?;

    if affects_pool {
        manager().release(id);
    }
    get_connection(state, id, user_id).await
}

/// `deleteConnection`: owner only; the pool is released first.
pub async fn delete_connection(state: &AppState, id: &str, user_id: &str) -> CatalogResult<()> {
    let (cid, uid) = (id.to_string(), user_id.to_string());
    let exists = state
        .db
        .call(move |c| c.query_opt("SELECT id FROM connections WHERE id = ? AND created_by = ?", params![cid, uid], |_| Ok(())))
        .await?
        .is_some();
    if !exists {
        return Err(ConnectionError::not_found().into());
    }
    manager().release(id);
    let cid = id.to_string();
    state.db.call(move |c| c.execute("DELETE FROM connections WHERE id = ?", params![cid])).await?;
    Ok(())
}

fn decrypt_password(state: &AppState, row: &ConnectionRow) -> Result<String, ApiError> {
    match &row.password_encrypted {
        Some(blob) if !blob.is_empty() => {
            crypto::decrypt(&state.config.encryption_key, blob).map_err(|e| ApiError::internal(format!("decrypt: {e}")))
        }
        _ => Ok(String::new()),
    }
}

/// `testConnection` (owner only): `{ ok, latencyMs, error? }`.
pub async fn test_connection(state: &AppState, id: &str, user_id: &str) -> CatalogResult<Value> {
    let (cid, uid) = (id.to_string(), user_id.to_string());
    let row = state
        .db
        .call(move |c| select_owned_row(c, &cid, &uid))
        .await?
        .ok_or_else(ConnectionError::not_found)?;
    let password = decrypt_password(state, &row)?;
    let start = Instant::now();
    let opts = row.pool_options(password);
    let ctx = connect_context(&state.config);
    let outcome = async {
        let pool = manager().get_pool(id, &opts, &ctx).await?;
        let target = manager().live_database(id).or_else(|| opts.database.clone());
        pool.ping(target.as_deref().filter(|t| !t.is_empty())).await
    }
    .await;
    let latency = start.elapsed().as_millis() as u64;
    Ok(match outcome {
        Ok(()) => json!({ "ok": true, "latencyMs": latency }),
        Err(e) => json!({ "ok": false, "latencyMs": latency, "error": e.message }),
    })
}

/// `getPoolOptions`: access check, then the decrypted options of the connection.
pub async fn get_pool_options(state: &AppState, id: &str, user_id: &str) -> CatalogResult<PoolOptions> {
    let row = get_accessible_row(state, id, user_id).await?;
    let password = decrypt_password(state, &row)?;
    Ok(row.pool_options(password))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mongo_credentials_are_split_at_the_last_at() {
        let (host, user, pass) = split_mongo_host_credentials(" mongodb+srv://bob:p@ss/w%40rd@cluster0.example.net/?authSource=admin ");
        assert_eq!(host, "mongodb+srv://cluster0.example.net/?authSource=admin");
        assert_eq!(user.as_deref(), Some("bob"));
        assert_eq!(pass.as_deref(), Some("p@ss/w@rd"));
        let (host, user, pass) = split_mongo_host_credentials("mongodb://h1:27017/?x=a@b");
        assert_eq!((host.as_str(), user, pass), ("mongodb://h1:27017/?x=a@b", None, None));
        let (_, user, pass) = split_mongo_host_credentials("mongodb://%E0%A4%A@h");
        assert_eq!((user.as_deref(), pass), (Some("%E0%A4%A"), None));
    }

    #[test]
    fn redis_urls_are_split_into_fields() {
        let ctx = ConnectContext::default();
        let input = ConnectionInput { host: Some("rediss://u%20x:p%40w@[::1]:6380/3".into()), ..Default::default() };
        let out = normalize_input(input, DbDriver::Redis, &ctx).unwrap();
        assert_eq!(out.host.as_deref(), Some("::1"));
        assert_eq!(out.port, Some(6380));
        assert_eq!(out.database.as_deref(), Some("3"));
        assert_eq!(out.username.as_deref(), Some("u x"));
        assert_eq!(out.password.as_deref(), Some("p@w"));
        assert_eq!(out.ssl, Some(true));
        let bad = ConnectionInput { host: Some("redis://h:99999".into()), ..Default::default() };
        let err = normalize_input(bad, DbDriver::Redis, &ctx).unwrap_err();
        assert_eq!((err.code, err.message.as_str()), ("INVALID_HOST", "URL Redis invalide."));
        let plain = ConnectionInput { host: Some("cache.local".into()), ..Default::default() };
        assert_eq!(normalize_input(plain.clone(), DbDriver::Redis, &ctx).unwrap(), plain);
    }

    #[test]
    fn options_are_cleaned() {
        let m = json!({ "warehouse": " WH ", "role": "  ", "n": 1 });
        assert_eq!(clean_options(m.as_object()), Some(json!({ "warehouse": "WH" }).as_object().unwrap().clone()));
        assert_eq!(clean_options(json!({ "a": "" }).as_object()), None);
        assert_eq!(clean_options(None), None);
    }
}
