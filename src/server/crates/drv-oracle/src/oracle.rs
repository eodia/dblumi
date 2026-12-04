//! The Oracle pool on top of sibyl (OCI, Oracle Instant Client).
//!
//! sibyl's sessions and statements borrow one another and are not known to be
//! `Send`, so every connection lives on its own thread (a current-thread tokio
//! runtime owning the OCI environment and session) and is driven through a
//! channel of [`Cmd`]s. Only owned, `Send` data crosses the channel.

use std::any::Any;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use dblumi_driver::executor::{inject_oracle_limit, leaves_session_clean};
use dblumi_driver::value::{buffer_json, js_num, js_string};
use dblumi_driver::{
    async_trait, BatchHooks, BatchOptions, DbDriver, DbSchema, DriverError, DriverPool, DriverResult, ExecutionResult,
    PoolOptions, QueryColumn, Row, RunOptions, Session, Statement,
};
use serde_json::Value;
use sibyl::{ColumnType, ToSql};
use tokio::sync::{mpsc, oneshot, OwnedSemaphorePermit, Semaphore};

use crate::convert::{self, bind_value, BindValue};

const KIND: DbDriver = DbDriver::Oracle;

/// `poolMax: 5`.
pub const MAX_CONNECTIONS: usize = 5;
/// `poolTimeout: 30`: idle connections are closed after 30 s.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// `connectTimeout: 10`.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// node-oracledb's default `queueTimeout` (60 s) when all connections are busy.
pub const QUEUE_TIMEOUT: Duration = Duration::from_secs(60);
/// Largest LONG / LONG RAW value fetched (sibyl defaults to 32 KiB).
const MAX_LONG_SIZE: u32 = 1 << 20;

const CLOSED_POOL: &str = "NJS-065: connection pool was closed";
const CLOSED_CONNECTION: &str = "NJS-003: invalid or closed connection";

/// node-oracledb's `err.message` / `err.code` of a sibyl error.
pub fn ora_error(e: &sibyl::Error) -> DriverError {
    match e {
        sibyl::Error::Oracle(code, _) => DriverError::new(e.to_string()).with_code(convert::ora_code(*code)),
        other => DriverError::new(other.to_string()),
    }
}

/// Result of one statement: column names (already de-duplicated), their
/// `dbTypeName`, the rows (`outFormat: OBJECT`) and `rowsAffected ?? rows.length`.
#[derive(Debug, Clone, Default)]
pub struct QueryOutput {
    pub names: Vec<String>,
    pub types: Vec<String>,
    pub rows: Vec<Row>,
    pub row_count: u64,
}

impl QueryOutput {
    pub fn into_execution(self, duration_ms: u64) -> ExecutionResult {
        ExecutionResult {
            columns: self.names.iter().zip(&self.types).map(|(n, t)| QueryColumn::new(n.clone(), t.clone())).collect(),
            rows: self.rows,
            row_count: self.row_count,
            duration_ms,
            total: None,
        }
    }

    pub(crate) fn first(&self, column: usize) -> Value {
        let Some(name) = self.names.get(column) else { return Value::Null };
        self.rows.first().and_then(|r| r.get(name)).cloned().unwrap_or(Value::Null)
    }
}

enum Cmd {
    Run { sql: String, binds: Vec<BindValue>, commit: bool, reply: oneshot::Sender<DriverResult<QueryOutput>> },
    Commit(oneshot::Sender<DriverResult<()>>),
    /// `None`: fire and forget (connection going back to the pool).
    Rollback(Option<oneshot::Sender<DriverResult<()>>>),
    Ping(oneshot::Sender<DriverResult<()>>),
}

/// One OCI session on its dedicated thread; dropping it logs off.
struct Conn {
    tx: mpsc::UnboundedSender<Cmd>,
}

