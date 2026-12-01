//! A small `pg.Pool` equivalent: at most 5 clients, idle clients closed after
//! 30 s, 10 s to connect, clients destroyed instead of reused on request.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use dblumi_driver::{DbDriver, DriverError, DriverResult, ExecutionResult, PoolOptions, QueryColumn, Row};
use serde_json::Value;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_postgres::{Client, Config, NoTls, SimpleQueryMessage};

use crate::text::{parse_text, pg_oid_to_type};
use crate::tls::NoVerifyTls;

pub const MAX_CLIENTS: usize = 5;
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

struct Idle {
    client: Client,
    since: Instant,
}

pub(crate) struct Inner {
    config: Config,
    tls: Option<NoVerifyTls>,
    host: String,
    port: u16,
    idle: Mutex<Vec<Idle>>,
    slots: Arc<Semaphore>,
    closed: AtomicBool,
}

/// The pool of one PostgreSQL connection.
#[derive(Clone)]
pub struct PgPool {
    pub(crate) inner: Arc<Inner>,
}

impl PgPool {
    /// `new Pool({ host, port, database: database || 'postgres', user, password,
    /// ssl, max: 5, idleTimeoutMillis: 30000, connectionTimeoutMillis: 10000 })`.
    /// No connection is opened until the first [`PgPool::acquire`].
    pub fn new(opts: &PoolOptions) -> DriverResult<Self> {
        let host = opts.host.clone().unwrap_or_else(|| "localhost".into());
        let port = opts.port.and_then(|p| u16::try_from(p).ok()).unwrap_or(5432);
        let database = opts.database.clone().filter(|d| !d.is_empty()).unwrap_or_else(|| "postgres".into());
        let user = opts.username.clone().filter(|u| !u.is_empty()).unwrap_or_else(whoami_fallback);
        let mut config = Config::new();
        config
            .host(&host)
            .port(port)
            .dbname(&database)
            .user(&user)
            .application_name("dblumi")
            .connect_timeout(CONNECT_TIMEOUT);
        if let Some(password) = opts.password.as_deref() {
            config.password(password);
        }
        let tls = if opts.ssl {
            config.ssl_mode(tokio_postgres::config::SslMode::Require);
            Some(NoVerifyTls::new().map_err(|e| DriverError::new(e.to_string()))?)
        } else {
            config.ssl_mode(tokio_postgres::config::SslMode::Disable);
            None
        };
        let inner = Arc::new(Inner {
            config,
            tls,
            host,
            port,
            idle: Mutex::new(Vec::new()),
            slots: Arc::new(Semaphore::new(MAX_CLIENTS)),
            closed: AtomicBool::new(false),
        });
        spawn_reaper(Arc::downgrade(&inner));
        Ok(Self { inner })
    }

    /// `pool.connect()`: an idle client or a new one.
    pub async fn acquire(&self) -> DriverResult<PgClient> {
        let inner = &self.inner;
        if inner.closed.load(Ordering::SeqCst) {
            return Err(DriverError::new("Cannot use a pool after calling end on the pool"));
        }
        let permit = tokio::time::timeout(CONNECT_TIMEOUT, inner.slots.clone().acquire_owned())
            .await
            .map_err(|_| DriverError::new("timeout exceeded when trying to connect"))?
            .map_err(|_| DriverError::new("Cannot use a pool after calling end on the pool"))?;
        let reused = {
            let mut idle = inner.idle.lock().unwrap();
            let mut found = None;
            while let Some(entry) = idle.pop() {
                if !entry.client.is_closed() && entry.since.elapsed() < IDLE_TIMEOUT {
                    found = Some(entry.client);
                    break;
                }
            }
            found
        };
        let client = match reused {
            Some(c) => c,
            None => self.connect().await?,
        };
        Ok(PgClient { client: Some(client), permit: Some(permit), pool: self.inner.clone() })
    }

