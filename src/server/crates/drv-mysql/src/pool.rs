//! A small mysql2 pool equivalent (`createPool({ connectionLimit: 5,
//! connectTimeout: 10000 })`): at most 5 connections, requests wait for a
//! free one without limit (`waitForConnections`, `queueLimit: 0`), idle
//! connections closed after 60 s (`idleTimeout`), connections destroyed
//! instead of reused on request (`conn.destroy()`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use chrono::Local;
use dblumi_driver::{DbDriver, DriverError, DriverResult, ExecutionResult, PoolOptions, QueryColumn, Row};
use mysql_async::prelude::Queryable;
use mysql_async::{Conn, Opts, OptsBuilder, SslOpts};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::error::{is_fatal, mysql_error, timeout_error};
use crate::value::convert;

pub const CONNECTION_LIMIT: usize = 5;
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// mysql2 drops a pooled connection as soon as its socket closes; we cannot
/// see that without I/O, so a connection idle for longer than this is pinged
/// before reuse and replaced when the server closed it.
const PING_AFTER: Duration = Duration::from_secs(5);

pub(crate) const KIND: DbDriver = DbDriver::Mysql;

struct Idle {
    conn: Conn,
    since: Instant,
}

pub(crate) struct Inner {
    opts: Opts,
    host: String,
    port: u16,
    idle: Mutex<Vec<Idle>>,
    slots: Arc<Semaphore>,
    closed: AtomicBool,
}

/// The pool of one MySQL connection.
#[derive(Clone)]
pub struct MysqlPool {
    pub(crate) inner: Arc<Inner>,
}

/// Connection settings of `createPool`: only the options that are set are
/// passed (mysql2 defaults: `localhost`, 3306, no database, empty user).
pub fn build_opts(opts: &PoolOptions) -> (Opts, String, u16) {
    let set = |v: &Option<String>| v.clone().filter(|s| !s.is_empty());
    let host = set(&opts.host).unwrap_or_else(|| "localhost".into());
    let port = opts.port.filter(|p| *p != 0).and_then(|p| u16::try_from(p).ok()).unwrap_or(3306);
    let mut builder = OptsBuilder::default()
        .ip_or_hostname(host.clone())
        .tcp_port(port)
        .user(set(&opts.username))
        .pass(set(&opts.password))
        .db_name(set(&opts.database))
        .prefer_socket(false)
        // mysql2's default flags include FOUND_ROWS: UPDATE reports matched rows.
        .client_found_rows(true)
        .stmt_cache_size(0);
    if opts.ssl {
        // `ssl: {}`: TLS with certificate verification (Node's default CAs).
        builder = builder.ssl_opts(SslOpts::default());
    }
    (Opts::from(builder), host, port)
}

impl MysqlPool {
    /// No connection is opened until the first [`MysqlPool::acquire`].
    pub fn new(opts: &PoolOptions) -> Self {
        if opts.ssl {
            let _ = rustls::crypto::ring::default_provider().install_default();
        }
        let (opts, host, port) = build_opts(opts);
        let inner = Arc::new(Inner {
            opts,
            host,
            port,
            idle: Mutex::new(Vec::new()),
            slots: Arc::new(Semaphore::new(CONNECTION_LIMIT)),
            closed: AtomicBool::new(false),
        });
        spawn_reaper(Arc::downgrade(&inner));
        Self { inner }
    }

    fn closed_error() -> DriverError {
        DriverError::new("Pool is closed.").with_code("POOL_CLOSED")
    }

    /// `pool.getConnection()`: an idle connection or a new one.
    pub async fn acquire(&self) -> DriverResult<MysqlConn> {
        let inner = &self.inner;
        if inner.closed.load(Ordering::SeqCst) {
            return Err(Self::closed_error());
        }
        let permit = inner.slots.clone().acquire_owned().await.map_err(|_| Self::closed_error())?;
        loop {
            let entry = inner.idle.lock().unwrap_or_else(|e| e.into_inner()).pop();
            let Some(Idle { mut conn, since }) = entry else { break };
            if since.elapsed() >= IDLE_TIMEOUT {
                continue;
            }
            if since.elapsed() >= PING_AFTER && conn.ping().await.is_err() {
                continue;
            }
            return Ok(MysqlConn { conn: Some(conn), broken: false, permit: Some(permit), pool: inner.clone() });
        }
        let conn = self.connect().await?;
        Ok(MysqlConn { conn: Some(conn), broken: false, permit: Some(permit), pool: inner.clone() })
    }

    async fn connect(&self) -> DriverResult<Conn> {
        let inner = &self.inner;
        match tokio::time::timeout(CONNECT_TIMEOUT, Conn::new(inner.opts.clone())).await {
            Err(_) => Err(timeout_error()),
            Ok(Err(e)) => Err(mysql_error(&e, &inner.host, inner.port)),
            Ok(Ok(conn)) => Ok(conn),
        }
    }

    /// `pool.end()`: idle connections are closed now, busy ones when released.
    pub fn end(&self) {
        self.inner.closed.store(true, Ordering::SeqCst);
        let idle: Vec<Idle> = std::mem::take(&mut *self.inner.idle.lock().unwrap_or_else(|e| e.into_inner()));
        for entry in idle {
            disconnect(entry.conn);
        }
        self.inner.slots.close();
    }

    /// Connections currently idle in the pool (tests, diagnostics).
    pub fn idle_count(&self) -> usize {
        self.inner.idle.lock().unwrap_or_else(|e| e.into_inner()).len()
    }
}

fn disconnect(conn: Conn) {
    if tokio::runtime::Handle::try_current().is_ok() {
        tokio::spawn(async move {
            let _ = conn.disconnect().await;
        });
    }
}

