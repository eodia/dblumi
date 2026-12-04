//! SQL Server driver: port of `lib/mssql.ts` (pool, `streamMssql`,
//! `withDedicatedMssql`, schema, routines, databases, stats, dump) and of the
//! `mssql` branches of `lib/connection-manager.ts`, `lib/query-executor.ts`,
//! `services/connection.service.ts` (ping) and `routes/connections.ts`, on
//! tiberius.
//!
//! Values are what the `mssql` package (tedious) produced, then `cellValue`
//! (see [`value`]): integers, floats, decimals and money as JSON numbers,
//! `bigint` as a string, dates as ISO strings (UTC semantics of tedious'
//! `useUTC: true`), binaries as `0x…` text, `uniqueidentifier` uppercase,
//! `bit` as booleans. Column `dataType`s are the lowercased `mssql` type
//! names (`nvarchar`, `datetime2`, `money`, …).
//!
//! Known differences with Node (tiberius limits):
//! * `rowCount` without a result set comes from a follow-up
//!   `SELECT @@ROWCOUNT` (the count of the batch's last statement), as
//!   tiberius does not surface DONE tokens' row counts in a stream;
//! * a full page is not cancelled with an ATTENTION: the pooled connection is
//!   closed instead (a dedicated batch connection drains it);
//! * nullable `smallmoney` columns are reported as `money`, and a nullable
//!   `smalldatetime` column as `datetime` until a non-null value is read
//!   (tiberius does not expose the column's data length);
//! * `sql_variant` and CLR UDT values (`geography`, `geometry`, `hierarchyid`)
//!   fail the statement: tiberius cannot decode them;
//! * a server forcing encryption while `ssl` is off is not refused with
//!   `EENCRYPT`; idle pooled connections are not validated before reuse.

mod config;
mod conn;
mod introspect;
mod pool;
mod stream;
mod structure;
pub mod value;

use std::any::Any;
use std::borrow::Cow;
use std::sync::Arc;

use dblumi_driver::executor::{cap, leaves_session_clean};
use dblumi_driver::scan::{mask_sql, scan_options_for};
use dblumi_driver::value::buffer_bytes;
use dblumi_driver::{
    async_trait, quote_ident, BatchHooks, BatchOptions, ConnectContext, DbDriver, DbSchema, Driver, DriverError,
    DriverPool, DriverResult, ExecutionResult, PoolOptions, RunOptions, Session, Statement,
};
use serde_json::Value;
use tiberius::Query;

pub use config::MssqlConfig;
pub use introspect::{literal, quote_mssql, table_ref};

use conn::{connect, Conn};
use pool::{Pool, Pooled};
use stream::{stream_mssql, Request};

const KIND: DbDriver = DbDriver::Mssql;

pub struct MssqlDriver;

pub static DRIVER: MssqlDriver = MssqlDriver;

#[async_trait]
impl Driver for MssqlDriver {
    fn kind(&self) -> DbDriver {
        KIND
    }

    /// `createMssqlPool`: `pool.connect()` opens the first connection, so a
    /// wrong host or password fails here.
    async fn connect(&self, opts: &PoolOptions, _ctx: &ConnectContext) -> DriverResult<Arc<dyn DriverPool>> {
        let pool = MssqlPool::new(MssqlConfig::from_options(opts));
        pool.open().await?;
        log::info!("Pool created (driver mssql)");
        Ok(Arc::new(pool))
    }
}

/// The live `ConnectionPool` of one connection.
pub struct MssqlPool {
    pool: Pool,
}

impl MssqlPool {
    pub fn new(config: MssqlConfig) -> Self {
        Self { pool: Pool::new(config) }
    }

    /// Opens a first connection and keeps it idle (`pool.connect()`).
    pub async fn open(&self) -> DriverResult<()> {
        let first = connect(self.config()).await?;
        self.pool.put_idle(first);
        Ok(())
    }

    pub fn config(&self) -> &MssqlConfig {
        &self.pool.inner.config
    }

    /// Connections waiting in the pool.
    pub fn idle_count(&self) -> usize {
        self.pool.idle_count()
    }