    async fn connect(&self) -> DriverResult<Client> {
        let inner = &self.inner;
        let attempt = async {
            match &inner.tls {
                Some(tls) => {
                    let (client, connection) = inner.config.connect(tls.clone()).await?;
                    tokio::spawn(async move {
                        if let Err(e) = connection.await {
                            log::error!("pg pool error: {e}");
                        }
                    });
                    Ok::<_, tokio_postgres::Error>(client)
                }
                None => {
                    let (client, connection) = inner.config.connect(NoTls).await?;
                    tokio::spawn(async move {
                        if let Err(e) = connection.await {
                            log::error!("pg pool error: {e}");
                        }
                    });
                    Ok(client)
                }
            }
        };
        match tokio::time::timeout(CONNECT_TIMEOUT, attempt).await {
            Err(_) => Err(DriverError::new("Connection terminated due to connection timeout")),
            Ok(Err(e)) => Err(pg_error_at(&e, &inner.host, inner.port)),
            Ok(Ok(client)) => Ok(client),
        }
    }

    /// `pool.end()`: idle clients are closed now, busy ones when released.
    pub fn end(&self) {
        self.inner.closed.store(true, Ordering::SeqCst);
        self.inner.idle.lock().unwrap().clear();
        self.inner.slots.close();
    }

    /// Clients currently idle in the pool (tests, diagnostics).
    pub fn idle_count(&self) -> usize {
        self.inner.idle.lock().unwrap().len()
    }
}

fn whoami_fallback() -> String {
    std::env::var("PGUSER").or_else(|_| std::env::var("USER")).or_else(|_| std::env::var("USERNAME")).unwrap_or_default()
}

/// Closes clients idle for more than 30 s, while the pool lives.
fn spawn_reaper(inner: Weak<Inner>) {
    if tokio::runtime::Handle::try_current().is_err() {
        return;
    }
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            let Some(inner) = inner.upgrade() else { return };
            if inner.closed.load(Ordering::SeqCst) {
                return;
            }
            inner.idle.lock().unwrap().retain(|e| e.since.elapsed() < IDLE_TIMEOUT && !e.client.is_closed());
        }
    });
}

/// A client checked out of a [`PgPool`] (`PoolClient`). Dropping it without
/// [`PgClient::release`] destroys the connection.
pub struct PgClient {
    client: Option<Client>,
    permit: Option<OwnedSemaphorePermit>,
    pool: Arc<Inner>,
}

impl PgClient {
    /// The underlying tokio-postgres client (binary protocol, typed params).
    pub fn client(&self) -> &Client {
        self.client.as_ref().expect("client present until released")
    }

    /// `client.query(sql)` as node-pg runs it without parameters (simple
    /// protocol, text values parsed by pg-types).
    pub async fn query(&self, sql: &str) -> DriverResult<QueryOutput> {
        run_text(self.client(), sql).await.map_err(|e| pg_error_at(&e, &self.pool.host, self.pool.port))
    }

    /// `client.query(sql, params)`: `$n` placeholders bound to JSON values
    /// (sent as text literals, like node-pg's untyped text parameters).
    pub async fn query_params(&self, sql: &str, params: &[Value]) -> DriverResult<QueryOutput> {
        let bound = crate::params::bind(sql, params)?;
        self.query(&bound).await
    }

    /// `client.release(destroy)`.
    pub fn release(mut self, destroy: bool) {
        self.give_back(destroy);
    }

    fn give_back(&mut self, destroy: bool) {
        let Some(client) = self.client.take() else { return };
        if !destroy && !client.is_closed() && !self.pool.closed.load(Ordering::SeqCst) {
            self.pool.idle.lock().unwrap().push(Idle { client, since: Instant::now() });
        }
        self.permit.take();
    }
}

impl Drop for PgClient {
    fn drop(&mut self) {
        self.give_back(true);
    }
}

/// One `QueryResult` of node-pg.
#[derive(Debug, Clone, Default)]
pub struct QueryOutput {
    /// `fields`: name and type OID (0 when unknown).
    pub fields: Vec<(String, u32)>,
    pub rows: Vec<Row>,
    /// `rowCount ?? rows.length`.
    pub row_count: u64,
}

