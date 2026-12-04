//! PostgreSQL driver: port of the `postgresql` branches of
//! `lib/connection-manager.ts` (pool), `lib/query-executor.ts` (`executePg`,
//! batch on one client, `pgOidToType`), `services/connection.service.ts`
//! (ping), `services/schema.service.ts` (`getPgSchema`) and
//! `routes/connections.ts` (function, databases, create-database, stats,
//! `dumpPg`).
//!
//! Values are what node-pg + pg-types produced (see [`text`]): every query
//! goes through the simple protocol in text format, types come from a `Parse`.
//! Other crates may use [`PgPool::acquire`] / [`PgClient`] directly
//! (`pool.as_any().downcast_ref::<PgPool>()`).

mod params;
mod pool;
mod structure;
pub mod text;
mod tls;

use std::any::Any;
use std::sync::Arc;
use std::time::Instant;

use dblumi_driver::executor::{inject_limit, leaves_session_clean};
use dblumi_driver::schema::{group_by_table, merge_foreign_keys, merge_indexes};
use dblumi_driver::value::{js_num, js_string, js_to_number, js_truthy};
use dblumi_driver::{
    async_trait, dump, quote_ident, quote_table, BatchHooks, BatchOptions, ConnectContext, DbDriver, DbSchema, Driver, DriverError,
    DriverPool, DriverResult, ExecutionResult, PoolOptions, Row, RunOptions, Session, Statement,
};
use serde_json::{json, Value};

pub use params::{bind as bind_params, literal};
pub use pool::{pg_error, PgClient, PgPool, QueryOutput, CONNECT_TIMEOUT, IDLE_TIMEOUT, MAX_CLIENTS};
pub use text::{parse_text, pg_oid_to_type};

use pool::KIND;

pub struct PgDriver;

pub static DRIVER: PgDriver = PgDriver;

#[async_trait]
impl Driver for PgDriver {
    fn kind(&self) -> DbDriver {
        KIND
    }

    async fn connect(&self, opts: &PoolOptions, _ctx: &ConnectContext) -> DriverResult<Arc<dyn DriverPool>> {
        let pool = PgPool::new(opts)?;
        log::info!("Pool created (driver postgresql)");
        Ok(Arc::new(pool))
    }
}

/// `runPgOn`: `injectLimit(sql, limit, offset, 'postgresql')` on one client.
async fn run_on(client: &PgClient, sql: &str, limit: u32, offset: u64) -> DriverResult<ExecutionResult> {
    let start = Instant::now();
    let out = client.query(&inject_limit(sql, limit, offset, KIND)).await?;
    Ok(out.into_execution(start.elapsed().as_millis() as u64))
}

fn first(out: &QueryOutput, key: &str) -> Value {
    out.rows.first().and_then(|r| r.get(key)).cloned().unwrap_or(Value::Null)
}

fn field(r: &Row, key: &str) -> Value {
    r.get(key).cloned().unwrap_or(Value::Null)
}

/// The schemas the browser lists: every one but PostgreSQL's own.
macro_rules! user_schemas {
    ($n:literal) => {
        concat!(
            $n, ".nspname NOT IN ('pg_catalog', 'information_schema') AND ",
            $n, ".nspname NOT LIKE 'pg\\_toast%' AND ",
            $n, ".nspname NOT LIKE 'pg\\_temp%'"
        )
    };
}

/// `public` items keep a bare name, the others are `schema.name` (like `dbo`
/// on SQL Server); [`quote_table`](dblumi_driver::quote_table) splits it back.
macro_rules! display_name {
    ($n:literal, $rel:literal) => {
        concat!("CASE WHEN ", $n, ".nspname = 'public' THEN ", $rel, " ELSE ", $n, ".nspname || '.' || ", $rel, " END")
    };
}