    /// `streamMssql(pool, sql, limit, offset)` on a pooled connection, closed
    /// afterwards when the statement failed or was not read to its end.
    async fn stream_pooled(&self, sql: &str, limit: Option<u32>, offset: u64) -> DriverResult<ExecutionResult> {
        let mut conn = self.pool.acquire().await?;
        let result = stream_mssql(conn.conn(), Request::Batch(sql), limit, offset).await;
        conn.release(!matches!(&result, Ok(p) if p.complete));
        Ok(result?.into_result())
    }

    /// `withDedicatedMssql`: a connection of its own, closed afterwards, for
    /// statements leaving session state (`#temp`, `SET`, `USE`).
    async fn dedicated(&self) -> DriverResult<Conn> {
        connect(self.config()).await
    }
}

#[async_trait]
impl DriverPool for MssqlPool {
    fn kind(&self) -> DbDriver {
        KIND
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    async fn ping(&self, _target: Option<&str>) -> DriverResult<()> {
        self.stream_pooled("SELECT 1", None, 0).await.map(|_| ())
    }

    async fn run_statement(&self, statement: &Statement, opts: &RunOptions) -> DriverResult<ExecutionResult> {
        let sql = statement.sql();
        let limit = cap(opts.limit);
        if leaves_session_clean(sql, KIND) {
            return self.stream_pooled(sql, limit, opts.offset).await;
        }
        let mut conn = self.dedicated().await?;
        let page = stream_mssql(&mut conn, Request::Batch(sql), limit, opts.offset).await?;
        Ok(page.into_result())
    }

    /// The whole batch on one dedicated connection, closed afterwards: temp
    /// tables, `SET` and `USE` live for the batch only.
    async fn run_batch(&self, statements: &[Statement], opts: &BatchOptions, hooks: &mut dyn BatchHooks) -> DriverResult<()> {
        let mut conn = self.dedicated().await?;
        let limit = cap(opts.limit);
        for (i, st) in statements.iter().enumerate() {
            hooks.on_start(i).await;
            let page = stream_mssql(&mut conn, Request::Batch(st.sql()), limit, 0).await?;
            hooks.on_result(i, page.into_result()).await;
        }
        Ok(())
    }

    async fn schema(&self, _target: Option<&str>) -> DriverResult<DbSchema> {
        introspect::schema(&self.pool).await
    }

    async fn function_info(&self, name: &str) -> DriverResult<Option<Value>> {
        introspect::routine(&self.pool, name).await
    }

    async fn table_structure(
        &self,
        schema: Option<&str>,
        table: &str,
        _target: Option<&str>,
    ) -> DriverResult<dblumi_driver::structure::TableStructure> {
        structure::table_structure(&self.pool, schema, table).await
    }

    async fn list_databases(&self, _target: Option<&str>) -> DriverResult<Vec<String>> {
        introspect::list_databases(&self.pool).await
    }

    async fn create_database(&self, name: &str) -> DriverResult<()> {
        let sql = format!("CREATE DATABASE {}", quote_ident(KIND, name));
        introspect::all(&self.pool, &sql, &[]).await.map(|_| ())
    }

    /// Open sessions block the drop: single-user mode rolls them back first.
    async fn drop_database(&self, name: &str) -> DriverResult<()> {
        let db = quote_ident(KIND, name);
        let _ = introspect::all(&self.pool, &format!("ALTER DATABASE {db} SET SINGLE_USER WITH ROLLBACK IMMEDIATE"), &[]).await;
        introspect::all(&self.pool, &format!("DROP DATABASE {db}"), &[]).await.map(|_| ())
    }

    /// Single-user mode for the rename, multi-user again afterwards (under its new name).
    async fn rename_database(&self, from: &str, to: &str) -> DriverResult<()> {
        let (old, new) = (quote_ident(KIND, from), quote_ident(KIND, to));
        let _ = introspect::all(&self.pool, &format!("ALTER DATABASE {old} SET SINGLE_USER WITH ROLLBACK IMMEDIATE"), &[]).await;
        let renamed = introspect::all(&self.pool, &format!("ALTER DATABASE {old} MODIFY NAME = {new}"), &[]).await;
        let back = if renamed.is_ok() { &new } else { &old };
        let _ = introspect::all(&self.pool, &format!("ALTER DATABASE {back} SET MULTI_USER"), &[]).await;
        renamed.map(|_| ())
    }

    async fn stats(&self, _target: Option<&str>) -> DriverResult<Value> {
        introspect::stats(&self.pool).await
    }

    async fn dump_table(&self, table: &str, include_data: bool, _target: Option<&str>) -> DriverResult<String> {
        introspect::dump_table(&self.pool, table, include_data).await
    }

    async fn session(&self) -> DriverResult<Box<dyn Session>> {
        Ok(Box::new(MssqlSession { conn: Some(self.pool.acquire().await?) }))
    }

    async fn close(&self) {
        self.pool.close();
    }
}

/// One pooled connection kept until [`Session::close`]; `@p1, @p2…`
/// placeholders (1-based, like `request.input('p1', …)`).
struct MssqlSession {
    conn: Option<Pooled>,
}

#[async_trait]
impl Session for MssqlSession {
    async fn query(&mut self, sql: &str, params: &[Value]) -> DriverResult<ExecutionResult> {
        let conn = self.conn.as_mut().ok_or_else(|| DriverError::new("Connection is closed.").with_code("ECONNCLOSED"))?;
        let page = if params.is_empty() {
            stream_mssql(conn.conn(), Request::Batch(sql), None, 0).await?
        } else {
            let mut q = Query::new(rename_params(sql));
            for p in params {
                bind(&mut q, p);
            }
            stream_mssql(conn.conn(), Request::Rpc(q), None, 0).await?
        };
        Ok(page.into_result())
    }

