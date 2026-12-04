//! SQLite driver (port of the `sqlite` branches of `lib/connection-manager.ts`,
//! `lib/query-executor.ts` (`executeSQLite`), `lib/sqlite-path.ts`,
//! `services/schema.service.ts` (`getSQLiteSchema`) and `routes/connections.ts`
//! (stats, `dumpSQLite`)).
//!
//! Node used `@libsql/client` on a local file; this crate reproduces what it
//! returned: only the first statement of a string runs, errors read
//! `"SQLITE_<CODE>: message"`, integers are JS numbers (an integer beyond
//! ±2^53−1 is an error), BLOBs serialise as `{}` (an `ArrayBuffer`), the column
//! `dataType` comes from the declared type.
//!
//! One connection per dblumi connection id, serialised behind a mutex (libsql
//! did the same with its single native handle).

mod exec;
mod path;
mod structure;

use std::any::Any;
use std::sync::Arc;
use std::time::Instant;

use dblumi_driver::executor::inject_limit;
use dblumi_driver::value::{js_number_string, js_string, js_to_number, js_truthy};
use dblumi_driver::{
    async_trait, dump, quote_ident, ConnectContext, DbDriver, DbSchema, Driver, DriverError, DriverPool, DriverResult,
    ExecutionResult, PoolOptions, RunOptions, SchemaColumn, SchemaForeignKey, SchemaIndex, SchemaItem, SchemaItemType,
    Session, Statement,
};
use serde_json::{json, Value};
use tokio::sync::{Mutex, OwnedMutexGuard};

pub use path::{assert_path_allowed, FORBIDDEN_PATH};

pub struct SqliteDriver;

pub static DRIVER: SqliteDriver = SqliteDriver;

#[async_trait]
impl Driver for SqliteDriver {
    fn kind(&self) -> DbDriver {
        DbDriver::Sqlite
    }

    async fn connect(&self, opts: &PoolOptions, ctx: &ConnectContext) -> DriverResult<Arc<dyn DriverPool>> {
        let file_path = opts.file_path.clone().unwrap_or_default();
        // Checked here too, not only when saving: connections created before the
        // check existed, and test-raw, must not reach the metadata database either.
        assert_path_allowed(&file_path, &ctx.database_path, ctx.sqlite_allowed_dir.as_deref())?;
        let pool = SqlitePool::open(&file_path).await?;
        log::info!("SQLite client created (filePath {file_path})");
        Ok(Arc::new(pool))
    }
}

type Guard = OwnedMutexGuard<Option<sqlite::Connection>>;

/// The client of one SQLite connection.
pub struct SqlitePool {
    conn: Arc<Mutex<Option<sqlite::Connection>>>,
}

fn closed() -> DriverError {
    DriverError::new("The client is closed").with_code("CLIENT_CLOSED")
}

fn open_connection(file_path: &str) -> DriverResult<sqlite::Connection> {
    let flags = sqlite::OpenFlags::new().with_create().with_read_write().with_no_mutex();
    let conn = sqlite::Connection::open_with_flags(file_path, flags).map_err(|e| {
        let code = e.code.unwrap_or(14) as i32;
        exec::error_from_code(code, e.message.as_deref().unwrap_or("unable to open database file"))
    })?;
    unsafe {
        sqlite::ffi::sqlite3_extended_result_codes(conn.as_raw(), 1);
    }
    Ok(conn)
}

/// Runs `f` on the guarded connection in a blocking thread and gives the guard back.
async fn with_guard<T, F>(guard: Guard, f: F) -> (Guard, DriverResult<T>)
where
    T: Send + 'static,
    F: FnOnce(&sqlite::Connection) -> DriverResult<T> + Send + 'static,
{
    let joined = tokio::task::spawn_blocking(move || {
        let result = match guard.as_ref() {
            Some(c) => f(c),
            None => Err(closed()),
        };
        (guard, result)
    })
    .await;
    match joined {
        Ok(pair) => pair,
        Err(e) => std::panic::resume_unwind(e.into_panic()),
    }
}

impl SqlitePool {
    /// Opens (creating it when missing) the database file. The path is NOT
    /// checked here: use [`assert_path_allowed`] first.
    pub async fn open(file_path: &str) -> DriverResult<Self> {
        let path = file_path.to_string();
        let conn = tokio::task::spawn_blocking(move || open_connection(&path))
            .await
            .map_err(|e| DriverError::new(e.to_string()))??;
        Ok(Self { conn: Arc::new(Mutex::new(Some(conn))) })
    }