impl Conn {
    async fn open(connect_string: &str, user: &str, password: &str) -> DriverResult<Self> {
        let (tx, rx) = mpsc::unbounded_channel();
        let (ready_tx, ready_rx) = oneshot::channel();
        let (db, user, password) = (connect_string.to_string(), user.to_string(), password.to_string());
        std::thread::Builder::new()
            .name("dblumi-oracle".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                    Ok(rt) => rt,
                    Err(e) => {
                        let _ = ready_tx.send(Err(DriverError::new(e.to_string())));
                        return;
                    }
                };
                rt.block_on(serve(db, user, password, ready_tx, rx));
            })
            .map_err(|e| DriverError::new(e.to_string()))?;
        match tokio::time::timeout(CONNECT_TIMEOUT, ready_rx).await {
            Err(_) => Err(DriverError::new(format!(
                "NJS-510: connection to host {connect_string} timed out. Request exceeded \"connectTimeout\" of {} seconds.",
                CONNECT_TIMEOUT.as_secs()
            ))),
            Ok(Err(_)) => Err(DriverError::new(CLOSED_CONNECTION)),
            Ok(Ok(Err(e))) => Err(e),
            Ok(Ok(Ok(()))) => Ok(Self { tx }),
        }
    }

    fn is_open(&self) -> bool {
        !self.tx.is_closed()
    }

    async fn call<T>(&self, make: impl FnOnce(oneshot::Sender<DriverResult<T>>) -> Cmd) -> DriverResult<T> {
        let (reply, rx) = oneshot::channel();
        self.tx.send(make(reply)).map_err(|_| DriverError::new(CLOSED_CONNECTION))?;
        rx.await.map_err(|_| DriverError::new(CLOSED_CONNECTION))?
    }

    async fn run(&self, sql: &str, binds: Vec<BindValue>, commit: bool) -> DriverResult<QueryOutput> {
        let sql = sql.to_string();
        self.call(|reply| Cmd::Run { sql, binds, commit, reply }).await
    }
}

async fn serve(
    db: String,
    user: String,
    password: String,
    ready: oneshot::Sender<DriverResult<()>>,
    mut rx: mpsc::UnboundedReceiver<Cmd>,
) {
    let env = match sibyl::Environment::new() {
        Ok(env) => env,
        Err(e) => {
            let _ = ready.send(Err(ora_error(&e)));
            return;
        }
    };
    let session = match env.connect(&db, &user, &password).await {
        Ok(session) => session,
        Err(e) => {
            let _ = ready.send(Err(ora_error(&e)));
            return;
        }
    };
    if ready.send(Ok(())).is_err() {
        return;
    }
    while let Some(cmd) = rx.recv().await {
        match cmd {
            Cmd::Run { sql, binds, commit, reply } => {
                let mut result = execute(&session, &sql, &binds).await;
                if commit && result.is_ok() {
                    if let Err(e) = session.commit().await {
                        result = Err(e);
                    }
                }
                let _ = reply.send(result.map_err(|e| ora_error(&e)));
            }
            Cmd::Commit(reply) => {
                let _ = reply.send(session.commit().await.map_err(|e| ora_error(&e)));
            }
            Cmd::Rollback(reply) => {
                let result = session.rollback().await.map_err(|e| ora_error(&e));
                if let Some(reply) = reply {
                    let _ = reply.send(result);
                }
            }
            Cmd::Ping(reply) => {
                let _ = reply.send(session.ping().await.map_err(|e| ora_error(&e)));
            }
        }
    }
}

/// The bind arguments of one execution (built again for each attempt: sibyl
/// takes them by value).
fn bind_args<'a>(session: &'a sibyl::Session<'a>, binds: &'a [BindValue]) -> sibyl::Result<Vec<Box<dyn ToSql + 'a>>> {
    let mut args: Vec<Box<dyn ToSql + 'a>> = Vec::with_capacity(binds.len());
    for bind in binds {
        args.push(match bind {
            BindValue::Null => Box::new(None::<&str>),
            BindValue::Int(i) => Box::new(*i),
            BindValue::Decimal { text, format } => Box::new(sibyl::Number::from_string(text, format, session)?),
            BindValue::Double(f) => Box::new(*f),
            BindValue::Text(s) => Box::new(s.as_str()),
            BindValue::Bytes(b) => Box::new(b.as_slice()),
        });
    }
    Ok(args)
}

fn is_not_a_query(e: &sibyl::Error) -> bool {
    matches!(e, sibyl::Error::Interface(m) if m.starts_with("Use `execute`"))
}

