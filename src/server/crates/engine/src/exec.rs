//! The engine's public API for the other crates (copilot, import/sync,
//! db-users…): resolve a connection the user may use, get its pool, run
//! statements and read its schema, with the same rules as the Node routes.

use std::sync::Arc;

use dblumi_base::AppState;
use dblumi_driver::executor::apply_sort;
use dblumi_driver::{
    BatchHooks, BatchOptions, DbDriver, DbSchema, DriverError, DriverPool, DriverResult, ExecutionResult, Guardrail,
    PoolOptions, RunOptions, SortKey, Statement, StatementError,
};

use crate::catalog::{connect_context, get_pool_options, CatalogResult};
use crate::manager::manager;
use crate::registry::driver_for;

/// A connection resolved for a user: its id, decrypted options and live target.
#[derive(Clone, Debug)]
pub struct ResolvedConnection {
    pub id: String,
    pub opts: PoolOptions,
}

impl ResolvedConnection {
    pub fn driver(&self) -> DbDriver {
        self.opts.driver
    }

    /// `liveDatabaseOf(id, opts.database)`, `None` when empty: what the
    /// `target` parameters of [`DriverPool`] receive.
    pub fn target(&self) -> Option<String> {
        live_database_of(&self.id, self.opts.database.as_deref())
    }
}

/// Access check + decrypted options (`getPoolOptions`). `NOT_FOUND` when the
/// user may not use the connection.
pub async fn resolve(state: &AppState, id: &str, user_id: &str) -> CatalogResult<ResolvedConnection> {
    Ok(ResolvedConnection { id: id.to_string(), opts: get_pool_options(state, id, user_id).await? })
}

/// `liveDatabaseOf`: the database chosen with switch-database (Trino, MongoDB,
/// Snowflake), else the stored one; `None` when empty.
pub fn live_database_of(id: &str, stored: Option<&str>) -> Option<String> {
    manager()
        .live_database(id)
        .or_else(|| stored.map(str::to_string))
        .filter(|d| !d.is_empty())
}

/// The (cached) pool of a connection (`connectionManager.getPool`).
pub async fn get_pool(state: &AppState, id: &str, opts: &PoolOptions) -> DriverResult<Arc<dyn DriverPool>> {
    manager().get_pool(id, opts, &connect_context(&state.config)).await
}

/// The pool of a resolved connection.
pub async fn pool_of(state: &AppState, conn: &ResolvedConnection) -> DriverResult<Arc<dyn DriverPool>> {
    get_pool(state, &conn.id, &conn.opts).await
}

/// Forgets (and closes in the background) the pool of a connection.
pub fn release(id: &str) {
    manager().release(id)
}

/// Closes every pool: call it on server shutdown.
pub async fn release_all() {
    manager().release_all().await
}

/// Parses and judges one editor statement for a driver (`prepareStatement`).
pub fn prepare(driver: DbDriver, sql: &str) -> Result<(Statement, Guardrail), StatementError> {
    driver_for(driver).prepare(sql)
}

/// `runStatement` of query-executor.ts: the grid sort is applied to the SQL
/// for SQL drivers, passed to the driver for MongoDB/Redis.
pub async fn run_statement(
    pool: &dyn DriverPool,
    statement: &Statement,
    limit: u32,
    offset: u64,
    sort: &[SortKey],
    target: Option<String>,
) -> DriverResult<ExecutionResult> {
    let driver = pool.kind();
    if driver.is_sql() {
        let sql = statement.sql();
        let statement = if sort.is_empty() { statement.clone() } else { Statement::Sql(apply_sort(driver, sql, sort)) };
        pool.run_statement(&statement, &RunOptions { limit, offset, sort: vec![], target }).await
    } else {
        pool.run_statement(statement, &RunOptions { limit, offset, sort: sort.to_vec(), target }).await
    }
}

/// Runs plain SQL (no sort) with a row limit: what internal callers (copilot
/// tools, import/sync, table counts) use.
pub async fn run_sql(pool: &dyn DriverPool, sql: &str, limit: u32, target: Option<String>) -> DriverResult<ExecutionResult> {
    pool.run_statement(&Statement::Sql(sql.to_string()), &RunOptions { limit, offset: 0, sort: vec![], target }).await
}

/// `runBatch`: in order, on one session for drivers that have one.
pub async fn run_batch(
    pool: &dyn DriverPool,
    statements: &[Statement],
    limit: u32,
    target: Option<String>,
    hooks: &mut dyn BatchHooks,
) -> DriverResult<()> {
    pool.run_batch(statements, &BatchOptions { limit, target }, hooks).await
}

/// `fetchSchema`: the schema of the connection's current database.
pub async fn fetch_schema(state: &AppState, conn: &ResolvedConnection) -> DriverResult<DbSchema> {
    let pool = pool_of(state, conn).await?;
    pool.schema(conn.target().as_deref()).await
}

/// `errorMessage(err, fallback)` of the routes.
pub fn error_message(err: &DriverError, fallback: &str) -> String {
    err.message_or(fallback)
}
