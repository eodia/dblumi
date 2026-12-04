//! MySQL driver: port of the `mysql` branches of `lib/connection-manager.ts`
//! (pool), `lib/query-executor.ts` (`runMySQLOn`, `executeMySQL`, batch on
//! one connection), `services/connection.service.ts` (ping),
//! `services/schema.service.ts` (`getMySQLSchema`) and `routes/connections.ts`
//! (function, databases, create-database, stats, `dumpMySQL`).
//!
//! Every query goes through the text protocol like mysql2's `conn.query`;
//! values are converted as mysql2 does by default (see [`value`]), bound
//! parameters are substituted client-side like `sqlstring` (see [`format`]).
//! Other crates may use [`MysqlPool::acquire`] / [`MysqlConn`] directly
//! (`pool.as_any().downcast_ref::<MysqlPool>()`).
//!
//! Known differences with mysql2, due to mysql_async:
//! * mysql_async always negotiates `CLIENT_MULTI_STATEMENTS`, so a text with
//!   several statements runs them all (mysql2 rejected it with
//!   `ER_PARSE_ERROR`); the first result is returned, like for `CALL`
//!   (mysql2 answered an unusable array of result sets there).
//! * The connection collation is `utf8mb4_general_ci` (mysql2: `utf8mb4_unicode_ci`).

mod error;
pub mod format;
mod pool;
mod structure;
pub mod value;

use std::any::Any;
use std::sync::Arc;
use std::time::Instant;

use dblumi_driver::executor::{inject_limit, leaves_session_clean};
use dblumi_driver::schema::{group_by_table, merge_foreign_keys, merge_indexes};
use dblumi_driver::value::{js_num, js_string, js_to_number};
use dblumi_driver::{
    async_trait, dump, format_bytes, quote_ident, BatchHooks, BatchOptions, ConnectContext, DbDriver, DbSchema, Driver,
    DriverError, DriverPool, DriverResult, ExecutionResult, PoolOptions, Row, RunOptions, Session, Statement,
};
use serde_json::{json, Value};

pub use error::{error_name, mysql_error};
pub use pool::{build_opts, Field, MysqlConn, MysqlPool, QueryOutput, CONNECTION_LIMIT, CONNECT_TIMEOUT, IDLE_TIMEOUT};

use pool::KIND;

pub struct MysqlDriver;

pub static DRIVER: MysqlDriver = MysqlDriver;

#[async_trait]
impl Driver for MysqlDriver {
    fn kind(&self) -> DbDriver {
        KIND
    }

    async fn connect(&self, opts: &PoolOptions, _ctx: &ConnectContext) -> DriverResult<Arc<dyn DriverPool>> {
        let pool = MysqlPool::new(opts);
        log::info!("Pool created (driver mysql)");
        Ok(Arc::new(pool))
    }
}

/// `runMySQLOn`: `injectLimit(sql, limit, offset, 'mysql')` on one connection.
async fn run_on(conn: &mut MysqlConn, sql: &str, limit: u32, offset: u64) -> DriverResult<ExecutionResult> {
    let start = Instant::now();
    let out = conn.query(&inject_limit(sql, limit, offset, KIND)).await?;
    Ok(out.into_execution(start.elapsed().as_millis() as u64))
}

fn first(out: &QueryOutput, key: &str) -> Value {
    out.rows.first().and_then(|r| r.get(key)).cloned().unwrap_or(Value::Null)
}

pub const SCHEMA_COLUMNS: &str = r#"
      SELECT
        c.TABLE_NAME    AS table_name,
        c.COLUMN_NAME   AS column_name,
        c.DATA_TYPE     AS data_type,
        c.IS_NULLABLE   AS is_nullable,
        t.TABLE_TYPE    AS table_type,
        CASE WHEN c.COLUMN_KEY = 'PRI' THEN true ELSE false END AS is_primary_key,
        t.TABLE_COMMENT AS table_comment
      FROM information_schema.COLUMNS c
      JOIN information_schema.TABLES t
        ON t.TABLE_NAME = c.TABLE_NAME AND t.TABLE_SCHEMA = c.TABLE_SCHEMA
      WHERE c.TABLE_SCHEMA = DATABASE() AND t.TABLE_TYPE IN ('BASE TABLE', 'VIEW')
      ORDER BY t.TABLE_TYPE, c.TABLE_NAME, c.ORDINAL_POSITION
    "#;