/// `connection.execute(sql, binds, { outFormat: OBJECT })` without commit.
async fn execute(session: &sibyl::Session<'_>, sql: &str, binds: &[BindValue]) -> sibyl::Result<QueryOutput> {
    let mut stmt = session.prepare(sql).await?;
    stmt.set_max_long_size(MAX_LONG_SIZE);
    let queried = if binds.is_empty() {
        stmt.query(()).await
    } else {
        let mut args = bind_args(session, binds)?;
        let refs: Vec<&mut dyn ToSql> = args.iter_mut().map(|a| &mut **a as &mut dyn ToSql).collect();
        stmt.query(refs).await
    };
    let rows = match queried {
        Ok(rows) => rows,
        Err(e) if is_not_a_query(&e) => {
            let affected = if binds.is_empty() {
                stmt.execute(()).await?
            } else {
                let mut args = bind_args(session, binds)?;
                let refs: Vec<&mut dyn ToSql> = args.iter_mut().map(|a| &mut **a as &mut dyn ToSql).collect();
                stmt.execute(refs).await?
            };
            return Ok(QueryOutput { row_count: affected as u64, ..QueryOutput::default() });
        }
        Err(e) => return Err(e),
    };
    let count = stmt.column_count()?;
    let mut raw_names = Vec::with_capacity(count);
    let mut types = Vec::with_capacity(count);
    let mut kinds = Vec::with_capacity(count);
    for i in 0..count {
        let Some(col) = stmt.column(i) else {
            raw_names.push(String::new());
            types.push("unknown".to_string());
            kinds.push(ColumnType::Unknown);
            continue;
        };
        let kind = col.data_type()?;
        raw_names.push(col.name()?.to_string());
        types.push(db_type_name(&kind, col.type_name().unwrap_or("")));
        kinds.push(kind);
    }
    let names = convert::dedup_names(&raw_names);
    let mut out_rows = Vec::new();
    while let Some(row) = rows.next().await? {
        let mut values = Vec::with_capacity(count);
        for (i, kind) in kinds.iter().enumerate() {
            values.push(fetch_value(&row, i, kind).await?);
        }
        out_rows.push(convert::make_row(&names, values));
    }
    let row_count = out_rows.len() as u64;
    Ok(QueryOutput { names, types, rows: out_rows, row_count })
}

/// node-oracledb's `metaData[].dbTypeName`.
fn db_type_name(kind: &ColumnType, type_name: &str) -> String {
    match kind {
        ColumnType::Cursor => "CURSOR".into(),
        ColumnType::Unknown if !type_name.is_empty() => type_name.to_string(),
        ColumnType::Unknown => "unknown".into(),
        other => other.to_string(),
    }
}