/// Closes connections idle for more than 60 s, while the pool lives.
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
            let expired: Vec<Idle> = {
                let mut idle = inner.idle.lock().unwrap_or_else(|e| e.into_inner());
                let (keep, expired) = std::mem::take(&mut *idle).into_iter().partition(|e| e.since.elapsed() < IDLE_TIMEOUT);
                *idle = keep;
                expired
            };
            for entry in expired {
                disconnect(entry.conn);
            }
        }
    });
}

/// A connection checked out of a [`MysqlPool`] (`PoolConnection`). Dropping it
/// without [`MysqlConn::release`] destroys it.
pub struct MysqlConn {
    conn: Option<Conn>,
    /// Set after a network/protocol failure: never pooled again.
    broken: bool,
    permit: Option<OwnedSemaphorePermit>,
    pool: Arc<Inner>,
}

impl MysqlConn {
    /// The underlying mysql_async connection.
    pub fn conn(&mut self) -> DriverResult<&mut Conn> {
        self.conn.as_mut().ok_or_else(|| DriverError::new("Connection was released"))
    }

    /// `conn.query(sql)`: text protocol, values converted like mysql2. When the
    /// text holds several statements, the first result is returned (the
    /// others are still read, and their errors reported).
    pub async fn query(&mut self, sql: &str) -> DriverResult<QueryOutput> {
        let (host, port) = (self.pool.host.clone(), self.pool.port);
        let conn = self.conn()?;
        match run_text(conn, sql).await {
            Ok(raw) => convert_output(raw),
            Err(e) => {
                if is_fatal(&e) {
                    self.broken = true;
                }
                Err(mysql_error(&e, &host, port))
            }
        }
    }

    /// `conn.query(sql, values)`: `?` placeholders substituted client-side.
    pub async fn query_params(&mut self, sql: &str, params: &[serde_json::Value]) -> DriverResult<QueryOutput> {
        let sql = crate::format::format(sql, params);
        self.query(&sql).await
    }

    /// `conn.release()` or, when `destroy`, `conn.destroy()`.
    pub fn release(mut self, destroy: bool) {
        self.give_back(destroy);
    }

    fn give_back(&mut self, destroy: bool) {
        let Some(conn) = self.conn.take() else { return };
        if destroy || self.broken || self.pool.closed.load(Ordering::SeqCst) {
            drop(conn);
        } else {
            self.pool.idle.lock().unwrap_or_else(|e| e.into_inner()).push(Idle { conn, since: Instant::now() });
        }
        self.permit.take();
    }
}

impl Drop for MysqlConn {
    fn drop(&mut self) {
        self.give_back(true);
    }
}

/// One column of a result: name, type code, character set.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub name: String,
    pub column_type: u8,
    pub charset: u16,
}

/// What mysql2's `conn.query` resolves to: `[rows, fields]` for a result
/// set, a `ResultSetHeader` (no fields) for anything else.
#[derive(Debug, Clone, Default)]
pub struct QueryOutput {
    /// `None` for a statement that answers an OK packet (DML, DDL, SET…).
    pub fields: Option<Vec<Field>>,
    pub rows: Vec<Row>,
    pub affected_rows: u64,
}

impl QueryOutput {
    /// `runMySQLOn`: columns typed `String(field.type)`; `rowCount` is the row
    /// count of a result set, `affectedRows` of a DML statement.
    pub fn into_execution(self, duration_ms: u64) -> ExecutionResult {
        let (columns, row_count) = match &self.fields {
            Some(fields) => (
                fields.iter().map(|f| QueryColumn::new(f.name.clone(), f.column_type.to_string())).collect(),
                self.rows.len() as u64,
            ),
            None => (vec![], self.affected_rows),
        };
        ExecutionResult { columns, rows: self.rows, row_count, duration_ms, total: None }
    }
}

struct RawOutput {
    columns: Option<Arc<[mysql_async::Column]>>,
    rows: Vec<mysql_async::Row>,
    affected_rows: u64,
}

async fn run_text(conn: &mut Conn, sql: &str) -> Result<RawOutput, mysql_async::Error> {
    let mut result = conn.query_iter(sql).await?;
    let columns = result.columns().filter(|c| !c.is_empty());
    let affected_rows = result.affected_rows();
    let rows: Vec<mysql_async::Row> = result.collect().await?;
    // Remaining result sets (multi-statement text, CALL): read and discarded.
    result.drop_result().await?;
    Ok(RawOutput { columns, rows, affected_rows })
}

/// Converts the raw text values like mysql2's text parser.
fn convert_output(raw: RawOutput) -> DriverResult<QueryOutput> {
    let RawOutput { columns, rows: raw_rows, affected_rows } = raw;
    let Some(columns) = columns else {
        return Ok(QueryOutput { fields: None, rows: vec![], affected_rows });
    };
    let fields: Vec<Field> = columns
        .iter()
        .map(|c| Field { name: c.name_str().into_owned(), column_type: c.column_type() as u8, charset: c.character_set() })
        .collect();
    let tz = Local;
    let mut rows = Vec::with_capacity(raw_rows.len());
    for raw in &raw_rows {
        let mut row = Row::new();
        for (i, f) in fields.iter().enumerate() {
            let bytes = match raw.as_ref(i) {
                Some(mysql_async::Value::Bytes(b)) => Some(b.as_slice()),
                _ => None,
            };
            let v = convert(f.column_type, f.charset, bytes, &tz)?;
            row.insert(f.name.clone(), v);
        }
        rows.push(row);
    }
    Ok(QueryOutput { fields: Some(fields), rows, affected_rows })
}