// pg_catalog rather than information_schema: the latter is slow on catalogs
// with many schemas, and misses materialized views.
const SCHEMA_COLUMNS: &str = concat!(
    "SELECT ",
    display_name!("n", "c.relname"),
    " AS table_name,
        n.nspname AS table_schema,
        a.attname AS column_name,
        format_type(a.atttypid, NULL) AS data_type,
        CASE WHEN a.attnotnull THEN 'NO' ELSE 'YES' END AS is_nullable,
        CASE c.relkind WHEN 'v' THEN 'VIEW' WHEN 'm' THEN 'MATERIALIZED VIEW' ELSE 'BASE TABLE' END AS table_type,
        EXISTS (
          SELECT 1 FROM pg_index i WHERE i.indrelid = c.oid AND i.indisprimary AND a.attnum = ANY(i.indkey)
        ) AS is_primary_key,
        obj_description(c.oid, 'pg_class') AS table_comment
      FROM pg_class c
      JOIN pg_namespace n ON n.oid = c.relnamespace
      JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped
      WHERE c.relkind IN ('r', 'p', 'f', 'v', 'm') AND ",
    user_schemas!("n"),
    "
      ORDER BY table_type, table_name, a.attnum"
);

const SCHEMA_FUNCTIONS: &str = concat!(
    "SELECT ",
    display_name!("n", "p.proname"),
    " AS name,
        n.nspname AS schema,
        CASE WHEN p.prokind = 'p' THEN 'procedure' ELSE 'function' END AS kind,
        pg_get_function_result(p.oid) AS return_type,
        pg_get_function_identity_arguments(p.oid) AS arguments,
        l.lanname AS language
      FROM pg_proc p
      JOIN pg_namespace n ON n.oid = p.pronamespace
      JOIN pg_language l ON l.oid = p.prolang
      WHERE p.prokind IN ('f', 'p') AND ",
    user_schemas!("n"),
    "
      ORDER BY p.prokind, name"
);

const SCHEMA_INDEXES: &str = concat!(
    "SELECT ",
    display_name!("n", "t.relname"),
    " AS table_name,
        i.relname AS index_name,
        ix.indisunique AS is_unique,
        a.attname AS column_name
      FROM pg_class t
      JOIN pg_index ix ON ix.indrelid = t.oid
      JOIN pg_class i ON i.oid = ix.indexrelid
      JOIN pg_namespace n ON n.oid = t.relnamespace
      JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = ANY(ix.indkey)
      WHERE t.relkind IN ('r', 'p', 'm') AND NOT ix.indisprimary AND ",
    user_schemas!("n"),
    "
      ORDER BY table_name, i.relname, array_position(ix.indkey, a.attnum)"
);

const SCHEMA_FOREIGN_KEYS: &str = concat!(
    "SELECT ",
    display_name!("n", "t.relname"),
    " AS table_name,
        con.conname AS constraint_name,
        a.attname AS column_name,
        rn.nspname AS referenced_schema,
        rt.relname AS referenced_table,
        ra.attname AS referenced_column,
        CASE con.confdeltype WHEN 'r' THEN 'RESTRICT' WHEN 'c' THEN 'CASCADE' WHEN 'n' THEN 'SET NULL'
          WHEN 'd' THEN 'SET DEFAULT' ELSE 'NO ACTION' END AS on_delete,
        CASE con.confupdtype WHEN 'r' THEN 'RESTRICT' WHEN 'c' THEN 'CASCADE' WHEN 'n' THEN 'SET NULL'
          WHEN 'd' THEN 'SET DEFAULT' ELSE 'NO ACTION' END AS on_update
      FROM pg_constraint con
      JOIN pg_class t ON t.oid = con.conrelid
      JOIN pg_namespace n ON n.oid = t.relnamespace
      JOIN pg_class rt ON rt.oid = con.confrelid
      JOIN pg_namespace rn ON rn.oid = rt.relnamespace
      CROSS JOIN LATERAL unnest(con.conkey, con.confkey) WITH ORDINALITY AS k(attnum, refattnum, ord)
      JOIN pg_attribute a ON a.attrelid = con.conrelid AND a.attnum = k.attnum
      JOIN pg_attribute ra ON ra.attrelid = con.confrelid AND ra.attnum = k.refattnum
      WHERE con.contype = 'f' AND ",
    user_schemas!("n"),
    "
      ORDER BY table_name, con.conname, k.ord"
);