/// One column value as node-oracledb returns it by default (see the crate docs).
async fn fetch_value<'a>(row: &'a sibyl::Row<'a>, i: usize, kind: &ColumnType) -> sibyl::Result<Value> {
    if row.is_null(i) {
        return Ok(Value::Null);
    }
    Ok(match kind {
        ColumnType::Char
        | ColumnType::NChar
        | ColumnType::Varchar
        | ColumnType::NVarchar
        | ColumnType::Long
        | ColumnType::RowID => row.get::<Option<String>, _>(i)?.map(Value::String).unwrap_or(Value::Null),
        ColumnType::Number => row.get::<Option<String>, _>(i)?.map(|t| convert::number_value(&t)).unwrap_or(Value::Null),
        ColumnType::BinaryFloat => row.get::<Option<f32>, _>(i)?.map(|f| js_num(f64::from(f))).unwrap_or(Value::Null),
        ColumnType::BinaryDouble => row.get::<Option<f64>, _>(i)?.map(js_num).unwrap_or(Value::Null),
        ColumnType::Date => match row.get::<Option<sibyl::Date>, _>(i)? {
            Some(d) => {
                let (y, mo, day, h, mi, s) = d.date_and_time();
                convert::local_date_json(i64::from(y), mo.into(), day.into(), h.into(), mi.into(), s.into(), 0)
            }
            None => Value::Null,
        },
        ColumnType::Timestamp => match row.get::<Option<sibyl::Timestamp>, _>(i)? {
            Some(ts) => {
                let (y, mo, day, h, mi, s, ns) = ts.date_and_time()?;
                convert::local_date_json(i64::from(y), mo.into(), day.into(), h.into(), mi.into(), s.into(), ns / 1_000_000)
            }
            None => Value::Null,
        },
        ColumnType::TimestampWithTimeZone => match row.get::<Option<sibyl::TimestampTZ>, _>(i)? {
            Some(ts) => {
                let (y, mo, day, h, mi, s, ns) = ts.date_and_time()?;
                let (oh, om) = ts.tz_offset()?;
                let offset = i64::from(oh) * 60 + i64::from(om);
                convert::utc_date_json(i64::from(y), mo.into(), day.into(), h.into(), mi.into(), s.into(), ns / 1_000_000, offset)
            }
            None => Value::Null,
        },
        ColumnType::TimestampWithLocalTimeZone => match row.get::<Option<sibyl::TimestampLTZ>, _>(i)? {
            Some(ts) => {
                let (y, mo, day, h, mi, s, ns) = ts.date_and_time()?;
                let (oh, om) = ts.tz_offset()?;
                let offset = i64::from(oh) * 60 + i64::from(om);
                convert::utc_date_json(i64::from(y), mo.into(), day.into(), h.into(), mi.into(), s.into(), ns / 1_000_000, offset)
            }
            None => Value::Null,
        },
        ColumnType::IntervalYearToMonth => match row.get::<Option<sibyl::IntervalYM>, _>(i)? {
            Some(iv) => {
                let (y, m) = iv.duration()?;
                convert::interval_ym_json(y, m)
            }
            None => Value::Null,
        },
        ColumnType::IntervalDayToSecond => match row.get::<Option<sibyl::IntervalDS>, _>(i)? {
            Some(iv) => {
                let (d, h, mi, s, ns) = iv.duration()?;
                convert::interval_ds_json(d, h, mi, s, ns)
            }
            None => Value::Null,
        },
        ColumnType::Raw | ColumnType::LongRaw => {
            row.get::<Option<&[u8]>, _>(i)?.map(buffer_json).unwrap_or(Value::Null)
        }
        ColumnType::Blob => match row.get::<Option<sibyl::BLOB>, _>(i)? {
            Some(lob) => {
                let len = lob.len().await?;
                let mut data = Vec::with_capacity(len);
                lob.read(0, len, &mut data).await?;
                buffer_json(&data)
            }
            None => Value::Null,
        },
        ColumnType::Clob | ColumnType::NClob => match row.get::<Option<sibyl::CLOB>, _>(i)? {
            Some(lob) => {
                let len = lob.len().await?;
                let mut text = String::new();
                lob.read(0, len, &mut text).await?;
                Value::String(text)
            }
            None => Value::Null,
        },
        ColumnType::Cursor => Value::Null,
        ColumnType::Unknown => row.get::<Option<String>, _>(i).ok().flatten().map(Value::String).unwrap_or(Value::Null),
    })
}

struct Idle {
    conn: Conn,
    since: Instant,
}

struct Inner {
    connect_string: String,
    user: String,
    password: String,
    idle: Mutex<Vec<Idle>>,
    slots: Arc<Semaphore>,
    closed: AtomicBool,
}

/// `oracledb.createPool({ user, password, connectString, poolMax: 5, poolMin: 0,
/// poolTimeout: 30, connectTimeout: 10 })`. Connections are opened lazily.
#[derive(Clone)]
pub struct OraclePool {
    inner: Arc<Inner>,
}

impl OraclePool {
    pub fn new(opts: &PoolOptions) -> Self {
        let inner = Arc::new(Inner {
            connect_string: convert::connect_string(opts),
            user: opts.username.clone().unwrap_or_default(),
            password: opts.password.clone().unwrap_or_default(),
            idle: Mutex::new(Vec::new()),
            slots: Arc::new(Semaphore::new(MAX_CONNECTIONS)),
            closed: AtomicBool::new(false),
        });
        spawn_reaper(Arc::downgrade(&inner));
        Self { inner }
    }

