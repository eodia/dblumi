//! MongoDB driver (lib/mongo.ts, lib/mongo-shell.ts and the `mongodb`
//! branches of connection-manager.ts, query-executor.ts, schema.service.ts and
//! the connections/query routes).
//!
//! The editor text is a mongosh-like command: [`Driver::prepare`] scans it into
//! literals ([`shell::parse_mongo_command`], JavaScript is never evaluated) and
//! judges it ([`guard::detect_mongo_guardrail`]) into a [`Statement::Native`]
//! holding a [`MongoCommand`]. Commands run as raw server commands
//! ([`exec`]); documents are shaped into a grid like Node's JSON output
//! ([`shape`]).

use std::any::Any;
use std::sync::Arc;
use std::time::Duration;

use dblumi_driver::{
    async_trait, ConnectContext, DbDriver, DbSchema, Driver, DriverError, DriverPool, DriverResult, ExecutionResult,
    Guardrail, PoolOptions, RunOptions, Statement, StatementError,
};
use mongodb::options::{ClientOptions, ConnectionString, Credential, Tls, TlsOptions};
use mongodb::Client;
use serde_json::Value;
use tokio::sync::OnceCell;

pub mod bsonconv;
pub mod collate;
pub mod ejson;
pub mod exec;
pub mod guard;
pub mod jsdate;
pub mod shape;
pub mod shell;
pub mod val;

pub use exec::{mongo_database_name, MONGO_DEFAULT_DATABASE};
pub use guard::detect_mongo_guardrail;
pub use shell::{parse_mongo_command, MongoCommand, ShellSyntaxError};

/// `MONGO_DEFAULT_PORT`.
pub const MONGO_DEFAULT_PORT: i64 = 27017;

/// `prepareStatement` for MongoDB: parse, then `detectMongoGuardrail`.
pub fn prepare_command(text: &str) -> Result<(MongoCommand, Guardrail), String> {
    let cmd = parse_mongo_command(text).map_err(|e| e.message)?;
    let guardrail = detect_mongo_guardrail(&cmd);
    Ok((cmd, guardrail))
}

// ──────────────────────────────────────────────
// Connection
// ──────────────────────────────────────────────

fn uri_scheme_len(s: &str) -> Option<usize> {
    let lower = s.get(..14).unwrap_or(s).to_ascii_lowercase();
    if lower.starts_with("mongodb+srv://") {
        Some(11)
    } else if lower.starts_with("mongodb://") {
        Some(7)
    } else {
        None
    }
}

/// `isMongoUri`: the host is a `mongodb://` or `mongodb+srv://` URI.
pub fn is_mongo_uri(host: Option<&str>) -> bool {
    host.is_some_and(|h| uri_scheme_len(h.trim()).is_some())
}

/// What [`split_mongo_host_credentials`] returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostCredentials {
    pub host: String,
    pub username: Option<String>,
    pub password: Option<String>,
}

/// `decodeURIComponent`, the raw text when it throws (malformed escape or
/// invalid UTF-8).
fn safe_decode(v: &str) -> String {
    fn hex(b: u8) -> Option<u8> {
        (b as char).to_digit(16).map(|d| d as u8)
    }
    let bytes = v.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            match (bytes.get(i + 1).copied().and_then(hex), bytes.get(i + 2).copied().and_then(hex)) {
                (Some(h), Some(l)) => {
                    out.push(h << 4 | l);
                    i += 3;
                }
                _ => return v.to_string(),
            }
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| v.to_string())
}

/// `splitMongoHostCredentials`: a connection's `host` may be a plain hostname
/// or a full URI; credentials embedded in such a URI are split out so that
/// they end up encrypted instead of in clear in `host`.
pub fn split_mongo_host_credentials(host: &str) -> HostCredentials {
    let trimmed = host.trim();
    let plain = || HostCredentials { host: trimmed.to_string(), username: None, password: None };
    let Some(scheme_len) = uri_scheme_len(trimmed) else {
        return plain();
    };
    let scheme = &trimmed[..scheme_len];
    let rest = &trimmed[scheme_len + 3..];
    // Hosts never contain '@': the credentials end at the LAST '@' before the query string.
    let before_query = rest.find('?').map_or(rest, |q| &rest[..q]);
    let Some(at) = before_query.rfind('@') else {
        return plain();
    };
    let userinfo = &rest[..at];
    let (raw_user, raw_pass) = match userinfo.find(':') {
        Some(sep) => (&userinfo[..sep], Some(&userinfo[sep + 1..])),
        None => (userinfo, None),
    };
    let username = safe_decode(raw_user);
    HostCredentials {
        host: format!("{scheme}://{}", &rest[at + 1..]),
        username: (!username.is_empty()).then_some(username),
        password: raw_pass.map(safe_decode),
    }
}

