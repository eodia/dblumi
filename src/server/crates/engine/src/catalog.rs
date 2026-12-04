//! Port of `services/connection.service.ts`: the connection catalog (rows of
//! `connections`), who may see/manage a connection (owner, direct share,
//! group share, admin), password encryption, driver-specific input clean-ups,
//! and the decrypted [`PoolOptions`] every database route starts from.

use std::collections::BTreeMap;
use std::sync::LazyLock;
use std::time::Instant;

use dblumi_base::db::{Conn, SqlResult, Statement as SqlStatement, Value as SqlValue};
use dblumi_base::decide::{self, ConnectionAccess};
use dblumi_base::{crypto, params, time, ApiError, AppState, Config};
use dblumi_driver::{ConnectContext, DbDriver, PoolOptions, SshAuth, SshTunnel};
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
    pub icon: Option<String>,
    pub environment: Option<String>,
    pub created_by: String,
    pub created_at: String,
    pub updated_at: String,
    /// SSH tunnel settings; its secrets only show as `sshHas…` flags.
    pub ssh_enabled: bool,
    pub ssh_host: Option<String>,
    pub ssh_port: Option<i64>,
    pub ssh_user: Option<String>,
    pub ssh_auth: Option<String>,
    pub ssh_has_password: bool,
    pub ssh_has_key: bool,
    pub ssh_has_passphrase: bool,
    /// The user may only read through it (shown only when true).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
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
    pub icon: Option<String>,
    pub environment: Option<String>,
    pub created_by: String,
    pub created_at: String,
    pub updated_at: String,
    pub ssh_enabled: bool,
    pub ssh_host: Option<String>,
    pub ssh_port: Option<i64>,
    pub ssh_user: Option<String>,
    pub ssh_auth: Option<String>,
    pub ssh_password_encrypted: Option<Vec<u8>>,
    pub ssh_private_key_encrypted: Option<Vec<u8>>,
    pub ssh_passphrase_encrypted: Option<Vec<u8>>,
}

const COLUMNS: &str = "id, name, driver, host, port, database, username, password_encrypted, file_path, ssl, options, \
                       color, environment, created_by, created_at, updated_at, icon, ssh_enabled, ssh_host, ssh_port, \
                       ssh_user, ssh_auth, ssh_password_encrypted, ssh_private_key_encrypted, ssh_passphrase_encrypted";

/// The SSH columns a duplicate copies as they are (secrets still encrypted).
const SSH_COLUMNS: &str = "ssh_enabled, ssh_host, ssh_port, ssh_user, ssh_auth, ssh_password_encrypted, \
                           ssh_private_key_encrypted, ssh_passphrase_encrypted";

fn has_blob(b: &Option<Vec<u8>>) -> bool {
    b.as_ref().is_some_and(|b| !b.is_empty())
}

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
        icon: s.read(16)?,
        ssh_enabled: s.read::<Option<i64>, _>(17)?.unwrap_or(0) != 0,
        ssh_host: s.read(18)?,
        ssh_port: s.read(19)?,
        ssh_user: s.read(20)?,
        ssh_auth: s.read(21)?,
        ssh_password_encrypted: s.read(22)?,
        ssh_private_key_encrypted: s.read(23)?,
        ssh_passphrase_encrypted: s.read(24)?,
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
            icon: self.icon.clone(),
            environment: self.environment.clone(),
            created_by: self.created_by.clone(),
            created_at: self.created_at.clone(),
            updated_at: self.updated_at.clone(),
            ssh_enabled: self.ssh_enabled,
            ssh_host: self.ssh_host.clone(),
            ssh_port: self.ssh_port,
            ssh_user: self.ssh_user.clone(),
            ssh_auth: self.ssh_auth.clone(),
            ssh_has_password: has_blob(&self.ssh_password_encrypted),
            ssh_has_key: has_blob(&self.ssh_private_key_encrypted),
            ssh_has_passphrase: has_blob(&self.ssh_passphrase_encrypted),
            read_only: false,
        }
    }

    /// `buildPoolOptions`: the password is left out for SQLite. `ssh`: the
    /// decrypted tunnel, when enabled.
    pub fn pool_options(&self, password: String, ssh: Option<SshTunnel>) -> PoolOptions {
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
        opts.ssh = ssh;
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
    /// `Some(None)`: explicitly `null` (update only), to clear it.
    pub color: Option<Option<String>>,
    pub icon: Option<Option<String>>,
    pub environment: Option<String>,
    pub ssh: SshInput,
}