    /// `pool.getConnection()`: an idle connection or a new one.
    pub async fn acquire(&self) -> DriverResult<OracleConn> {
        let inner = &self.inner;
        if inner.closed.load(Ordering::SeqCst) {
            return Err(DriverError::new(CLOSED_POOL));
        }
        let permit = tokio::time::timeout(QUEUE_TIMEOUT, inner.slots.clone().acquire_owned())
            .await
            .map_err(|_| {
                DriverError::new(format!(
                    "NJS-040: connection request timeout. Request exceeded \"queueTimeout\" of {}",
                    QUEUE_TIMEOUT.as_millis()
                ))
            })?
            .map_err(|_| DriverError::new(CLOSED_POOL))?;
        let reused = {
            let mut idle = inner.idle.lock().unwrap_or_else(|p| p.into_inner());
            let mut found = None;
            while let Some(entry) = idle.pop() {
                if entry.conn.is_open() && entry.since.elapsed() < IDLE_TIMEOUT {
                    found = Some(entry.conn);
                    break;
                }
            }
            found
        };
        let conn = match reused {
            Some(conn) => conn,
            None => Conn::open(&inner.connect_string, &inner.user, &inner.password).await?,
        };
        Ok(OracleConn { conn: Some(conn), _permit: Some(permit), pool: inner.clone() })
    }

    pub fn end(&self) {
        self.inner.closed.store(true, Ordering::SeqCst);
        self.inner.slots.close();
        self.inner.idle.lock().unwrap_or_else(|p| p.into_inner()).clear();
    }
}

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
            inner
                .idle
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .retain(|e| e.since.elapsed() < IDLE_TIMEOUT && e.conn.is_open());
        }
    });
}

/// A connection checked out of an [`OraclePool`]. Dropping it without
/// [`OracleConn::release`] closes the session (rolling back its transaction).
pub struct OracleConn {
    conn: Option<Conn>,
    _permit: Option<OwnedSemaphorePermit>,
    pool: Arc<Inner>,
}

impl OracleConn {
    fn conn(&self) -> DriverResult<&Conn> {
        self.conn.as_ref().ok_or_else(|| DriverError::new(CLOSED_CONNECTION))
    }

    /// `connection.execute(sql, binds, { outFormat: OBJECT, autoCommit })`.
    pub async fn query(&self, sql: &str, binds: &[Value], auto_commit: bool) -> DriverResult<QueryOutput> {
        self.conn()?.run(sql, binds.iter().map(bind_value).collect(), auto_commit).await
    }

    pub async fn commit(&self) -> DriverResult<()> {
        self.conn()?.call(Cmd::Commit).await
    }

    pub async fn rollback(&self) -> DriverResult<()> {
        self.conn()?.call(|reply| Cmd::Rollback(Some(reply))).await
    }

    pub async fn ping(&self) -> DriverResult<()> {
        self.conn()?.call(Cmd::Ping).await
    }

    /// `connection.close({ drop })`. A reused connection is rolled back first
    /// (queued before any later command), like node-oracledb's release.
    pub fn release(mut self, destroy: bool) {
        self.give_back(destroy);
    }

    fn give_back(&mut self, destroy: bool) {
        let Some(conn) = self.conn.take() else { return };
        if !destroy
            && conn.is_open()
            && !self.pool.closed.load(Ordering::SeqCst)
            && conn.tx.send(Cmd::Rollback(None)).is_ok()
        {
            self.pool.idle.lock().unwrap_or_else(|p| p.into_inner()).push(Idle { conn, since: Instant::now() });
        }
        self._permit.take();
    }
}

impl Drop for OracleConn {
    fn drop(&mut self) {
        self.give_back(true);
    }
}

/// `runOracleOn`: `injectOracleLimit(sql, limit, offset)` without binds.
async fn run_on(conn: &OracleConn, sql: &str, limit: u32, offset: u64, auto_commit: bool) -> DriverResult<ExecutionResult> {
    let start = Instant::now();
    let out = conn.query(&inject_oracle_limit(sql, limit, offset), &[], auto_commit).await?;
    Ok(out.into_execution(start.elapsed().as_millis() as u64))
}

const SCHEMA_COLUMNS: &str = r#"
      SELECT
        c.TABLE_NAME,
        c.COLUMN_NAME,
        c.DATA_TYPE,
        c.NULLABLE,
        CASE WHEN p.COLUMN_NAME IS NOT NULL THEN 1 ELSE 0 END AS IS_PK
      FROM USER_TAB_COLUMNS c
      LEFT JOIN (
        SELECT cc.TABLE_NAME, cc.COLUMN_NAME
        FROM USER_CONSTRAINTS uc
        JOIN USER_CONS_COLUMNS cc ON cc.CONSTRAINT_NAME = uc.CONSTRAINT_NAME
        WHERE uc.CONSTRAINT_TYPE = 'P'
      ) p ON p.TABLE_NAME = c.TABLE_NAME AND p.COLUMN_NAME = c.COLUMN_NAME
      ORDER BY c.TABLE_NAME, c.COLUMN_ID
    "#;