    async fn with<T, F>(&self, f: F) -> DriverResult<T>
    where
        T: Send + 'static,
        F: FnOnce(&sqlite::Connection) -> DriverResult<T> + Send + 'static,
    {
        let guard = self.conn.clone().lock_owned().await;
        with_guard(guard, f).await.1
    }

    async fn raw(&self, sql: &str, params: Vec<Value>) -> DriverResult<exec::RawResult> {
        let sql = sql.to_string();
        self.with(move |c| exec::exec(c, &sql, &params)).await
    }

    /// `executeSQLite`: `injectLimit(.., 'sqlite')` then the first statement.
    async fn execute(&self, sql: &str, limit: u32, offset: u64) -> DriverResult<ExecutionResult> {
        let start = Instant::now();
        let wrapped = inject_limit(sql, limit, offset, DbDriver::Sqlite);
        let raw = self.raw(&wrapped, vec![]).await?;
        Ok(raw.into_execution(start.elapsed().as_millis() as u64))
    }
}

#[async_trait]
impl DriverPool for SqlitePool {
    fn kind(&self) -> DbDriver {
        DbDriver::Sqlite
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    async fn ping(&self, _target: Option<&str>) -> DriverResult<()> {
        self.raw("SELECT 1", vec![]).await.map(|_| ())
    }

    async fn run_statement(&self, statement: &Statement, opts: &RunOptions) -> DriverResult<ExecutionResult> {
        self.execute(statement.sql(), opts.limit, opts.offset).await
    }

    async fn schema(&self, _target: Option<&str>) -> DriverResult<DbSchema> {
        self.with(schema).await
    }

    async fn table_structure(
        &self,
        _schema: Option<&str>,
        table: &str,
        _target: Option<&str>,
    ) -> DriverResult<dblumi_driver::structure::TableStructure> {
        let table = table.to_string();
        self.with(move |c| structure::table_structure(c, &table)).await
    }

    async fn stats(&self, _target: Option<&str>) -> DriverResult<Value> {
        let r = self.raw("SELECT sqlite_version() AS v", vec![]).await?;
        let v = match r.rows.first().and_then(|row| row.first()) {
            None | Some(Value::Null) => String::new(),
            Some(v) => js_string(v),
        };
        Ok(json!({
            "version": format!("SQLite {v}"),
            "encoding": "UTF-8",
            "timezone": null,
            "sizePretty": null,
            "sizeBytes": null,
        }))
    }

    async fn dump_table(&self, table: &str, include_data: bool, _target: Option<&str>) -> DriverResult<String> {
        let table = table.to_string();
        self.with(move |c| dump_table(c, &table, include_data)).await
    }

    /// Exclusive use of the (single) connection until the session is closed.
    async fn session(&self) -> DriverResult<Box<dyn Session>> {
        let guard = self.conn.clone().lock_owned().await;
        if guard.is_none() {
            return Err(closed());
        }
        Ok(Box::new(SqliteSession { guard: Some(guard) }))
    }

    async fn close(&self) {
        let conn = self.conn.lock().await.take();
        if let Some(conn) = conn {
            let _ = tokio::task::spawn_blocking(move || drop(conn)).await;
        }
    }
}

struct SqliteSession {
    guard: Option<Guard>,
}

#[async_trait]
impl Session for SqliteSession {
    async fn query(&mut self, sql: &str, params: &[Value]) -> DriverResult<ExecutionResult> {
        let start = Instant::now();
        let guard = self.guard.take().ok_or_else(closed)?;
        let sql = sql.to_string();
        let params = params.to_vec();
        let (guard, result) = with_guard(guard, move |c| exec::exec(c, &sql, &params)).await;
        self.guard = Some(guard);
        Ok(result?.into_execution(start.elapsed().as_millis() as u64))
    }