/// Explicit credentials of a client (`options.auth`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MongoAuth {
    pub username: String,
    pub password: String,
}

/// `buildMongoClientConfig`: the URI and the options dblumi sets over it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MongoClientConfig {
    pub uri: String,
    pub direct_connection: bool,
    pub tls: bool,
    pub auth: Option<MongoAuth>,
}

pub fn build_mongo_client_config(opts: &PoolOptions) -> DriverResult<MongoClientConfig> {
    let host = opts.host.as_deref().unwrap_or("").trim();
    if host.is_empty() {
        return Err(DriverError::new("Hôte MongoDB manquant."));
    }
    let auth = opts
        .username
        .as_deref()
        .filter(|u| !u.is_empty())
        .map(|u| MongoAuth { username: u.to_string(), password: opts.password.clone().unwrap_or_default() });
    if is_mongo_uri(Some(host)) {
        // Never trust credentials that slipped into the stored URI: the
        // dedicated (encrypted) fields are the only source of truth.
        let uri = split_mongo_host_credentials(host).host;
        return Ok(MongoClientConfig { uri, direct_connection: false, tls: opts.ssl, auth });
    }
    // A single host without replicaSet: connect to it directly, like mongosh does.
    let bracketed = if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host.to_string() };
    Ok(MongoClientConfig {
        uri: format!("mongodb://{bracketed}:{}/", opts.port.unwrap_or(MONGO_DEFAULT_PORT)),
        direct_connection: true,
        tls: opts.ssl,
        auth,
    })
}

/// `new MongoClient(uri, options)`. `mongodb+srv` hosts are resolved here,
/// so this runs on first use rather than at pool creation.
async fn create_client(cfg: &MongoClientConfig, conn: ConnectionString) -> DriverResult<Client> {
    let mut options = ClientOptions::parse(conn).await.map_err(exec::map_error)?;
    options.app_name = Some("dblumi".into());
    options.max_pool_size = Some(5);
    options.connect_timeout = Some(Duration::from_secs(10));
    options.server_selection_timeout = Some(Duration::from_secs(10));
    if cfg.direct_connection {
        options.direct_connection = Some(true);
    }
    if cfg.tls && !matches!(options.tls, Some(Tls::Enabled(_))) {
        options.tls = Some(Tls::Enabled(TlsOptions::default()));
    }
    match &cfg.auth {
        Some(auth) => {
            let mut credential = options.credential.take().unwrap_or_default();
            credential.username = Some(auth.username.clone());
            credential.password = Some(auth.password.clone());
            options.credential = Some(credential);
        }
        None => {
            // `authSource` alone in the URI creates no credentials in Node.
            if options.credential.as_ref().is_some_and(|c: &Credential| c.username.is_none() && c.mechanism.is_none()) {
                options.credential = None;
            }
        }
    }
    Client::with_options(options).map_err(exec::map_error)
}

pub struct MongoDriver;

pub static DRIVER: MongoDriver = MongoDriver;

#[async_trait]
impl Driver for MongoDriver {
    fn kind(&self) -> DbDriver {
        DbDriver::Mongodb
    }

    fn prepare(&self, sql: &str) -> Result<(Statement, Guardrail), StatementError> {
        let (cmd, guardrail) = prepare_command(sql).map_err(StatementError)?;
        Ok((Statement::Native(Arc::new(cmd)), guardrail))
    }

    async fn connect(&self, opts: &PoolOptions, _ctx: &ConnectContext) -> DriverResult<Arc<dyn DriverPool>> {
        let config = build_mongo_client_config(opts)?;
        // The URI is validated now (like the MongoClient constructor); the
        // driver connects on the first operation, so a down server surfaces as
        // a regular query error instead of breaking the pool creation.
        let conn = ConnectionString::parse(&config.uri).map_err(exec::map_error)?;
        log::info!("MongoDB client created");
        Ok(Arc::new(MongoPool { config, conn, client: OnceCell::new() }))
    }
}