const FUNCTION_INFO: &str = concat!(
    "SELECT ",
    display_name!("n", "p.proname"),
    " AS name,
            n.nspname AS schema,
            CASE WHEN p.prokind = 'p' THEN 'procedure' ELSE 'function' END AS kind,
            pg_get_function_result(p.oid) AS return_type,
            pg_get_function_identity_arguments(p.oid) AS arguments,
            l.lanname AS language,
            pg_get_functiondef(p.oid) AS source
          FROM pg_proc p
          JOIN pg_namespace n ON n.oid = p.pronamespace
          JOIN pg_language l ON l.oid = p.prolang
          WHERE n.nspname = $1 AND p.proname = $2
          LIMIT 1"
);

/// `schema.name` ? (`schema`, `name`); a bare name is in `public`.
pub fn split_name(name: &str) -> (&str, &str) {
    name.split_once('.').unwrap_or(("public", name))
}

const DATABASES: &str = r#"
          SELECT datname AS name FROM pg_database
          WHERE datistemplate = false
          ORDER BY datname
        "#;

const STATS: &str = r#"
        SELECT
          version() AS version,
          current_setting('server_encoding') AS encoding,
          current_setting('TimeZone') AS timezone,
          pg_size_pretty(pg_database_size(current_database())) AS size_pretty,
          pg_database_size(current_database()) AS size_bytes
      "#;

const DUMP_COLUMNS: &str = "SELECT column_name, data_type, is_nullable, column_default, character_maximum_length
       FROM information_schema.columns
       WHERE table_schema = $1 AND table_name = $2
       ORDER BY ordinal_position";

const DUMP_PRIMARY_KEY: &str = "SELECT kcu.column_name
       FROM information_schema.table_constraints tc
       JOIN information_schema.key_column_usage kcu
         ON tc.constraint_name = kcu.constraint_name AND tc.table_schema = kcu.table_schema
       WHERE tc.table_schema = $1 AND tc.table_name = $2 AND tc.constraint_type = 'PRIMARY KEY'
       ORDER BY kcu.ordinal_position";

/// The IN parameters of `pg_get_function_identity_arguments` (connections.ts).
pub fn function_params(args: &str) -> Vec<Value> {
    if args.is_empty() {
        return vec![];
    }
    args.split(',')
        .filter_map(|a| {
            let trimmed = a.trim();
            let parts: Vec<&str> = if trimmed.is_empty() { vec![""] } else { trimmed.split_whitespace().collect() };
            let mode = parts[0].to_uppercase();
            let (name, ty) = match mode.as_str() {
                "OUT" => return None,
                "IN" | "INOUT" => (parts.get(1).copied().unwrap_or(""), parts.get(2..).unwrap_or(&[]).join(" ")),
                _ => (parts[0], parts[1..].join(" ")),
            };
            Some(json!({ "name": name, "type": if ty.is_empty() { "text".to_string() } else { ty } }))
        })
        .collect()
}

/// `dumpPg` on one client.
async fn dump_on(client: &PgClient, table: &str, include_data: bool) -> DriverResult<String> {
    let q = |name: &str| quote_ident(KIND, name);
    let (schema, bare) = split_name(table);
    let col_res = client.query_params(DUMP_COLUMNS, &[json!(schema), json!(bare)]).await?;
    let pk_res = client.query_params(DUMP_PRIMARY_KEY, &[json!(schema), json!(bare)]).await?;
    let qualified = quote_table(KIND, table);
    let mut pk_cols: Vec<String> = Vec::new();
    for r in &pk_res.rows {
        let name = js_string(&field(r, "column_name"));
        if !pk_cols.contains(&name) {
            pk_cols.push(name);
        }
    }
    let mut col_defs: Vec<String> = col_res
        .rows
        .iter()
        .map(|r| {
            let mut def = format!("  {} {}", q(&js_string(&field(r, "column_name"))), js_string(&field(r, "data_type")));
            let len = field(r, "character_maximum_length");
            if js_truthy(&len) {
                def.push_str(&format!("({})", js_string(&len)));
            }
            let default = field(r, "column_default");
            if js_truthy(&default) {
                def.push_str(&format!(" DEFAULT {}", js_string(&default)));
            }
            if field(r, "is_nullable") == json!("NO") {
                def.push_str(" NOT NULL");
            }
            def
        })
        .collect();
    if !pk_cols.is_empty() {
        col_defs.push(format!("  PRIMARY KEY ({})", pk_cols.iter().map(|c| q(c)).collect::<Vec<_>>().join(", ")));
    }
    let mut result =
        format!("-- Table: {}\nCREATE TABLE {} (\n{}\n);\n", dump::comment_safe(table), qualified, col_defs.join(",\n"));
    if include_data {
        let data = client.query(&format!("SELECT * FROM {qualified}")).await?;
        if !data.rows.is_empty() {
            let cols: Vec<&String> = data.fields.iter().map(|(n, _)| n).collect();
            let col_list = cols.iter().map(|c| q(c)).collect::<Vec<_>>().join(", ");
            for row in &data.rows {
                let vals = cols
                    .iter()
                    .map(|c| dump::escape_value(row.get(c.as_str()).unwrap_or(&Value::Null), KIND))
                    .collect::<Vec<_>>()
                    .join(", ");
                result.push_str(&format!("INSERT INTO {qualified} ({col_list}) VALUES ({vals});\n"));
            }
        }
    }
    Ok(result)
}