pub const SCHEMA_FUNCTIONS: &str = r#"
      SELECT
        r.ROUTINE_NAME AS name,
        LOWER(r.ROUTINE_TYPE) AS kind,
        r.DTD_IDENTIFIER AS return_type,
        -- The real parameter list (position 0 is a function's return value);
        -- ROUTINE_COMMENT used to be shown — and sent to the copilot — as arguments.
        COALESCE((
          SELECT GROUP_CONCAT(CONCAT(p.PARAMETER_NAME, ' ', p.DTD_IDENTIFIER) ORDER BY p.ORDINAL_POSITION SEPARATOR ', ')
          FROM information_schema.PARAMETERS p
          WHERE p.SPECIFIC_SCHEMA = r.ROUTINE_SCHEMA AND p.SPECIFIC_NAME = r.SPECIFIC_NAME AND p.ORDINAL_POSITION > 0
        ), '') AS arguments,
        r.EXTERNAL_LANGUAGE AS language
      FROM information_schema.ROUTINES r
      WHERE r.ROUTINE_SCHEMA = DATABASE()
      ORDER BY r.ROUTINE_TYPE, r.ROUTINE_NAME
    "#;

pub const SCHEMA_INDEXES: &str = r#"
      SELECT
        TABLE_NAME  AS table_name,
        INDEX_NAME  AS index_name,
        NOT NON_UNIQUE AS is_unique,
        COLUMN_NAME AS column_name
      FROM information_schema.STATISTICS
      WHERE TABLE_SCHEMA = DATABASE() AND INDEX_NAME != 'PRIMARY'
      ORDER BY TABLE_NAME, INDEX_NAME, SEQ_IN_INDEX
    "#;

pub const SCHEMA_FOREIGN_KEYS: &str = r#"
      SELECT
        kcu.TABLE_NAME        AS table_name,
        kcu.CONSTRAINT_NAME   AS constraint_name,
        kcu.COLUMN_NAME       AS column_name,
        kcu.REFERENCED_TABLE_SCHEMA  AS referenced_schema,
        kcu.REFERENCED_TABLE_NAME    AS referenced_table,
        kcu.REFERENCED_COLUMN_NAME   AS referenced_column,
        rc.DELETE_RULE        AS on_delete,
        rc.UPDATE_RULE        AS on_update
      FROM information_schema.KEY_COLUMN_USAGE kcu
      JOIN information_schema.REFERENTIAL_CONSTRAINTS rc
        ON rc.CONSTRAINT_NAME = kcu.CONSTRAINT_NAME AND rc.CONSTRAINT_SCHEMA = kcu.TABLE_SCHEMA
      WHERE kcu.TABLE_SCHEMA = DATABASE() AND kcu.REFERENCED_TABLE_NAME IS NOT NULL
      ORDER BY kcu.TABLE_NAME, kcu.CONSTRAINT_NAME, kcu.ORDINAL_POSITION
    "#;

const FUNCTION_INFO: &str = r#"
          SELECT
            ROUTINE_NAME AS name,
            LOWER(ROUTINE_TYPE) AS kind,
            DTD_IDENTIFIER AS return_type,
            ROUTINE_DEFINITION AS source,
            EXTERNAL_LANGUAGE AS language
          FROM information_schema.ROUTINES
          WHERE ROUTINE_SCHEMA = DATABASE() AND ROUTINE_NAME = ?
          LIMIT 1
        "#;

const FUNCTION_PARAMS: &str = r#"
          SELECT PARAMETER_NAME AS name, DATA_TYPE AS type
          FROM information_schema.PARAMETERS
          WHERE SPECIFIC_SCHEMA = DATABASE() AND SPECIFIC_NAME = ?
            AND PARAMETER_MODE IN ('IN', 'INOUT')
          ORDER BY ORDINAL_POSITION
        "#;

const SIZE: &str = r#"
        SELECT ROUND(SUM(data_length + index_length), 0) AS sb
        FROM information_schema.TABLES
        WHERE table_schema = DATABASE()
      "#;

/// The `INSERT` lines of `dumpMySQL` (`Object.keys(data[0])` gives the columns).
pub fn dump_inserts(table: &str, rows: &[Row]) -> String {
    let q = |name: &str| quote_ident(KIND, name);
    let Some(first) = rows.first() else { return String::new() };
    let cols: Vec<&String> = first.keys().collect();
    let col_list = cols.iter().map(|c| q(c)).collect::<Vec<_>>().join(", ");
    let mut out = String::new();
    for row in rows {
        let vals = cols
            .iter()
            .map(|c| dump::escape_value(row.get(c.as_str()).unwrap_or(&Value::Null), KIND))
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(&format!("INSERT INTO {} ({col_list}) VALUES ({vals});\n", q(table)));
    }
    out
}

/// `dumpMySQL` on one connection.
async fn dump_on(c: &mut MysqlConn, table: &str, include_data: bool) -> DriverResult<String> {
    let q = |name: &str| quote_ident(KIND, name);
    let ddl_out = c.query(&format!("SHOW CREATE TABLE {}", q(table))).await?;
    let ddl = match first(&ddl_out, "Create Table") {
        Value::Null => String::new(),
        v => js_string(&v),
    };
    let mut result = format!("-- Table: {}\n{ddl};\n", dump::comment_safe(table));
    if include_data {
        let data = c.query(&format!("SELECT * FROM {}", q(table))).await?;
        result.push_str(&dump_inserts(table, &data.rows));
    }
    Ok(result)
}

async fn schema_on(c: &mut MysqlConn) -> DriverResult<DbSchema> {
    let rows = c.query(SCHEMA_COLUMNS).await?;
    let funcs = c.query(SCHEMA_FUNCTIONS).await?;
    let idx = c.query(SCHEMA_INDEXES).await?;
    let fks = c.query(SCHEMA_FOREIGN_KEYS).await?;
    let mut map = group_by_table(&rows.rows);
    merge_indexes(&mut map, &idx.rows);
    merge_foreign_keys(&mut map, &fks.rows);
    Ok(DbSchema { tables: map.into_tables(), functions: funcs.rows })
}

async fn function_on(c: &mut MysqlConn, name: &str) -> DriverResult<Option<Value>> {
    let out = c.query_params(FUNCTION_INFO, &[json!(name)]).await?;
    let Some(mut function) = out.rows.into_iter().next() else { return Ok(None) };
    let params = c.query_params(FUNCTION_PARAMS, &[json!(name)]).await?;
    function.insert("params".into(), Value::Array(params.rows.into_iter().map(Value::Object).collect()));
    Ok(Some(Value::Object(function)))
}

/// `Object.values(r)[0]` of each `SHOW DATABASES` row.
pub fn database_names(rows: &[Row]) -> Vec<String> {
    rows.iter()
        .map(|r| match r.values().next() {
            Some(Value::String(s)) => s.clone(),
            Some(v) => js_string(v),
            None => "undefined".into(),
        })
        .collect()
}

/// The `getDbStats` body from the four mysql answers.
pub fn stats_body(version: Value, encoding: Value, timezone: Value, size: Value) -> Value {
    // `Number(srow?.sb) || null`
    let n = js_to_number(&size);
    let size_bytes = if size.is_null() || n == 0.0 || n.is_nan() { None } else { Some(n) };
    json!({
        "version": version,
        "encoding": encoding,
        "timezone": timezone,
        "sizePretty": size_bytes.map(|b| Value::String(format_bytes(b))).unwrap_or(Value::Null),
        "sizeBytes": size_bytes.map(js_num).unwrap_or(Value::Null),
    })
}

async fn stats_on(c: &mut MysqlConn) -> DriverResult<Value> {
    let version = first(&c.query("SELECT VERSION() AS v").await?, "v");
    let encoding = first(&c.query("SELECT @@character_set_server AS e").await?, "e");
    let timezone = first(&c.query("SELECT @@global.time_zone AS z").await?, "z");
    let size = first(&c.query(SIZE).await?, "sb");
    Ok(stats_body(version, encoding, timezone, size))
}

/// Runs `f` on a pooled connection released normally afterwards (`finally { conn.release() }`).
macro_rules! on_conn {
    ($pool:expr, |$c:ident| $body:expr) => {{
        let mut $c = $pool.acquire().await?;
        let result = $body;
        $c.release(false);
        result
    }};
}

#[async_trait]
impl DriverPool for MysqlPool {
    fn kind(&self) -> DbDriver {
        KIND
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    async fn ping(&self, _target: Option<&str>) -> DriverResult<()> {
        on_conn!(self, |c| c.query("SELECT 1").await.map(|_| ()))
    }

    /// `executeMySQL`: the connection is destroyed when the statement may
    /// leave session state behind (mysql2 keeps it after a mere SQL error; a
    /// connection whose socket failed is never reused).
    async fn run_statement(&self, statement: &Statement, opts: &RunOptions) -> DriverResult<ExecutionResult> {
        let sql = statement.sql();
        let mut conn = self.acquire().await?;
        let result = run_on(&mut conn, sql, opts.limit, opts.offset).await;
        conn.release(!leaves_session_clean(sql, KIND));
        result
    }

    /// The whole batch on one connection, destroyed when it failed or left state.
    async fn run_batch(&self, statements: &[Statement], opts: &BatchOptions, hooks: &mut dyn BatchHooks) -> DriverResult<()> {
        let mut conn = self.acquire().await?;
        for (i, st) in statements.iter().enumerate() {
            hooks.on_start(i).await;
            match run_on(&mut conn, st.sql(), opts.limit, 0).await {
                Ok(result) => hooks.on_result(i, result).await,
                Err(e) => {
                    conn.release(true);
                    return Err(e);
                }
            }
        }
        conn.release(!statements.iter().all(|st| leaves_session_clean(st.sql(), KIND)));
        Ok(())
    }

    /// `getMySQLSchema` (the connection's current database).
    async fn schema(&self, _target: Option<&str>) -> DriverResult<DbSchema> {
        on_conn!(self, |c| schema_on(&mut c).await)
    }

    async fn function_info(&self, name: &str) -> DriverResult<Option<Value>> {
        on_conn!(self, |c| function_on(&mut c, name).await)
    }

    async fn table_structure(
        &self,
        schema: Option<&str>,
        table: &str,
        _target: Option<&str>,
    ) -> DriverResult<dblumi_driver::structure::TableStructure> {
        on_conn!(self, |c| structure::table_structure(&mut c, schema, table).await)
    }

    async fn list_databases(&self, _target: Option<&str>) -> DriverResult<Vec<String>> {
        on_conn!(self, |c| c.query("SHOW DATABASES").await.map(|out| database_names(&out.rows)))
    }

    async fn create_database(&self, name: &str) -> DriverResult<()> {
        let sql = format!("CREATE DATABASE {}", quote_ident(KIND, name));
        on_conn!(self, |c| c.query(&sql).await.map(|_| ()))
    }

    async fn drop_database(&self, name: &str) -> DriverResult<()> {
        let sql = format!("DROP DATABASE {}", quote_ident(KIND, name));
        on_conn!(self, |c| c.query(&sql).await.map(|_| ()))
    }

    async fn stats(&self, _target: Option<&str>) -> DriverResult<Value> {
        on_conn!(self, |c| stats_on(&mut c).await)
    }

    async fn dump_table(&self, table: &str, include_data: bool, _target: Option<&str>) -> DriverResult<String> {
        on_conn!(self, |c| dump_on(&mut c, table, include_data).await)
    }

    async fn session(&self) -> DriverResult<Box<dyn Session>> {
        Ok(Box::new(MysqlSession { conn: Some(self.acquire().await?) }))
    }

    async fn close(&self) {
        self.end();
    }
}

/// One checked-out connection; `?` placeholders substituted like mysql2.
struct MysqlSession {
    conn: Option<MysqlConn>,
}

#[async_trait]
impl Session for MysqlSession {
    async fn query(&mut self, sql: &str, params: &[Value]) -> DriverResult<ExecutionResult> {
        let conn = self.conn.as_mut().ok_or_else(|| DriverError::new("Connection was released"))?;
        let start = Instant::now();
        let out = conn.query_params(sql, params).await?;
        Ok(out.into_execution(start.elapsed().as_millis() as u64))
    }

    async fn close(mut self: Box<Self>, discard: bool) {
        if let Some(conn) = self.conn.take() {
            conn.release(discard);
        }
    }
}

#[cfg(test)]
mod tests;
