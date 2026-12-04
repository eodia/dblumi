//! # dblumi-driver — the contract between the engine and the database drivers
//!
//! Driver-agnostic code of the Node API's `lib/` (drivers.ts, sql-scan.ts,
//! guardrail.ts, format.ts, the dialect helpers of query-executor.ts and the
//! schema helpers of schema.service.ts), plus the two traits every driver crate
//! implements: [`Driver`] (a stateless factory, one `static` per crate) and
//! [`DriverPool`] (the live pool/client of ONE connection, owned by the
//! engine's connection manager).
//!
//! ## How a driver crate plugs in
//!
//! ```ignore
//! pub struct MysqlDriver;
//! pub static DRIVER: MysqlDriver = MysqlDriver;
//!
//! #[async_trait]
//! impl Driver for MysqlDriver {
//!     fn kind(&self) -> DbDriver { DbDriver::Mysql }
//!     async fn connect(&self, opts: &PoolOptions, ctx: &ConnectContext) -> DriverResult<Arc<dyn DriverPool>> {
//!         Ok(Arc::new(MysqlPool::new(opts)?))
//!     }
//! }
//! ```
//!
//! The engine (`dblumi-engine`) maps each [`DbDriver`] to its crate's `DRIVER`
//! and does everything that is common: access control, the per-connection pool
//! cache, guardrail checks before execution, the grid sort rewrite
//! ([`executor::apply_sort`], applied to the SQL before [`DriverPool::run_statement`]
//! for SQL drivers), SSE streaming and HTTP error mapping.
//!
//! ## Rules every driver must follow (parity with Node)
//!
//! * **Values**: rows are [`Row`]s holding the exact JSON the Node API sent for
//!   that driver's values (see [`value`]: integral numbers without fraction,
//!   Buffers as `{"type":"Buffer","data":[…]}`, dates as the ISO strings
//!   `JSON.stringify(Date)` gives, 64-bit integers/decimals as the Node driver
//!   rendered them…). Column `dataType` strings are those of the Node driver.
//! * **Pagination**: [`RunOptions::limit`]/`offset` are applied by rewriting the
//!   SQL with the dialect's helper ([`executor::inject_limit`],
//!   [`executor::inject_oracle_limit`], [`executor::inject_trino_limit`]) or by
//!   capping the fetch ([`executor::cap`]) exactly where the Node driver did.
//! * **Session safety**: after a statement that is not
//!   [`executor::leaves_session_clean`], or after ANY error, the pooled
//!   connection that ran it must be discarded rather than reused (or the
//!   statement must run on a dedicated session), as in query-executor.ts.
//! * **Errors**: return [`DriverError`] with the driver's message, and its
//!   `code`/`detail` when the Node driver exposed them; the engine formats them
//!   like Node's `errorMessage`.
//! * **Laziness**: [`Driver::connect`] builds the pool like the Node
//!   constructors did (pg/mysql pools connect lazily, mssql/snowflake/redis
//!   connect eagerly); a failure there is reported to the caller exactly like
//!   a query failure.
//! * Operations a driver does not have keep the default implementation, which
//!   returns [`DriverError::unsupported`]. The engine only calls them for
//!   drivers whose [`DriverSupport`] flag (or Node route branch) says so.

pub mod activity;
pub mod dump;
pub mod error;
pub mod executor;
pub mod guardrail;
pub mod scan;
pub mod schema;
pub mod structure;
pub mod types;
pub mod value;

use std::any::Any;
use std::sync::Arc;

use serde_json::Value;

pub use error::{DriverError, DriverResult, StatementError};
pub use guardrail::{detect_guardrail, Guardrail};
pub use types::*;

/// Re-exported so driver crates implement the traits with the same macro version.
pub use async_trait::async_trait;

/// Factory of one driver kind. Each driver crate exposes
/// `pub static DRIVER: <Type>` implementing it.
#[async_trait]
pub trait Driver: Send + Sync + 'static {
    fn kind(&self) -> DbDriver;

    /// Parses and judges one statement typed in the editor (`prepareStatement`
    /// of routes/query.ts). SQL drivers keep the default: the text itself and
    /// [`detect_guardrail`]. MongoDB parses the mongosh command
    /// (`parseMongoCommand` + `detectMongoGuardrail`) and Redis the redis-cli
    /// arguments (`parseRedisCommand` + `assertRunnable` + `detectRedisGuardrail`)
    /// into a [`Statement::Native`]; a syntax error is a [`StatementError`]
    /// (answered 400 before anything runs).
    fn prepare(&self, sql: &str) -> Result<(Statement, Guardrail), StatementError> {
        Ok((Statement::Sql(sql.to_string()), detect_guardrail(sql, Some(self.kind()))))
    }

    /// Creates the pool/client of one connection (`createPool` of
    /// connection-manager.ts). Called once per connection id by the engine,
    /// which caches the result and calls [`DriverPool::close`] on release.
    async fn connect(&self, opts: &PoolOptions, ctx: &ConnectContext) -> DriverResult<Arc<dyn DriverPool>>;
}