async fn schema_on(c: &PgClient) -> DriverResult<DbSchema> {
    let rows = c.query(SCHEMA_COLUMNS).await?;
    let funcs = c.query(SCHEMA_FUNCTIONS).await?;
    let idx = c.query(SCHEMA_INDEXES).await?;
    let fks = c.query(SCHEMA_FOREIGN_KEYS).await?;
    let mut map = group_by_table(&rows.rows);
    merge_indexes(&mut map, &idx.rows);
    merge_foreign_keys(&mut map, &fks.rows);
    Ok(DbSchema { tables: map.into_tables(), functions: funcs.rows })
}

async fn function_on(c: &PgClient, name: &str) -> DriverResult<Option<Value>> {
    let (schema, bare) = split_name(name);
    let out = c.query_params(FUNCTION_INFO, &[json!(schema), json!(bare)]).await?;
    let Some(mut function) = out.rows.into_iter().next() else { return Ok(None) };
    let args = match function.get("arguments") {
        Some(Value::String(s)) => s.clone(),
        _ => String::new(),
    };
    function.insert("params".into(), Value::Array(function_params(&args)));
    Ok(Some(Value::Object(function)))
}

async fn stats_on(c: &PgClient) -> DriverResult<Value> {
    let out = c.query(STATS).await?;
    let size = first(&out, "size_bytes");
    let size_bytes = if size.is_null() { 0.0 } else { js_to_number(&size) };
    Ok(json!({
        "version": first(&out, "version"),
        "encoding": first(&out, "encoding"),
        "timezone": first(&out, "timezone"),
        "sizePretty": first(&out, "size_pretty"),
        // `Number(x) || null`
        "sizeBytes": if size_bytes == 0.0 || size_bytes.is_nan() { Value::Null } else { js_num(size_bytes) },
    }))
}

/// Runs `f` on a pooled client released normally afterwards (`finally { client.release() }`).
macro_rules! on_client {
    ($pool:expr, |$c:ident| $body:expr) => {{
        let $c = $pool.acquire().await?;
        let result = $body;
        $c.release(false);
        result
    }};
}