/// The SSH fields of a body (`sshEnabled`, `sshHost`…). An empty secret means
/// "unchanged" on update, like the password.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SshInput {
    pub enabled: Option<bool>,
    pub host: Option<String>,
    pub port: Option<i64>,
    pub user: Option<String>,
    /// `password` or `key`.
    pub auth: Option<String>,
    pub password: Option<String>,
    pub private_key: Option<String>,
    pub passphrase: Option<String>,
}

fn non_empty(s: &Option<String>) -> Option<&str> {
    s.as_deref().filter(|v| !v.is_empty())
}

/// The tunnel of complete settings, with `invalid` naming the missing piece.
/// `secrets`: the password, key and passphrase to use (new or stored).
fn build_tunnel(
    host: Option<&str>,
    port: Option<i64>,
    user: Option<&str>,
    auth: Option<&str>,
    secrets: (Option<String>, Option<String>, Option<String>),
) -> Result<SshTunnel, ConnectionError> {
    let invalid = |m: &str| ConnectionError { code: "INVALID_SSH", message: m.to_string() };
    let host = host.map(js_trim).filter(|h| !h.is_empty()).ok_or_else(|| invalid("Hôte SSH requis."))?;
    let user = user.map(js_trim).filter(|u| !u.is_empty()).ok_or_else(|| invalid("Utilisateur SSH requis."))?;
    let port = u16::try_from(port.unwrap_or(22)).ok().filter(|p| *p > 0).ok_or_else(|| invalid("Port SSH invalide."))?;
    let (password, key, passphrase) = secrets;
    let auth = match auth.unwrap_or("password") {
        "key" => SshAuth::Key {
            private_key: key.filter(|k| !k.trim().is_empty()).ok_or_else(|| invalid("Clé privée SSH requise."))?,
            passphrase: passphrase.filter(|p| !p.is_empty()),
        },
        _ => SshAuth::Password(password.filter(|p| !p.is_empty()).ok_or_else(|| invalid("Mot de passe SSH requis."))?),
    };
    Ok(SshTunnel { host: host.to_string(), port, user: user.to_string(), auth })
}

/// SSH requested for a driver/host that cannot use it.
fn check_ssh_support(driver: DbDriver, host: Option<&str>) -> Result<(), ConnectionError> {
    if crate::tunnel::supports_ssh(driver, host) {
        Ok(())
    } else {
        Err(ConnectionError {
            code: "INVALID_SSH",
            message: format!("Le tunnel SSH n'est pas disponible pour cette connexion {}.", driver.label()),
        })
    }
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

    /// The tunnel of an unsaved connection (test-raw), when enabled.
    pub fn ssh_tunnel(&self, driver: DbDriver) -> Result<Option<SshTunnel>, ConnectionError> {
        let s = &self.ssh;
        if s.enabled != Some(true) {
            return Ok(None);
        }
        check_ssh_support(driver, self.host.as_deref())?;
        let secrets = (s.password.clone(), s.private_key.clone(), s.passphrase.clone());
        build_tunnel(s.host.as_deref(), s.port, s.user.as_deref(), s.auth.as_deref(), secrets).map(Some)
    }
}