/// Receives the results of [`DriverPool::run_batch`] as they come (the engine
/// streams them as SSE `statement` / `columns` / `rows` / `done` events).
#[async_trait]
pub trait BatchHooks: Send {
    async fn on_start(&mut self, index: usize);
    async fn on_result(&mut self, index: usize, result: ExecutionResult);
}

/// The live pool/client of one connection.
///
/// `target` parameters receive the connection's live target
/// (`liveDatabaseOf`: the database chosen with switch-database for
/// Trino/MongoDB/Snowflake, else the stored `database`, `None` when empty);
/// drivers that do not need it ignore it.
#[async_trait]
pub trait DriverPool: Send + Sync + 'static {
    fn kind(&self) -> DbDriver;

    /// For crates needing driver-specific access (db-users, import, sync):
    /// `pool.as_any().downcast_ref::<dblumi_drv_postgres::PgPool>()`.
    fn as_any(&self) -> &dyn Any;

    /// Round-trip used by "test connection" (`pingPool` of connection.service.ts).
    async fn ping(&self, target: Option<&str>) -> DriverResult<()>;

    /// Runs one statement from the editor with pagination (`runStatement`).
    /// SQL drivers receive SQL already rewritten for the grid sort and an empty
    /// `opts.sort`; MongoDB/Redis receive their native statement and apply
    /// `opts.sort` themselves.
    async fn run_statement(&self, statement: &Statement, opts: &RunOptions) -> DriverResult<ExecutionResult>;

    /// Runs a batch in order (`runBatch`), stopping at the first error, which
    /// is returned after the hooks of the previous statements ran. Drivers with
    /// sessions (pg, mysql, oracle, mssql, snowflake) MUST run the whole batch
    /// on ONE connection/session and discard it afterwards when the batch failed
    /// or was not [`executor::leaves_session_clean`]. The default runs each
    /// statement independently through [`DriverPool::run_statement`] with
    /// offset 0 and no sort (SQLite, Trino, MongoDB behaviour).
    async fn run_batch(
        &self,
        statements: &[Statement],
        opts: &BatchOptions,
        hooks: &mut dyn BatchHooks,
    ) -> DriverResult<()> {
        let run = RunOptions { limit: opts.limit, offset: 0, sort: vec![], target: opts.target.clone() };
        for (i, st) in statements.iter().enumerate() {
            hooks.on_start(i).await;
            let result = self.run_statement(st, &run).await?;
            hooks.on_result(i, result).await;
        }
        Ok(())
    }

    /// Total row count of a query for the grid (`POST /query/count`), `None`
    /// when the statement is not a countable read. The default is the SQL one:
    /// [`executor::build_count_sql`], refused when the guardrail level is > 0,
    /// run with limit 1, `Number(rows[0].total)` (`None` unless finite).
    /// MongoDB overrides it (countMongo); Snowflake/Redis are never asked.
    async fn count(&self, sql: &str, target: Option<&str>) -> DriverResult<Option<f64>> {
        let kind = self.kind();
        if !kind.is_sql() {
            return Ok(None);
        }
        let Some(count_sql) = executor::build_count_sql(kind, sql) else { return Ok(None) };
        if detect_guardrail(sql, Some(kind)).level > 0 {
            return Ok(None);
        }
        let opts = RunOptions { limit: 1, offset: 0, sort: vec![], target: target.map(str::to_string) };
        let result = self.run_statement(&Statement::Sql(count_sql), &opts).await?;
        Ok(match result.rows.first().and_then(|r| r.get("total")) {
            None | Some(Value::Null) => None,
            Some(v) => Some(value::js_to_number(v)).filter(|n| n.is_finite()),
        })
    }

    /// Tables, views and routines of the current database (`fetchSchema`).
    async fn schema(&self, target: Option<&str>) -> DriverResult<DbSchema>;

    /// Row count of one table of the schema browser (`POST /:id/table-count`).
    /// The default runs `SELECT COUNT(*) AS total FROM <quoteTable>` (Oracle:
    /// alias `"total"`, SQL Server: `COUNT_BIG(*)`) through `run_statement` and
    /// returns `Number(rows[0].total ?? 0)`. MongoDB, Redis, Snowflake and Trino override it.
    async fn table_count(&self, table: &str, target: Option<&str>) -> DriverResult<f64> {
        let kind = self.kind();
        let alias = if kind == DbDriver::Oracle { "\"total\"" } else { "total" };
        let count_fn = if kind == DbDriver::Mssql { "COUNT_BIG(*)" } else { "COUNT(*)" };
        let sql = format!("SELECT {count_fn} AS {alias} FROM {}", quote_table(kind, table));
        let opts = RunOptions { limit: 1, offset: 0, sort: vec![], target: target.map(str::to_string) };
        let result = self.run_statement(&Statement::Sql(sql), &opts).await?;
        Ok(match result.rows.first().and_then(|r| r.get("total")) {
            None | Some(Value::Null) => 0.0,
            Some(v) => value::js_to_number(v),
        })
    }

    /// Definition of one routine (`GET /:id/function/:name`): the object sent
    /// as `{ function: … }`, `None` for "Fonction introuvable.". Only called
    /// when `DRIVER_SUPPORT.functions` (pg, mysql, oracle, mssql).
    async fn function_info(&self, name: &str) -> DriverResult<Option<Value>> {
        let _ = name;
        Err(DriverError::unsupported("Introspection de fonctions", self.kind()))
    }

    /// Detailed structure of one table for the structure editor (columns,
    /// primary key, indexes, foreign keys, triggers). `schema` is `None` for
    /// the default one (pg `public`, mssql `dbo`, the Oracle user, the MySQL
    /// current database). A missing table is a `NOT_FOUND` error.
    async fn table_structure(
        &self,
        schema: Option<&str>,
        table: &str,
        target: Option<&str>,
    ) -> DriverResult<structure::TableStructure> {
        let _ = (schema, table, target);
        Err(DriverError::unsupported("Structure de table", self.kind()))
    }

    /// Databases (or catalogs/schemas) offered by the database switcher
    /// (`GET /:id/databases`); values must be accepted back by switch-database.
    /// Never called for SQLite.
    async fn list_databases(&self, target: Option<&str>) -> DriverResult<Vec<String>> {
        let _ = target;
        Err(DriverError::unsupported("Liste des bases", self.kind()))
    }

    /// `CREATE DATABASE` (name already validated against `^[a-zA-Z0-9_-]+$`).
    /// Only called when `DRIVER_SUPPORT.createDatabase` (pg, mysql, mssql).
    async fn create_database(&self, name: &str) -> DriverResult<()> {
        let _ = name;
        Err(DriverError::unsupported("Création de base", self.kind()))
    }

    /// `DROP DATABASE`, from the connection's own database (never `name`): the
    /// name comes from [`DriverPool::list_databases`]. Its sessions are ended
    /// first where the server allows it. Same drivers as `create_database`.
    async fn drop_database(&self, name: &str) -> DriverResult<()> {
        let _ = name;
        Err(DriverError::unsupported("Suppression de base", self.kind()))
    }

    /// Renames `from` (taken from [`DriverPool::list_databases`], never the
    /// connection's own) to `to` (validated like `create_database`). PostgreSQL
    /// and SQL Server only: MySQL has no `RENAME DATABASE`.
    async fn rename_database(&self, from: &str, to: &str) -> DriverResult<()> {
        let _ = (from, to);
        Err(DriverError::unsupported("Renommage de base", self.kind()))
    }

    /// `GET /:id/stats` body (`getDbStats`): usually
    /// `{version, encoding, timezone, sizePretty, sizeBytes}`.
    async fn stats(&self, target: Option<&str>) -> DriverResult<Value> {
        let _ = target;
        Err(DriverError::unsupported("Statistiques", self.kind()))
    }

    /// Sessions and lock waits of the server (`GET /:id/activity`). The default
    /// reads them with SQL on a [`DriverPool::session`] for the drivers
    /// [`activity::capabilities`] supports, else answers `supported: false`.
    async fn activity(&self) -> DriverResult<activity::Activity> {
        activity::read(self).await
    }

    /// Cancels the running query of / ends the session `id` of the server
    /// (never the one running the statement).
    async fn end_session(&self, id: &str, action: activity::SessionAction) -> DriverResult<()> {
        activity::end(self, id, action).await
    }

    /// One table/collection/pattern of `POST /:id/dump` (parts are joined with
    /// a blank line by the engine). Use [`dump::escape_value`] / [`dump::comment_safe`].
    async fn dump_table(&self, table: &str, include_data: bool, target: Option<&str>) -> DriverResult<String> {
        let _ = (table, include_data, target);
        Err(DriverError::unsupported("Export", self.kind()))
    }

    /// A dedicated connection for multi-statement work with bound parameters
    /// (db-users, import, sync, copilot tools). Drivers without such needs keep
    /// the default.
    async fn session(&self) -> DriverResult<Box<dyn Session>> {
        Err(DriverError::unsupported("Session dédiée", self.kind()))
    }

    /// Closes the pool (`close` of connection-manager.ts). Must not wait for
    /// running queries longer than the driver's own shutdown does.
    async fn close(&self);
}

/// One connection borrowed from a pool, for code that needs several
/// statements on the same connection (transactions) and bound parameters.
#[async_trait]
pub trait Session: Send {
    /// Runs `sql` with driver-native placeholders (`$1` pg, `?` mysql/sqlite,
    /// `:1` oracle, `@p1` mssql) bound to `params` (JSON null/bool/number/string;
    /// drivers may accept more). No pagination is applied. Rows use the same
    /// JSON conventions as [`DriverPool::run_statement`].
    async fn query(&mut self, sql: &str, params: &[Value]) -> DriverResult<ExecutionResult>;

    /// Gives the connection back to the pool, or destroys it when `discard`
    /// (after an error or a session-altering statement).
    async fn close(self: Box<Self>, discard: bool);
}

/// Shorthand for a row from `(column, value)` pairs.
pub fn row<I, K>(pairs: I) -> Row
where
    I: IntoIterator<Item = (K, Value)>,
    K: Into<String>,
{
    pairs.into_iter().map(|(k, v)| (k.into(), v)).collect()
}