const SCHEMA_FOREIGN_KEYS: &str = r#"
      SELECT
        uc.TABLE_NAME,
        uc.CONSTRAINT_NAME,
        cc.COLUMN_NAME,
        rc.TABLE_NAME AS REF_TABLE,
        rcc.COLUMN_NAME AS REF_COLUMN,
        uc.DELETE_RULE
      FROM USER_CONSTRAINTS uc
      JOIN USER_CONS_COLUMNS cc ON cc.CONSTRAINT_NAME = uc.CONSTRAINT_NAME
      JOIN USER_CONSTRAINTS rc ON rc.CONSTRAINT_NAME = uc.R_CONSTRAINT_NAME
      JOIN USER_CONS_COLUMNS rcc ON rcc.CONSTRAINT_NAME = uc.R_CONSTRAINT_NAME AND rcc.POSITION = cc.POSITION
      WHERE uc.CONSTRAINT_TYPE = 'R'
      ORDER BY uc.TABLE_NAME, uc.CONSTRAINT_NAME, cc.POSITION
    "#;

const FUNCTION_INFO: &str = r#"
          SELECT
            OBJECT_NAME AS name,
            OBJECT_TYPE AS kind,
            NULL AS return_type,
            NULL AS source
          FROM USER_OBJECTS
          WHERE OBJECT_NAME = :name AND OBJECT_TYPE IN ('FUNCTION', 'PROCEDURE')
          FETCH FIRST 1 ROWS ONLY
        "#;

/// The columns of a result as positional values (`outFormat: ARRAY`).
fn positional(out: &QueryOutput, row: &Row) -> Vec<Value> {
    out.names.iter().map(|n| row.get(n).cloned().unwrap_or(Value::Null)).collect()
}

/// Runs `f` on a pooled connection released normally afterwards (`finally { conn.close() }`).
macro_rules! on_conn {
    ($pool:expr, |$c:ident| $body:expr) => {{
        let $c = $pool.acquire().await?;
        let result = $body;
        $c.release(false);
        result
    }};
}

async fn schema_on(c: &OracleConn) -> DriverResult<DbSchema> {
    let cols = c.query(SCHEMA_COLUMNS, &[], false).await?;
    let fks = c.query(SCHEMA_FOREIGN_KEYS, &[], false).await?;
    Ok(convert::build_schema(&cols.rows, &fks.rows))
}

async fn function_on(c: &OracleConn, name: &str) -> DriverResult<Option<Value>> {
    let out = c.query(FUNCTION_INFO, &[Value::String(name.to_string())], false).await?;
    Ok(out.rows.first().map(|row| {
        let v = positional(&out, row);
        let at = |i: usize| v.get(i).cloned().unwrap_or(Value::Null);
        convert::function_json(&at(0), &at(1), &at(2))
    }))
}

async fn stats_on(c: &OracleConn) -> Value {
    let version = c.query("SELECT banner FROM v$version WHERE ROWNUM = 1", &[], false).await.ok().map(|o| o.first(0));
    let size = c.query("SELECT SUM(bytes) FROM user_segments", &[], false).await.ok().map(|o| o.first(0));
    convert::stats_json(version, size)
}

async fn dump_on(c: &OracleConn, table: &str, include_data: bool) -> DriverResult<String> {
    let ddl = c
        .query("SELECT DBMS_METADATA.GET_DDL('TABLE', :t) FROM DUAL", &[Value::String(table.to_string())], false)
        .await?
        .first(0);
    if !include_data {
        return Ok(convert::dump_text(table, &ddl, &[], &[]));
    }
    let data = c.query(&format!("SELECT * FROM {}", dblumi_driver::quote_ident(KIND, table)), &[], false).await?;
    Ok(convert::dump_text(table, &ddl, &data.names, &data.rows))
}