/// The connect context of the server configuration (SQLite path rules).
pub fn connect_context(config: &Config) -> ConnectContext {
    crate::tunnel::configure(&config.ssh_bin);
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
    if driver == DbDriver::Http {
        return normalize_http(input);
    }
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

/// The settings an API collection keeps (`options`).
pub const HTTP_OPTIONS: [&str; 3] = ["tlsVerify", "timeoutMs", "followRedirects"];

/// An API collection: an optional base URL (`host`, `""` clears it) and its
/// HTTP settings; none of the database fields.
fn normalize_http(input: ConnectionInput) -> Result<ConnectionInput, ConnectionError> {
    let host = match input.host.as_deref().map(js_trim) {
        Some(h) if !h.is_empty() => {
            let lower = h.to_ascii_lowercase();
            if !(lower.starts_with("http://") || lower.starts_with("https://")) {
                return Err(ConnectionError {
                    code: "INVALID_HOST",
                    message: "L'URL de base doit commencer par http:// ou https://.".into(),
                });
            }
            Some(h.to_string())
        }
        Some(_) => Some(String::new()),
        None => None,
    };
    let options = input.options.map(|o| {
        o.map(|m| m.into_iter().filter(|(k, _)| HTTP_OPTIONS.contains(&k.as_str())).collect::<Map<String, Value>>())
    });
    Ok(ConnectionInput {
        name: input.name,
        driver: input.driver,
        host,
        options,
        color: input.color,
        icon: input.icon,
        environment: input.environment,
        ssl: input.ssl.map(|_| false),
        ..Default::default()
    })
}

/// Copies the collection, folders, requests and environments of an API
/// collection to another connection (new ids); not the history.
fn copy_api_collection(c: &Conn, src: &str, dst: &str, user_id: &str) -> SqlResult<()> {
    let now = time::now_iso();
    c.execute(
        "INSERT INTO api_collections (connection_id, spec, updated_at) SELECT ?, spec, ? FROM api_collections WHERE connection_id = ?",
        params![dst, now.as_str(), src],
    )?;
    let folders: Vec<(String, Option<String>, String, String, i64)> = c.query_all(
        "SELECT id, parent_id, name, spec, sort_order FROM api_folders WHERE connection_id = ?",
        params![src],
        |s| Ok((s.read(0)?, s.read(1)?, s.read(2)?, s.read(3)?, s.read(4)?)),
    )?;
    let ids: BTreeMap<String, String> = folders.iter().map(|f| (f.0.clone(), uuid::Uuid::new_v4().to_string())).collect();
    for (id, parent, name, spec, order) in &folders {
        let parent = parent.as_ref().and_then(|p| ids.get(p)).cloned();
        c.execute(
            "INSERT INTO api_folders (id, connection_id, parent_id, name, spec, sort_order, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            params![ids[id].as_str(), dst, parent, name.as_str(), spec.as_str(), *order, now.as_str(), now.as_str()],
        )?;
    }
    let requests: Vec<(Option<String>, String, String, String, String, i64)> = c.query_all(
        "SELECT folder_id, name, method, url, spec, sort_order FROM api_requests WHERE connection_id = ?",
        params![src],
        |s| Ok((s.read(0)?, s.read(1)?, s.read(2)?, s.read(3)?, s.read(4)?, s.read(5)?)),
    )?;
    for (folder, name, method, url, spec, order) in &requests {
        let folder = folder.as_ref().and_then(|f| ids.get(f)).cloned();
        c.execute(
            "INSERT INTO api_requests (id, connection_id, folder_id, name, method, url, spec, sort_order, created_by, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                uuid::Uuid::new_v4().to_string(),
                dst,
                folder,
                name.as_str(),
                method.as_str(),
                url.as_str(),
                spec.as_str(),
                *order,
                user_id,
                now.as_str(),
                now.as_str()
            ],
        )?;
    }
    let environments: Vec<(String, String, i64)> = c.query_all(
        "SELECT name, variables, sort_order FROM api_environments WHERE connection_id = ?",
        params![src],
        |s| Ok((s.read(0)?, s.read(1)?, s.read(2)?)),
    )?;
    for (name, variables, order) in &environments {
        c.execute(
            "INSERT INTO api_environments (id, connection_id, name, variables, sort_order, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?)",
            params![uuid::Uuid::new_v4().to_string(), dst, name.as_str(), variables.as_str(), *order, now.as_str(), now.as_str()],
        )?;
    }
    Ok(())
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

/// The row of a connection the user may see, with their access to it.
fn accessible(c: &Conn, id: &str, user_id: &str) -> SqlResult<Option<(ConnectionRow, ConnectionAccess)>> {
    let Some(principal) = decide::principal(c, user_id)? else { return Ok(None) };
    let Some(access) = decide::connection_access(c, id, &principal)? else { return Ok(None) };
    if !access.visible() {
        return Ok(None);
    }
    Ok(select_row(c, id)?.map(|row| (row, access)))
}

/// `listConnections`: own, shared with the user, reached by a grant of one of
/// their groups (and every shared one for administrators).
pub async fn list_connections(state: &AppState, user_id: &str) -> Result<Vec<ConnectionView>, ApiError> {
    let user_id = user_id.to_string();
    let rows = state
        .db
        .call(move |c| {
            let Some(principal) = decide::principal(c, &user_id)? else { return Ok(Vec::new()) };
            let mut rows = Vec::new();
            for id in decide::visible_connection_ids(c, &principal)? {
                if let Some(row) = select_row(c, &id)? {
                    let read_only = decide::connection_access(c, &id, &principal)?.is_some_and(|a| a.read_only());
                    rows.push((row, read_only));
                }
            }
            Ok(rows)
        })
        .await?;
    Ok(rows.iter().map(|(row, read_only)| ConnectionView { read_only: *read_only, ..row.to_view() }).collect())
}

/// `getConnection`: the connection if the user may use it, else `NOT_FOUND`.
pub async fn get_connection(state: &AppState, id: &str, user_id: &str) -> CatalogResult<ConnectionView> {
    let (row, access) = get_accessible(state, id, user_id).await?;
    Ok(ConnectionView { read_only: access.read_only(), ..row.to_view() })
}

/// The full row (with the encrypted password) of a connection the user may use.
pub async fn get_accessible_row(state: &AppState, id: &str, user_id: &str) -> CatalogResult<ConnectionRow> {
    Ok(get_accessible(state, id, user_id).await?.0)
}

/// [`get_accessible_row`] with the user's access to the connection.
pub async fn get_accessible(state: &AppState, id: &str, user_id: &str) -> CatalogResult<(ConnectionRow, ConnectionAccess)> {
    let (id, user_id) = (id.to_string(), user_id.to_string());
    state
        .db
        .call(move |c| accessible(c, &id, &user_id))
        .await?
        .ok_or_else(|| ConnectionError::not_found().into())
}

/// The user's access to a connection (`None` when it does not exist).
pub async fn connection_access(state: &AppState, id: &str, user_id: &str) -> Result<Option<ConnectionAccess>, ApiError> {
    let (id, user_id) = (id.to_string(), user_id.to_string());
    state
        .db
        .call(move |c| {
            let Some(principal) = decide::principal(c, &user_id)? else { return Ok(None) };
            decide::connection_access(c, &id, &principal)
        })
        .await
}

/// `canManageConnection`: the owner, or a holder of `manage_connections` who sees it.
pub async fn can_manage_connection(state: &AppState, id: &str, user_id: &str) -> Result<bool, ApiError> {
    Ok(connection_access(state, id, user_id).await?.is_some_and(|a| a.can_manage()))
}

/// `createConnection`. `input.name` and `input.driver` are required.
pub async fn create_connection(state: &AppState, input: ConnectionInput, user_id: &str) -> CatalogResult<ConnectionView> {
    let driver = input.driver.ok_or_else(|| ApiError::internal("driver required"))?;
    let mut input = normalize_input(input, driver, &connect_context(&state.config))?;
    input.host = input.host.filter(|h| !h.is_empty());
    let id = uuid::Uuid::new_v4().to_string();
    let now = time::now_iso();
    let password_encrypted: Option<Vec<u8>> = (!matches!(driver, DbDriver::Sqlite | DbDriver::Http))
        .then(|| crypto::encrypt(&state.config.encryption_key, input.password.as_deref().unwrap_or("")));
    let options = options_text(&clean_options(input.options.clone().flatten().as_ref()));
    let ssh = input.ssh.clone();
    let ssh_enabled = ssh.enabled == Some(true);
    if ssh_enabled {
        input.ssh_tunnel(driver)?;
    }
    let key = state.config.encryption_key;
    let encrypt = |s: &Option<String>| non_empty(s).map(|v| crypto::encrypt(&key, v));
    let ssh_values = vec![
        SqlValue::from(ssh_enabled as i64),
        SqlValue::from(ssh.host.as_deref().map(js_trim).filter(|h| !h.is_empty()).map(str::to_string)),
        SqlValue::from(ssh.port.or(ssh_enabled.then_some(22))),
        SqlValue::from(ssh.user.as_deref().map(js_trim).filter(|u| !u.is_empty()).map(str::to_string)),
        SqlValue::from(ssh.auth.clone().or_else(|| ssh_enabled.then(|| "password".to_string()))),
        SqlValue::from(encrypt(&ssh.password)),
        SqlValue::from(encrypt(&ssh.private_key)),
        SqlValue::from(encrypt(&ssh.passphrase)),
    ];
    let (cid, uid) = (id.clone(), user_id.to_string());
    state
        .db
        .call(move |c| {
            let mut values = vec![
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
                SqlValue::from(input.color.flatten()),
                SqlValue::from(input.icon.flatten()),
                SqlValue::from(input.environment),
                SqlValue::from(uid),
                SqlValue::from(now.clone()),
                SqlValue::from(now),
            ];
            values.extend(ssh_values);
            c.execute(
                &format!(
                    "INSERT INTO connections (id, name, driver, host, port, database, username, password_encrypted, \
                     file_path, ssl, options, color, icon, environment, visibility, created_by, created_at, updated_at, \
                     {SSH_COLUMNS}) \
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'private', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
                ),
                &values,
            )
        })
        .await?;
    get_connection(state, &id, user_id).await
}

/// A private copy of a connection (password included) for its owner or an
/// admin, who becomes the copy's owner; `NOT_FOUND` for anybody else.
pub async fn duplicate_connection(state: &AppState, id: &str, name: &str, user_id: &str) -> CatalogResult<ConnectionView> {
    // The copy belongs to its author with full access: only for who already has it.
    if !connection_access(state, id, user_id).await?.is_some_and(|a| a.can_manage() && a.unrestricted()) {
        return Err(ConnectionError::not_found().into());
    }
    let new_id = uuid::Uuid::new_v4().to_string();
    let now = time::now_iso();
    let (src, nid, uid, name) = (id.to_string(), new_id.clone(), user_id.to_string(), name.to_string());
    state
        .db
        .call(move |c| c.transaction(|c| {
            c.execute(
                &format!(
                    "INSERT INTO connections (id, name, driver, host, port, database, username, password_encrypted, \
                     file_path, ssl, options, color, icon, environment, visibility, created_by, created_at, updated_at, \
                     {SSH_COLUMNS}) \
                     SELECT ?, ?, driver, host, port, database, username, password_encrypted, \
                     file_path, ssl, options, color, icon, environment, 'private', ?, ?, ?, {SSH_COLUMNS} \
                     FROM connections WHERE id = ?"
                ),
                &[
                    SqlValue::from(nid.as_str()),
                    SqlValue::from(name),
                    SqlValue::from(uid.as_str()),
                    SqlValue::from(now.clone()),
                    SqlValue::from(now),
                    SqlValue::from(src.as_str()),
                ],
            )?;
            let driver = c.query_opt("SELECT driver FROM connections WHERE id = ?", params![src.as_str()], |s| s.read::<String, _>(0))?;
            if driver.as_deref() == Some(DbDriver::Http.as_str()) {
                copy_api_collection(c, &src, &nid, &uid)?;
            }
            Ok(())
        }))
        .await?;
    get_connection(state, &new_id, user_id).await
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
    let ssh = input.ssh.clone();
    let trimmed = |s: &Option<String>| s.as_deref().map(|v| js_trim(v).to_string());
    let (ssh_host, ssh_user) = (trimmed(&ssh.host), trimmed(&ssh.user));
    if ssh.enabled.unwrap_or(existing.ssh_enabled) {
        // The settings once saved must make a working tunnel: new values, else the stored ones.
        check_ssh_support(driver, input.host.as_deref().or(existing.host.as_deref()))?;
        let stored = |b: &Option<Vec<u8>>| has_blob(b).then(|| "stored".to_string());
        let secrets = (
            non_empty(&ssh.password).map(str::to_string).or_else(|| stored(&existing.ssh_password_encrypted)),
            non_empty(&ssh.private_key).map(str::to_string).or_else(|| stored(&existing.ssh_private_key_encrypted)),
            None,
        );
        build_tunnel(
            ssh_host.as_deref().or(existing.ssh_host.as_deref()),
            ssh.port.or(existing.ssh_port),
            ssh_user.as_deref().or(existing.ssh_user.as_deref()),
            ssh.auth.as_deref().or(existing.ssh_auth.as_deref()),
            secrets,
        )?;
    }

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
    match input.host {
        // An API collection's base URL is optional: "" clears it.
        Some(h) if h.is_empty() => {
            sets.push("host = NULL");
        }
        host => set!("host", host, existing.host),
    }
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
    if let Some(icon) = input.icon {
        sets.push("icon = ?");
        values.push(SqlValue::from(icon));
    }
    if let Some(environment) = input.environment {
        sets.push("environment = ?");
        values.push(SqlValue::from(environment));
    }
    set!("ssh_enabled", ssh.enabled.map(|b| b as i64), Some(existing.ssh_enabled as i64));
    set!("ssh_host", ssh_host, existing.ssh_host);
    set!("ssh_port", ssh.port, existing.ssh_port);
    set!("ssh_user", ssh_user, existing.ssh_user);
    set!("ssh_auth", ssh.auth, existing.ssh_auth);
    for (column, secret) in [
        ("ssh_password_encrypted = ?", &ssh.password),
        ("ssh_private_key_encrypted = ?", &ssh.private_key),
        ("ssh_passphrase_encrypted = ?", &ssh.passphrase),
    ] {
        if let Some(secret) = non_empty(secret) {
            affects_pool = true;
            sets.push(column);
            values.push(SqlValue::from(crypto::encrypt(&state.config.encryption_key, secret)));
        }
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

/// The decrypted tunnel of a connection, `None` when it has none.
fn decrypt_ssh(state: &AppState, row: &ConnectionRow) -> CatalogResult<Option<SshTunnel>> {
    if !row.ssh_enabled {
        return Ok(None);
    }
    let decrypt = |b: &Option<Vec<u8>>| -> Result<Option<String>, ApiError> {
        match b {
            Some(blob) if !blob.is_empty() => crypto::decrypt(&state.config.encryption_key, blob)
                .map(Some)
                .map_err(|e| ApiError::internal(format!("decrypt: {e}"))),
            _ => Ok(None),
        }
    };
    let secrets = (
        decrypt(&row.ssh_password_encrypted)?,
        decrypt(&row.ssh_private_key_encrypted)?,
        decrypt(&row.ssh_passphrase_encrypted)?,
    );
    let tunnel = build_tunnel(row.ssh_host.as_deref(), row.ssh_port, row.ssh_user.as_deref(), row.ssh_auth.as_deref(), secrets)?;
    Ok(Some(tunnel))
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
    let ssh = match decrypt_ssh(state, &row) {
        Ok(ssh) => ssh,
        Err(CatalogError::Connection(e)) => {
            return Ok(json!({ "ok": false, "latencyMs": 0, "error": e.message }));
        }
        Err(e) => return Err(e),
    };
    let opts = row.pool_options(password, ssh);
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
pub async fn get_pool_options(state: &AppState, id: &str, user_id: &str) -> CatalogResult<(PoolOptions, ConnectionAccess)> {
    let (row, access) = get_accessible(state, id, user_id).await?;
    let password = decrypt_password(state, &row)?;
    let ssh = decrypt_ssh(state, &row)?;
    Ok((row.pool_options(password, ssh), access))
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