impl QueryOutput {
    pub fn into_execution(self, duration_ms: u64) -> ExecutionResult {
        ExecutionResult {
            columns: self.fields.iter().map(|(n, oid)| QueryColumn::new(n.clone(), pg_oid_to_type(*oid))).collect(),
            rows: self.rows,
            row_count: self.row_count,
            duration_ms,
            total: None,
        }
    }
}

/// Runs `sql` with the simple protocol. Column type OIDs come from a prior
/// `Parse` (`prepare`), which never executes anything; when it fails (several
/// statements, syntax error…) the simple query reports the real outcome.
async fn run_text(client: &Client, sql: &str) -> Result<QueryOutput, tokio_postgres::Error> {
    let oids: Option<Vec<u32>> = match client.prepare(sql).await {
        Ok(st) => Some(st.columns().iter().map(|c| c.type_().oid()).collect()),
        Err(_) => None,
    };
    let messages = client.simple_query(sql).await?;
    let mut results: Vec<QueryOutput> = Vec::new();
    let mut current = QueryOutput::default();
    let mut has_current = false;
    for message in messages {
        match message {
            SimpleQueryMessage::RowDescription(columns) => {
                current.fields = columns
                    .iter()
                    .enumerate()
                    .map(|(i, c)| (c.name().to_string(), oids.as_ref().and_then(|o| o.get(i).copied()).unwrap_or(25)))
                    .collect();
                has_current = true;
            }
            SimpleQueryMessage::Row(row) => {
                let mut out = Row::new();
                for (i, (name, oid)) in current.fields.iter().enumerate() {
                    let v = match row.get(i) {
                        None => Value::Null,
                        Some(text) => parse_text(*oid, text),
                    };
                    out.insert(name.clone(), v);
                }
                current.rows.push(out);
            }
            SimpleQueryMessage::CommandComplete(n) => {
                current.row_count = n;
                results.push(std::mem::take(&mut current));
                has_current = false;
            }
            _ => {}
        }
    }
    if has_current {
        results.push(current);
    }
    Ok(match results.len() {
        0 => QueryOutput::default(),
        // node-pg answers an array of results: no fields/rows, rowCount 0.
        1 => results.pop().unwrap_or_default(),
        _ => QueryOutput::default(),
    })
}

/// A node-pg error: the server's message, SQLSTATE code and DETAIL.
pub fn pg_error(e: &tokio_postgres::Error) -> DriverError {
    pg_error_at(e, "", 0)
}

fn pg_error_at(e: &tokio_postgres::Error, host: &str, port: u16) -> DriverError {
    if let Some(db) = e.as_db_error() {
        let mut err = DriverError::new(db.message()).with_code(db.code().code());
        if let Some(detail) = db.detail() {
            err = err.with_detail(detail);
        }
        return err;
    }
    if e.is_closed() {
        return DriverError::new("Connection terminated unexpectedly");
    }
    let io = std::error::Error::source(e).and_then(|s| s.downcast_ref::<std::io::Error>());
    if let Some(io) = io {
        match io.kind() {
            std::io::ErrorKind::ConnectionRefused => {
                return DriverError::new(format!("connect ECONNREFUSED {host}:{port}")).with_code("ECONNREFUSED")
            }
            std::io::ErrorKind::TimedOut => {
                return DriverError::new("Connection terminated due to connection timeout")
            }
            _ => {}
        }
        let text = io.to_string().to_lowercase();
        if text.contains("lookup") || text.contains("no such host") || text.contains("name or service not known") {
            return DriverError::new(format!("getaddrinfo ENOTFOUND {host}")).with_code("ENOTFOUND");
        }
        return DriverError::new(io.to_string());
    }
    DriverError::new(e.to_string())
}

pub(crate) const KIND: DbDriver = DbDriver::Postgresql;