#[async_trait]
impl DriverPool for OraclePool {
    fn kind(&self) -> DbDriver {
        KIND
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    /// `SELECT 1 FROM dual`.
    async fn ping(&self, _target: Option<&str>) -> DriverResult<()> {
        on_conn!(self, |c| c.query("SELECT 1 FROM dual", &[], false).await.map(|_| ()))
    }

    /// `executeOracle` (`autoCommit: true`). The connection is dropped after
    /// an error or a statement that may leave session state behind.
    async fn run_statement(&self, statement: &Statement, opts: &RunOptions) -> DriverResult<ExecutionResult> {
        let sql = statement.sql();
        let conn = self.acquire().await?;
        let result = run_on(&conn, sql, opts.limit, opts.offset, true).await;
        conn.release(result.is_err() || !leaves_session_clean(sql, KIND));
        result
    }

    /// The whole batch in one transaction on one connection, committed at the
    /// end; a failure drops the connection (and rolls back).
    async fn run_batch(&self, statements: &[Statement], opts: &BatchOptions, hooks: &mut dyn BatchHooks) -> DriverResult<()> {
        let conn = self.acquire().await?;
        for (i, st) in statements.iter().enumerate() {
            hooks.on_start(i).await;
            match run_on(&conn, st.sql(), opts.limit, 0, false).await {
                Ok(result) => hooks.on_result(i, result).await,
                Err(e) => {
                    conn.release(true);
                    return Err(e);
                }
            }
        }
        if let Err(e) = conn.commit().await {
            conn.release(true);
            return Err(e);
        }
        conn.release(!statements.iter().all(|st| leaves_session_clean(st.sql(), KIND)));
        Ok(())
    }

    /// `getOracleSchema` (tables of the connected user).
    async fn schema(&self, _target: Option<&str>) -> DriverResult<DbSchema> {
        on_conn!(self, |c| schema_on(&c).await)
    }

    async fn function_info(&self, name: &str) -> DriverResult<Option<Value>> {
        on_conn!(self, |c| function_on(&c, name).await)
    }

    async fn table_structure(
        &self,
        schema: Option<&str>,
        table: &str,
        _target: Option<&str>,
    ) -> DriverResult<dblumi_driver::structure::TableStructure> {
        on_conn!(self, |c| crate::structure::table_structure(&c, schema, table).await)
    }

    /// Schemas (users) visible to the connected user.
    async fn list_databases(&self, _target: Option<&str>) -> DriverResult<Vec<String>> {
        on_conn!(self, |c| c.query("SELECT USERNAME FROM ALL_USERS ORDER BY USERNAME", &[], false).await.map(|out| {
            out.rows
                .iter()
                .map(|r| match positional(&out, r).into_iter().next() {
                    Some(Value::Null) | None => String::new(),
                    Some(v) => js_string(&v),
                })
                .collect()
        }))
    }

    /// Best effort: `v$version` and `user_segments` may need extra grants.
    async fn stats(&self, _target: Option<&str>) -> DriverResult<Value> {
        on_conn!(self, |c| Ok(stats_on(&c).await))
    }

    async fn dump_table(&self, table: &str, include_data: bool, _target: Option<&str>) -> DriverResult<String> {
        on_conn!(self, |c| dump_on(&c, table, include_data).await)
    }

    async fn session(&self) -> DriverResult<Box<dyn Session>> {
        Ok(Box::new(OracleSession { conn: Some(self.acquire().await?) }))
    }

    async fn close(&self) {
        self.end();
    }
}

/// One dedicated connection, `autoCommit: false` (node-oracledb's default):
/// `:1, :2…` binds, transactions driven with plain `COMMIT` / `ROLLBACK`.
struct OracleSession {
    conn: Option<OracleConn>,
}

#[async_trait]
impl Session for OracleSession {
    async fn query(&mut self, sql: &str, params: &[Value]) -> DriverResult<ExecutionResult> {
        let conn = self.conn.as_ref().ok_or_else(|| DriverError::new(CLOSED_CONNECTION))?;
        let start = Instant::now();
        let out = conn.query(sql, params, false).await?;
        Ok(out.into_execution(start.elapsed().as_millis() as u64))
    }

    async fn close(mut self: Box<Self>, discard: bool) {
        if let Some(conn) = self.conn.take() {
            conn.release(discard);
        }
    }
}