#[async_trait]
impl DriverPool for PgPool {
    fn kind(&self) -> DbDriver {
        KIND
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    async fn ping(&self, _target: Option<&str>) -> DriverResult<()> {
        on_client!(self, |c| c.query("SELECT 1").await.map(|_| ()))
    }

    /// `executePg`: the client is destroyed after an error (aborted
    /// transaction) or a statement that may leave session state behind.
    async fn run_statement(&self, statement: &Statement, opts: &RunOptions) -> DriverResult<ExecutionResult> {
        let sql = statement.sql();
        let client = self.acquire().await?;
        let result = run_on(&client, sql, opts.limit, opts.offset).await;
        client.release(result.is_err() || !leaves_session_clean(sql, KIND));
        result
    }

    /// The whole batch on one client, destroyed when it failed or left state.
    async fn run_batch(&self, statements: &[Statement], opts: &BatchOptions, hooks: &mut dyn BatchHooks) -> DriverResult<()> {
        let client = self.acquire().await?;
        for (i, st) in statements.iter().enumerate() {
            hooks.on_start(i).await;
            match run_on(&client, st.sql(), opts.limit, 0).await {
                Ok(result) => hooks.on_result(i, result).await,
                Err(e) => {
                    client.release(true);
                    return Err(e);
                }
            }
        }
        client.release(!statements.iter().all(|st| leaves_session_clean(st.sql(), KIND)));
        Ok(())
    }

    /// `getPgSchema`, every user schema of the database.
    async fn schema(&self, _target: Option<&str>) -> DriverResult<DbSchema> {
        on_client!(self, |c| schema_on(&c).await)
    }

    async fn function_info(&self, name: &str) -> DriverResult<Option<Value>> {
        on_client!(self, |c| function_on(&c, name).await)
    }

    async fn table_structure(
        &self,
        schema: Option<&str>,
        table: &str,
        _target: Option<&str>,
    ) -> DriverResult<dblumi_driver::structure::TableStructure> {
        on_client!(self, |c| structure::table_structure(&c, schema, table).await)
    }

    async fn list_databases(&self, _target: Option<&str>) -> DriverResult<Vec<String>> {
        on_client!(self, |c| c
            .query(DATABASES)
            .await
            .map(|out| out.rows.iter().map(|r| js_string(&field(r, "name"))).collect()))
    }

    /// `CREATE DATABASE` cannot run in a transaction: a plain client query.
    async fn create_database(&self, name: &str) -> DriverResult<()> {
        let sql = format!("CREATE DATABASE {}", quote_ident(KIND, name));
        on_client!(self, |c| c.query(&sql).await.map(|_| ()))
    }

    /// The sessions still open on the database would block the drop: they are
    /// ended first (those the role may end), `WITH (FORCE)` being PG 13+ only.
    async fn drop_database(&self, name: &str) -> DriverResult<()> {
        let kill = format!(
            "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = '{}' AND pid <> pg_backend_pid()",
            name.replace('\'', "''")
        );
        let sql = format!("DROP DATABASE {}", quote_ident(KIND, name));
        on_client!(self, |c| {
            let _ = c.query(&kill).await;
            c.query(&sql).await.map(|_| ())
        })
    }

    /// Like the drop, the rename needs the database free of other sessions.
    async fn rename_database(&self, from: &str, to: &str) -> DriverResult<()> {
        let kill = format!(
            "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = '{}' AND pid <> pg_backend_pid()",
            from.replace('\'', "''")
        );
        let sql = format!("ALTER DATABASE {} RENAME TO {}", quote_ident(KIND, from), quote_ident(KIND, to));
        on_client!(self, |c| {
            let _ = c.query(&kill).await;
            c.query(&sql).await.map(|_| ())
        })
    }

    async fn stats(&self, _target: Option<&str>) -> DriverResult<Value> {
        on_client!(self, |c| stats_on(&c).await)
    }

    async fn dump_table(&self, table: &str, include_data: bool, _target: Option<&str>) -> DriverResult<String> {
        on_client!(self, |c| dump_on(&c, table, include_data).await)
    }

    async fn session(&self) -> DriverResult<Box<dyn Session>> {
        Ok(Box::new(PgSession { client: Some(self.acquire().await?) }))
    }

    async fn close(&self) {
        self.end();
    }
}

/// One checked-out client; `$n` placeholders.
struct PgSession {
    client: Option<PgClient>,
}

#[async_trait]
impl Session for PgSession {
    async fn query(&mut self, sql: &str, params: &[Value]) -> DriverResult<ExecutionResult> {
        let client = self.client.as_ref().ok_or_else(|| DriverError::new("Client was closed and is not queryable"))?;
        let start = Instant::now();
        let out = client.query_params(sql, params).await?;
        Ok(out.into_execution(start.elapsed().as_millis() as u64))
    }

    async fn close(mut self: Box<Self>, discard: bool) {
        if let Some(client) = self.client.take() {
            client.release(discard);
        }
    }
}

#[cfg(test)]
mod tests;