/// The `MongoClient` of one connection.
pub struct MongoPool {
    config: MongoClientConfig,
    conn: ConnectionString,
    client: OnceCell<Client>,
}

impl MongoPool {
    /// The client, created on first use.
    pub async fn client(&self) -> DriverResult<&Client> {
        self.client.get_or_try_init(|| create_client(&self.config, self.conn.clone())).await
    }

    /// The parsed command of a statement, or editor text parsed now.
    fn command(statement: &Statement) -> DriverResult<MongoCommand> {
        if let Some(cmd) = statement.native::<MongoCommand>() {
            return Ok(cmd.clone());
        }
        match statement {
            Statement::Sql(text) => parse_mongo_command(text).map_err(|e| DriverError::new(e.message)),
            Statement::Native(_) => Err(DriverError::new("Commande MongoDB invalide.")),
        }
    }
}

#[async_trait]
impl DriverPool for MongoPool {
    fn kind(&self) -> DbDriver {
        DbDriver::Mongodb
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    async fn ping(&self, target: Option<&str>) -> DriverResult<()> {
        exec::ping_mongo(self.client().await?, &mongo_database_name(target)).await
    }

    async fn run_statement(&self, statement: &Statement, opts: &RunOptions) -> DriverResult<ExecutionResult> {
        let cmd = Self::command(statement)?;
        let page = exec::Page { limit: f64::from(opts.limit), offset: opts.offset as f64, sort: &opts.sort };
        exec::execute_mongo(self.client().await?, &mongo_database_name(opts.target.as_deref()), &cmd, &page).await
    }

    async fn count(&self, sql: &str, target: Option<&str>) -> DriverResult<Option<f64>> {
        let cmd = parse_mongo_command(sql).map_err(|e| DriverError::new(e.message))?;
        // Only reads are counted: never run a write twice.
        if detect_mongo_guardrail(&cmd).level > 0 {
            return Ok(None);
        }
        exec::count_mongo(self.client().await?, &mongo_database_name(target), &cmd).await
    }

    async fn schema(&self, target: Option<&str>) -> DriverResult<DbSchema> {
        exec::mongo_schema(self.client().await?, &mongo_database_name(target)).await
    }

    async fn table_count(&self, table: &str, target: Option<&str>) -> DriverResult<f64> {
        exec::count_mongo_collection(self.client().await?, &mongo_database_name(target), table).await
    }

    async fn list_databases(&self, _target: Option<&str>) -> DriverResult<Vec<String>> {
        exec::list_mongo_databases(self.client().await?).await
    }

    async fn stats(&self, target: Option<&str>) -> DriverResult<Value> {
        exec::mongo_stats(self.client().await?, &mongo_database_name(target)).await
    }

    async fn dump_table(&self, table: &str, include_data: bool, target: Option<&str>) -> DriverResult<String> {
        exec::dump_mongo_collection(self.client().await?, &mongo_database_name(target), table, include_data).await
    }

    async fn close(&self) {
        if let Some(client) = self.client.get() {
            client.clone().shutdown().immediate(true).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(host: &str) -> HostCredentials {
        split_mongo_host_credentials(host)
    }

    fn opts(host: &str) -> PoolOptions {
        PoolOptions { host: Some(host.into()), ..PoolOptions::new(DbDriver::Mongodb) }
    }

    #[test]
    fn moves_credentials_out_of_a_uri_host() {
        assert_eq!(
            split("mongodb+srv://al%40ice:p%3Ass@cluster0.example.net/?retryWrites=true"),
            HostCredentials {
                host: "mongodb+srv://cluster0.example.net/?retryWrites=true".into(),
                username: Some("al@ice".into()),
                password: Some("p:ss".into()),
            }
        );
    }

    #[test]
    fn keeps_multi_host_uris_and_their_options_intact() {
        assert_eq!(split("mongodb://u:p@h1:27017,h2:27018/?replicaSet=rs0").host, "mongodb://h1:27017,h2:27018/?replicaSet=rs0");
    }

    #[test]
    fn splits_at_the_last_at_sign() {
        assert_eq!(
            split("mongodb://u:p@ss/w0rd@h1:27017/db?authSource=admin"),
            HostCredentials {
                host: "mongodb://h1:27017/db?authSource=admin".into(),
                username: Some("u".into()),
                password: Some("p@ss/w0rd".into()),
            }
        );
    }

    #[test]
    fn leaves_plain_hosts_and_credential_free_uris_alone() {
        assert_eq!(split("db.internal"), HostCredentials { host: "db.internal".into(), username: None, password: None });
        assert_eq!(split("mongodb://h:27017/"), HostCredentials { host: "mongodb://h:27017/".into(), username: None, password: None });
    }

    #[test]
    fn split_edge_cases() {
        // Empty user, no password: neither is reported; a lone ':' gives an empty password.
        assert_eq!(split("mongodb://@h/"), HostCredentials { host: "mongodb://h/".into(), username: None, password: None });
        assert_eq!(split("mongodb://:@h/").password.as_deref(), Some(""));
        // decodeURIComponent failures keep the raw text.
        assert_eq!(split("MONGODB://a%zz:b%ff@h/").username.as_deref(), Some("a%zz"));
        assert_eq!(split("MONGODB://a%zz:b%ff@h/").password.as_deref(), Some("b%ff"));
        assert_eq!(split("  MongoDB://u@h/  ").host, "MongoDB://h/");
        assert_eq!(split("mongodb://u:%C3%A9@h/").password.as_deref(), Some("é"));
        // An '@' in the query string is not a credential separator.
        assert_eq!(split("mongodb://h/?x=a@b").host, "mongodb://h/?x=a@b");
    }

    #[test]
    fn is_mongo_uri_matches_both_schemes() {
        assert!(is_mongo_uri(Some(" mongodb+srv://x")));
        assert!(is_mongo_uri(Some("MongoDB://x")));
        assert!(!is_mongo_uri(Some("mongodb:/x")));
        assert!(!is_mongo_uri(Some("")));
        assert!(!is_mongo_uri(None));
    }

    #[test]
    fn connects_directly_to_a_single_plain_host() {
        let o = PoolOptions {
            port: Some(27018),
            username: Some("root".into()),
            password: Some("x".into()),
            ssl: true,
            ..opts("localhost")
        };
        let cfg = build_mongo_client_config(&o).unwrap();
        assert_eq!(cfg.uri, "mongodb://localhost:27018/");
        assert!(cfg.direct_connection);
        assert!(cfg.tls);
        assert_eq!(cfg.auth, Some(MongoAuth { username: "root".into(), password: "x".into() }));
    }

    #[test]
    fn defaults_to_port_27017_and_brackets_ipv6_hosts() {
        assert_eq!(build_mongo_client_config(&opts("::1")).unwrap().uri, "mongodb://[::1]:27017/");
        assert_eq!(build_mongo_client_config(&opts("[::1]")).unwrap().uri, "mongodb://[::1]:27017/");
    }

    #[test]
    fn uses_a_uri_host_as_is_without_auth_when_no_username_is_set() {
        let cfg = build_mongo_client_config(&opts("mongodb+srv://c.example.net/?authSource=admin")).unwrap();
        assert_eq!(cfg.uri, "mongodb+srv://c.example.net/?authSource=admin");
        assert!(!cfg.direct_connection);
        assert_eq!(cfg.auth, None);
    }

    #[test]
    fn never_uses_credentials_left_inside_a_stored_uri() {
        assert_eq!(build_mongo_client_config(&opts("mongodb://leak:me@h:1/")).unwrap().uri, "mongodb://h:1/");
    }

    #[test]
    fn a_missing_host_is_an_error() {
        assert_eq!(build_mongo_client_config(&opts("  ")).unwrap_err().message, "Hôte MongoDB manquant.");
    }

    #[test]
    fn prepare_parses_and_judges() {
        let (st, g) = DRIVER.prepare("db.users.find({ age: { $gt: 30 } })").unwrap();
        assert!(st.native::<MongoCommand>().is_some());
        assert_eq!(g.level, 0);
        let (_, g) = DRIVER.prepare("db.users.drop()").unwrap();
        assert!(g.level > 0);
        assert!(DRIVER.prepare("db.users.find(").is_err());
    }

    #[tokio::test]
    async fn connect_is_lazy_and_validates_the_uri() {
        let ctx = ConnectContext { database_path: String::new(), sqlite_allowed_dir: None };
        let pool = DRIVER.connect(&opts("127.0.0.1"), &ctx).await.unwrap();
        pool.close().await;
        assert!(DRIVER.connect(&opts("mongodb://h:notaport/"), &ctx).await.is_err());
    }
}