    async fn close(mut self: Box<Self>, discard: bool) {
        if let Some(conn) = self.conn.take() {
            conn.release(discard);
        }
    }
}

/// `@p1` → `@P1` (tiberius declares `@P1…`; a case-sensitive server collation
/// would not match them), outside strings, comments and `[identifiers]`.
pub fn rename_params(sql: &str) -> String {
    let masked = mask_sql(sql, scan_options_for(Some(KIND)));
    let m = masked.as_bytes();
    let mut out = sql.as_bytes().to_vec();
    let ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'@' || b == b'#' || b == b'$';
    let mut i = 0;
    while i + 2 < m.len() {
        if m[i] == b'@' && m[i + 1] == b'p' && m[i + 2].is_ascii_digit() && (i == 0 || !ident(m[i - 1])) {
            let mut j = i + 2;
            while j < m.len() && m[j].is_ascii_digit() {
                j += 1;
            }
            if j == m.len() || !ident(m[j]) {
                out[i + 1] = b'P';
            }
            i = j;
        } else {
            i += 1;
        }
    }
    // Only an ASCII byte was swapped for another ASCII byte.
    String::from_utf8(out).unwrap_or_else(|_| sql.to_string())
}

/// Binds one JSON value with the type `mssql` infers from a JS value: Int for
/// 32-bit integers, Float for other numbers, Bit, NVarChar, VarBinary for
/// Buffers; other objects are sent as their JSON text.
fn bind(q: &mut Query<'_>, v: &Value) {
    match v {
        Value::Null => q.bind(Option::<Cow<'static, str>>::None),
        Value::Bool(b) => q.bind(*b),
        Value::Number(n) => {
            let f = n.as_f64().unwrap_or(f64::NAN);
            if f.fract() == 0.0 && f >= f64::from(i32::MIN) && f <= f64::from(i32::MAX) {
                q.bind(f as i32)
            } else {
                q.bind(f)
            }
        }
        Value::String(s) => q.bind(s.clone()),
        other => match buffer_bytes(other) {
            Some(bytes) => q.bind(bytes),
            None => q.bind(serde_json::to_string(other).unwrap_or_default()),
        },
    }
}

#[cfg(test)]
mod tests;