    async fn close(self: Box<Self>, _discard: bool) {}
}

/// `JSON.stringify(name)`, which Node used to quote PRAGMA arguments.
fn json_name(name: &str) -> String {
    serde_json::to_string(name).unwrap_or_default()
}

/// `getSQLiteSchema`.
fn schema(c: &sqlite::Connection) -> DriverResult<DbSchema> {
    let tables_result = exec::exec(
        c,
        "SELECT name, type FROM sqlite_master WHERE type IN ('table','view') AND name NOT LIKE 'sqlite_%' ORDER BY name",
        &[],
    )?;
    let mut tables = Vec::new();
    for table_row in &tables_result.rows {
        let table_name = js_string(&table_row[0]);
        let kind = if table_row[1] == json!("view") { SchemaItemType::View } else { SchemaItemType::Table };

        // PRAGMA table_info: cid, name, type, notnull, dflt_value, pk
        let cols = exec::exec(c, &format!("PRAGMA table_info({})", json_name(&table_name)), &[])?;
        let columns = cols
            .rows
            .iter()
            .map(|r| SchemaColumn {
                name: js_string(&r[1]),
                data_type: if js_truthy(&r[2]) { js_string(&r[2]) } else { "text".into() }.to_lowercase(),
                nullable: r[3].as_f64() == Some(0.0),
                primary_key: js_to_number(&r[5]) > 0.0,
            })
            .collect();

        // PRAGMA index_list: seq, name, unique, origin, partial
        let idx_list = exec::exec(c, &format!("PRAGMA index_list({})", json_name(&table_name)), &[])?;
        let mut indexes = Vec::new();
        for idx_row in &idx_list.rows {
            let idx_name = js_string(&idx_row[1]);
            let unique = js_to_number(&idx_row[2]) == 1.0;
            let info = exec::exec(c, &format!("PRAGMA index_info({})", json_name(&idx_name)), &[])?;
            let idx_columns = info.rows.iter().map(|r| js_string(&r[2])).collect();
            indexes.push(SchemaIndex { name: idx_name, columns: idx_columns, unique: Value::Bool(unique) });
        }

        // PRAGMA foreign_key_list: id, seq, table, from, to, on_delete, on_update, match
        let fks = exec::exec(c, &format!("PRAGMA foreign_key_list({})", json_name(&table_name)), &[])?;
        let mut foreign_keys: Vec<(String, SchemaForeignKey)> = Vec::new();
        for fk_row in &fks.rows {
            let id = js_number_string(js_to_number(&fk_row[0]));
            let pos = match foreign_keys.iter().position(|(k, _)| *k == id) {
                Some(p) => p,
                None => {
                    foreign_keys.push((
                        id.clone(),
                        SchemaForeignKey {
                            name: format!("fk_{table_name}_{id}"),
                            fields: vec![],
                            referenced_database: json!(""),
                            referenced_table: js_string(&fk_row[2]),
                            referenced_fields: vec![],
                            on_delete: Value::String(js_string(&fk_row[5])),
                            on_update: Value::String(js_string(&fk_row[6])),
                        },
                    ));
                    foreign_keys.len() - 1
                }
            };
            let fk = &mut foreign_keys[pos].1;
            fk.fields.push(js_string(&fk_row[3]));
            fk.referenced_fields.push(js_string(&fk_row[4]));
        }

        tables.push(SchemaItem {
            name: table_name,
            kind,
            comment: String::new(),
            columns,
            indexes,
            foreign_keys: foreign_keys.into_iter().map(|(_, fk)| fk).collect(),
            schema: None,
        });
    }
    Ok(DbSchema { tables, functions: vec![] })
}

/// `dumpSQLite`.
fn dump_table(c: &sqlite::Connection, table: &str, include_data: bool) -> DriverResult<String> {
    let q = |name: &str| quote_ident(DbDriver::Sqlite, name);
    let mut parts = Vec::new();
    let ddl = exec::exec(c, "SELECT sql FROM sqlite_master WHERE type='table' AND name = ?", &[json!(table)])?;
    let ddl = match ddl.rows.first().and_then(|r| r.first()) {
        None | Some(Value::Null) => String::new(),
        Some(v) => js_string(v),
    };
    if !ddl.is_empty() {
        parts.push(format!("{ddl};"));
    }
    if include_data {
        let rows = exec::exec(c, &format!("SELECT * FROM {}", q(table)), &[])?;
        if !rows.rows.is_empty() {
            let col_names = rows.columns.iter().map(|(n, _)| q(n)).collect::<Vec<_>>().join(", ");
            let inserts = rows
                .rows
                .iter()
                .map(|row| {
                    let vals =
                        row.iter().map(|v| dump::escape_value(v, DbDriver::Sqlite)).collect::<Vec<_>>().join(", ");
                    format!("INSERT INTO {} ({col_names}) VALUES ({vals});", q(table))
                })
                .collect::<Vec<_>>();
            parts.push(inserts.join("\n"));
        }
    }
    Ok(parts.join("\n"))
}

#[cfg(test)]
mod tests;
