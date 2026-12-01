//! Port of `services/data-import.service.ts` (SQL drivers): the rows parsed in
//! the browser are written in batches, in one transaction, on one session of
//! the connection's pool.

use dblumi_engine::dblumi_driver::{quote_ident, DbDriver, DriverError, DriverPool, DriverResult, Session};
use serde_json::{json, Value};

/// Generic column types offered by the wizard (`ImportColumnSchema.type`).
pub const IMPORT_TYPES: [&str; 9] = ["text", "varchar", "integer", "bigint", "decimal", "boolean", "date", "timestamp", "float"];

pub const BATCH_SIZE: usize = 200;

/// SQL Server caps a request at 2 100 parameters.
pub const MSSQL_MAX_PARAMS: usize = 2_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportColumn {
    pub name: String,
    /// One of [`IMPORT_TYPES`].
    pub ty: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IfExists {
    Error,
    Append,
    Replace,
}

impl IfExists {
    pub fn parse(s: &str) -> IfExists {
        match s {
            "append" => IfExists::Append,
            "replace" => IfExists::Replace,
            _ => IfExists::Error,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ImportRequest {
    pub table_name: String,
    pub create_table: bool,
    pub if_exists: IfExists,
    pub columns: Vec<ImportColumn>,
    /// Cells: JSON strings, numbers, booleans or null.
    pub rows: Vec<Vec<Value>>,
}

/// `ImportProgress` (`error` is never sent by the server).
pub fn progress(phase: &str, rows_inserted: usize, total_rows: usize) -> Value {
    json!({ "phase": phase, "rowsInserted": rows_inserted, "totalRows": total_rows })
}

/// Receives the `progress` events.
pub type OnProgress<'a> = &'a (dyn Fn(Value) + Send + Sync);

// ── Type mapping per driver ──────────────────

/// `TYPE_MAP[driver][type] ?? TYPE_MAP[driver].text`.
pub fn resolve_type(generic: &str, driver: DbDriver) -> &'static str {
    let column = IMPORT_TYPES.iter().position(|t| *t == generic).unwrap_or(0);
    let row: [&'static str; 9] = match driver {
        DbDriver::Postgresql => {
            ["TEXT", "VARCHAR(255)", "INTEGER", "BIGINT", "NUMERIC(18,6)", "BOOLEAN", "DATE", "TIMESTAMP", "DOUBLE PRECISION"]
        }
        DbDriver::Mysql => ["TEXT", "VARCHAR(255)", "INT", "BIGINT", "DECIMAL(18,6)", "TINYINT(1)", "DATE", "DATETIME", "DOUBLE"],
        DbDriver::Mssql => {
            ["NVARCHAR(MAX)", "NVARCHAR(255)", "INT", "BIGINT", "DECIMAL(18,6)", "BIT", "DATE", "DATETIME2", "FLOAT"]
        }
        // The Oracle branch is also Node's fallback for any other driver.
        _ => ["CLOB", "VARCHAR2(255)", "NUMBER(10)", "NUMBER(19)", "NUMBER(18,6)", "NUMBER(1)", "DATE", "TIMESTAMP", "BINARY_DOUBLE"],
    };
    row[column]
}

/// `quoteId` of the import service: Oracle names are upper-cased (unquoted
/// Oracle identifiers are stored upper-case).
pub fn quote_id(name: &str, driver: DbDriver) -> String {
    if driver == DbDriver::Oracle {
        quote_ident(driver, &name.to_uppercase())
    } else {
        quote_ident(driver, name)
    }
}

/// `mssqlTableRef(table).ref`: `schema.table` (default `dbo`), each part
/// bracketed. Like JS `split('.', 2)`, parts after the second are dropped.
pub fn mssql_table_ref(table: &str) -> String {
    let (schema, name) = if table.contains('.') {
        let mut parts = table.split('.');
        (parts.next().unwrap_or(""), parts.next().unwrap_or(""))
    } else {
        ("dbo", table)
    };
    format!("{}.{}", quote_ident(DbDriver::Mssql, schema), quote_ident(DbDriver::Mssql, name))
}

fn table_ref(table: &str, driver: DbDriver) -> String {
    if driver == DbDriver::Mssql {
        mssql_table_ref(table)
    } else {
        quote_id(table, driver)
    }
}

// ── SQL generation ───────────────────────────

/// `buildCreateTable` (SQL Server: on `mssqlTableRef`).
pub fn create_table_sql(table: &str, columns: &[ImportColumn], driver: DbDriver, if_not_exists: bool) -> String {
    let cols = columns
        .iter()
        .map(|c| format!("  {} {}", quote_id(&c.name, driver), resolve_type(&c.ty, driver)))
        .collect::<Vec<_>>()
        .join(",\n");
    let ine = if if_not_exists && driver != DbDriver::Oracle { " IF NOT EXISTS" } else { "" };
    format!("CREATE TABLE{ine} {} (\n{cols}\n)", table_ref(table, driver))
}

/// `buildDropTable`.
pub fn drop_table_sql(table: &str, driver: DbDriver) -> String {
    if driver == DbDriver::Oracle {
        format!("DROP TABLE {}", quote_id(table, driver))
    } else {
        format!("DROP TABLE IF EXISTS {}", table_ref(table, driver))
    }
}

/// SQL Server has no `CREATE TABLE IF NOT EXISTS`.
pub fn mssql_create_if_missing_sql(table: &str, columns: &[ImportColumn]) -> String {
    let name = mssql_table_ref(table).replace('\'', "''");
    format!("IF OBJECT_ID(N'{name}', N'U') IS NULL\n{}", create_table_sql(table, columns, DbDriver::Mssql, false))
}

/// Rows per INSERT: pg caps a statement at 65 535 bind parameters and SQL
/// Server at 2 100, so wide tables need smaller batches.
pub fn batch_size(driver: DbDriver, col_count: usize) -> usize {
    let cols = col_count.max(1);
    match driver {
        DbDriver::Postgresql => (65_535 / cols).clamp(1, BATCH_SIZE),
        DbDriver::Mssql => (MSSQL_MAX_PARAMS / cols).clamp(1, BATCH_SIZE),
        _ => BATCH_SIZE,
    }
}

/// The multi-row INSERT of a batch of `rows` rows, with the driver's
/// placeholders (`$n`, `?`, `@pn`); Oracle inserts one row per execution
/// (`executeMany`), `:1…:n`.
pub fn insert_sql(table: &str, columns: &[ImportColumn], driver: DbDriver, rows: usize) -> String {
    let names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
    insert_sql_for(table, &names, driver, rows)
}

/// [`insert_sql`] from column names.
pub fn insert_sql_for(table: &str, columns: &[&str], driver: DbDriver, rows: usize) -> String {
    let col_names = columns.iter().map(|c| quote_id(c, driver)).collect::<Vec<_>>().join(", ");
    let n = columns.len();
    let row_placeholders = |r: usize| -> String {
        let names: Vec<String> = (0..n)
            .map(|c| match driver {
                DbDriver::Postgresql => format!("${}", r * n + c + 1),
                DbDriver::Mysql => "?".to_string(),
                DbDriver::Mssql => format!("@p{}", r * n + c + 1),
                _ => format!(":{}", c + 1),
            })
            .collect();
        format!("({})", names.join(", "))
    };
    let values = if matches!(driver, DbDriver::Postgresql | DbDriver::Mysql | DbDriver::Mssql) {
        (0..rows).map(row_placeholders).collect::<Vec<_>>().join(", ")
    } else {
        row_placeholders(0)
    };
    format!("INSERT INTO {} ({col_names}) VALUES {values}", table_ref(table, driver))
}

/// T-SQL converts 'true'/'false' to BIT, not the other spellings a CSV carries
/// (yes, oui, t, 1): normalise boolean cells, leave the rest to SQL Server.
pub fn mssql_value(v: &Value, ty: &str) -> Value {
    if v.is_null() || ty != "boolean" || v.is_boolean() {
        return v.clone();
    }
    let text = dblumi_engine::dblumi_driver::value::js_string(v).trim().to_lowercase();
    if text.is_empty() {
        return Value::Null;
    }
    if ["true", "1", "yes", "oui", "y", "t"].contains(&text.as_str()) {
        return Value::Bool(true);
    }
    if ["false", "0", "no", "non", "n", "f"].contains(&text.as_str()) {
        return Value::Bool(false);
    }
    v.clone()
}

/// Parameters of one batch: `row[c] ?? null` for each column.
pub fn batch_params(batch: &[Vec<Value>], columns: &[ImportColumn], driver: DbDriver) -> Vec<Value> {
    let mut values = Vec::with_capacity(batch.len() * columns.len());
    for row in batch {
        for (c, col) in columns.iter().enumerate() {
            let v = row.get(c).cloned().unwrap_or(Value::Null);
            values.push(if driver == DbDriver::Mssql { mssql_value(&v, &col.ty) } else { v });
        }
    }
    values
}

// ── Execution ────────────────────────────────

async fn exec(session: &mut dyn Session, sql: &str) -> DriverResult<()> {
    session.query(sql, &[]).await.map(|_| ())
}

async fn insert_batches(
    session: &mut dyn Session,
    driver: DbDriver,
    req: &ImportRequest,
    on_progress: OnProgress<'_>,
) -> DriverResult<()> {
    let total = req.rows.len();
    let size = batch_size(driver, req.columns.len());
    let mut i = 0;
    while i < total {
        let batch = &req.rows[i..(i + size).min(total)];
        if matches!(driver, DbDriver::Postgresql | DbDriver::Mysql | DbDriver::Mssql) {
            let sql = insert_sql(&req.table_name, &req.columns, driver, batch.len());
            session.query(&sql, &batch_params(batch, &req.columns, driver)).await?;
        } else {
            // executeMany: each row is bound as is (`row.map(v => v ?? null)`).
            let sql = insert_sql(&req.table_name, &req.columns, driver, 1);
            for row in batch {
                session.query(&sql, row).await?;
            }
        }
        on_progress(progress("insert", (i + size).min(total), total));
        i += size;
    }
    Ok(())
}

/// PostgreSQL and MySQL: everything in one transaction.
async fn import_pg_mysql(session: &mut dyn Session, driver: DbDriver, req: &ImportRequest, on_progress: OnProgress<'_>) -> DriverResult<()> {
    let total = req.rows.len();
    let body = async {
        exec(session, if driver == DbDriver::Mysql { "START TRANSACTION" } else { "BEGIN" }).await?;
        if req.create_table {
            if req.if_exists == IfExists::Replace {
                exec(session, &drop_table_sql(&req.table_name, driver)).await?;
                exec(session, &create_table_sql(&req.table_name, &req.columns, driver, false)).await?;
            } else {
                let sql = create_table_sql(&req.table_name, &req.columns, driver, req.if_exists == IfExists::Append);
                exec(session, &sql).await?;
            }
            on_progress(progress("create", 0, total));
        }
        insert_batches(session, driver, req, on_progress).await?;
        exec(session, "COMMIT").await?;
        on_progress(progress("done", total, total));
        Ok(())
    }
    .await;
    if body.is_err() {
        let _ = exec(session, "ROLLBACK").await;
    }
    body
}

/// Oracle: DDL commits on its own; the rows are committed at the end.
async fn import_oracle(session: &mut dyn Session, req: &ImportRequest, on_progress: OnProgress<'_>) -> DriverResult<()> {
    let driver = DbDriver::Oracle;
    let total = req.rows.len();
    let body = async {
        if req.create_table {
            if req.if_exists == IfExists::Replace {
                // Table might not exist — ignore.
                let _ = exec(session, &drop_table_sql(&req.table_name, driver)).await;
                exec(session, &create_table_sql(&req.table_name, &req.columns, driver, false)).await?;
            } else if let Err(err) = exec(session, &create_table_sql(&req.table_name, &req.columns, driver, false)).await {
                // ORA-00955 (name already used) is expected in append mode only:
                // 'error' mode must not silently insert into an existing table.
                let exists = err.message.contains("ORA-00955");
                if !(exists && req.if_exists == IfExists::Append) {
                    return Err(err);
                }
            }
            on_progress(progress("create", 0, total));
        }
        insert_batches(session, driver, req, on_progress).await?;
        exec(session, "COMMIT").await?;
        on_progress(progress("done", total, total));
        Ok(())
    }
    .await;
    if body.is_err() {
        let _ = exec(session, "ROLLBACK").await;
    }
    body
}

/// SQL Server: the wizard lists tables outside `dbo` as `schema.table`.
async fn import_mssql(session: &mut dyn Session, req: &ImportRequest, on_progress: OnProgress<'_>) -> DriverResult<()> {
    let driver = DbDriver::Mssql;
    let total = req.rows.len();
    exec(session, "BEGIN TRANSACTION").await?;
    let body = async {
        if req.create_table {
            match req.if_exists {
                IfExists::Replace => {
                    exec(session, &drop_table_sql(&req.table_name, driver)).await?;
                    exec(session, &create_table_sql(&req.table_name, &req.columns, driver, false)).await?;
                }
                IfExists::Append => exec(session, &mssql_create_if_missing_sql(&req.table_name, &req.columns)).await?,
                IfExists::Error => exec(session, &create_table_sql(&req.table_name, &req.columns, driver, false)).await?,
            }
            on_progress(progress("create", 0, total));
        }
        insert_batches(session, driver, req, on_progress).await?;
        exec(session, "COMMIT TRANSACTION").await?;
        on_progress(progress("done", total, total));
        Ok(())
    }
    .await;
    if body.is_err() {
        let _ = exec(session, "ROLLBACK TRANSACTION").await;
    }
    body
}

/// `executeImport`: SQL drivers (PostgreSQL, MySQL, Oracle, SQL Server).
pub async fn execute_import(pool: &dyn DriverPool, driver: DbDriver, req: &ImportRequest, on_progress: OnProgress<'_>) -> DriverResult<()> {
    log::info!("Starting data import (table {}, {} rows, driver {driver})", req.table_name, req.rows.len());
    let mut session = pool.session().await?;
    let result = match driver {
        DbDriver::Mssql => import_mssql(session.as_mut(), req, on_progress).await,
        DbDriver::Postgresql | DbDriver::Mysql => import_pg_mysql(session.as_mut(), driver, req, on_progress).await,
        _ => import_oracle(session.as_mut(), req, on_progress).await,
    };
    // After an error the connection may hold a broken transaction: never reuse it.
    session.close(result.is_err()).await;
    result
}

/// Message of the `error` event (`err.message`).
pub fn event_message(err: &DriverError) -> String {
    err.message_or("")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakePool;
    use std::sync::Mutex;

    fn cols(spec: &[(&str, &str)]) -> Vec<ImportColumn> {
        spec.iter().map(|(n, t)| ImportColumn { name: n.to_string(), ty: t.to_string() }).collect()
    }

    fn req(if_exists: IfExists, create: bool, rows: Vec<Vec<Value>>) -> ImportRequest {
        ImportRequest {
            table_name: "people".into(),
            create_table: create,
            if_exists,
            columns: cols(&[("id", "integer"), ("name", "varchar"), ("ok", "boolean")]),
            rows,
        }
    }

    #[test]
    fn type_maps() {
        let all = |d| IMPORT_TYPES.iter().map(|t| resolve_type(t, d)).collect::<Vec<_>>().join(",");
        assert_eq!(all(DbDriver::Postgresql), "TEXT,VARCHAR(255),INTEGER,BIGINT,NUMERIC(18,6),BOOLEAN,DATE,TIMESTAMP,DOUBLE PRECISION");
        assert_eq!(all(DbDriver::Mysql), "TEXT,VARCHAR(255),INT,BIGINT,DECIMAL(18,6),TINYINT(1),DATE,DATETIME,DOUBLE");
        assert_eq!(all(DbDriver::Oracle), "CLOB,VARCHAR2(255),NUMBER(10),NUMBER(19),NUMBER(18,6),NUMBER(1),DATE,TIMESTAMP,BINARY_DOUBLE");
        assert_eq!(all(DbDriver::Mssql), "NVARCHAR(MAX),NVARCHAR(255),INT,BIGINT,DECIMAL(18,6),BIT,DATE,DATETIME2,FLOAT");
        assert_eq!(resolve_type("nope", DbDriver::Postgresql), "TEXT");
    }

    #[test]
    fn ddl_per_driver() {
        let c = cols(&[("id", "integer"), ("na\"me", "text")]);
        assert_eq!(
            create_table_sql("t", &c, DbDriver::Postgresql, true),
            "CREATE TABLE IF NOT EXISTS \"t\" (\n  \"id\" INTEGER,\n  \"na\"\"me\" TEXT\n)"
        );
        assert_eq!(create_table_sql("t`x", &cols(&[("a", "boolean")]), DbDriver::Mysql, false), "CREATE TABLE `t``x` (\n  `a` TINYINT(1)\n)");
        assert_eq!(
            create_table_sql("People", &cols(&[("id", "bigint")]), DbDriver::Oracle, true),
            "CREATE TABLE \"PEOPLE\" (\n  \"ID\" NUMBER(19)\n)"
        );
        assert_eq!(
            create_table_sql("sales.t]", &cols(&[("d", "timestamp")]), DbDriver::Mssql, false),
            "CREATE TABLE [sales].[t]]] (\n  [d] DATETIME2\n)"
        );
        assert_eq!(drop_table_sql("t", DbDriver::Postgresql), "DROP TABLE IF EXISTS \"t\"");
        assert_eq!(drop_table_sql("t", DbDriver::Mysql), "DROP TABLE IF EXISTS `t`");
        assert_eq!(drop_table_sql("t", DbDriver::Oracle), "DROP TABLE \"T\"");
        assert_eq!(drop_table_sql("t", DbDriver::Mssql), "DROP TABLE IF EXISTS [dbo].[t]");
        assert_eq!(
            mssql_create_if_missing_sql("o'k", &cols(&[("a", "text")])),
            "IF OBJECT_ID(N'[dbo].[o''k]', N'U') IS NULL\nCREATE TABLE [dbo].[o'k] (\n  [a] NVARCHAR(MAX)\n)"
        );
        assert_eq!(mssql_table_ref("a.b.c"), "[a].[b]");
    }

    #[test]
    fn inserts_per_driver() {
        let c = cols(&[("a", "text"), ("b", "text")]);
        assert_eq!(insert_sql("t", &c, DbDriver::Postgresql, 2), "INSERT INTO \"t\" (\"a\", \"b\") VALUES ($1, $2), ($3, $4)");
        assert_eq!(insert_sql("t", &c, DbDriver::Mysql, 2), "INSERT INTO `t` (`a`, `b`) VALUES (?, ?), (?, ?)");
        assert_eq!(insert_sql("t", &c, DbDriver::Mssql, 2), "INSERT INTO [dbo].[t] ([a], [b]) VALUES (@p1, @p2), (@p3, @p4)");
        assert_eq!(insert_sql("t", &c, DbDriver::Oracle, 5), "INSERT INTO \"T\" (\"A\", \"B\") VALUES (:1, :2)");
    }

    #[test]
    fn batch_sizes() {
        assert_eq!(batch_size(DbDriver::Postgresql, 3), 200);
        assert_eq!(batch_size(DbDriver::Postgresql, 500), 131);
        assert_eq!(batch_size(DbDriver::Mssql, 3), 200);
        assert_eq!(batch_size(DbDriver::Mssql, 20), 100);
        assert_eq!(batch_size(DbDriver::Mssql, 500), 4);
        assert_eq!(batch_size(DbDriver::Mysql, 500), 200);
        assert_eq!(batch_size(DbDriver::Oracle, 500), 200);
    }

    #[test]
    fn mssql_booleans() {
        assert_eq!(mssql_value(&json!("Oui "), "boolean"), json!(true));
        assert_eq!(mssql_value(&json!("N"), "boolean"), json!(false));
        assert_eq!(mssql_value(&json!(1), "boolean"), json!(true));
        assert_eq!(mssql_value(&json!("  "), "boolean"), Value::Null);
        assert_eq!(mssql_value(&json!("maybe"), "boolean"), json!("maybe"));
        assert_eq!(mssql_value(&json!("yes"), "text"), json!("yes"));
    }

    async fn run(driver: DbDriver, pool: &FakePool, r: &ImportRequest) -> (DriverResult<()>, Vec<Value>) {
        let events = Mutex::new(Vec::new());
        let push = |v: Value| events.lock().unwrap().push(v);
        let res = execute_import(pool, driver, r, &push).await;
        (res, events.into_inner().unwrap())
    }

    #[tokio::test]
    async fn pg_flow_batches_and_progress() {
        let pool = FakePool::new(DbDriver::Postgresql);
        let rows: Vec<Vec<Value>> = (0..450).map(|i| vec![json!(i), json!(format!("n{i}"))]).collect();
        let (res, events) = run(DbDriver::Postgresql, &pool, &req(IfExists::Replace, true, rows)).await;
        res.unwrap();
        let log = pool.log();
        assert_eq!(log[0].0, "BEGIN");
        assert_eq!(log[1].0, "DROP TABLE IF EXISTS \"people\"");
        assert!(log[2].0.starts_with("CREATE TABLE \"people\" (\n  \"id\" INTEGER"));
        assert!(log[3].0.ends_with("($598, $599, $600)"));
        // Short rows are padded with null.
        assert_eq!(&log[3].1[0..3], &[json!(0), json!("n0"), Value::Null]);
        assert_eq!(log[5].1.len(), 150);
        assert_eq!(log[6].0, "COMMIT");
        assert_eq!(pool.closed(), vec![false]);
        let phases: Vec<_> = events.iter().map(|e| (e["phase"].as_str().unwrap().to_string(), e["rowsInserted"].as_u64().unwrap())).collect();
        assert_eq!(
            phases,
            [("create".into(), 0), ("insert".into(), 200), ("insert".into(), 400), ("insert".into(), 450), ("done".into(), 450)]
        );
        assert_eq!(events[0].to_string(), r#"{"phase":"create","rowsInserted":0,"totalRows":450}"#);
    }

    #[tokio::test]
    async fn mysql_append_and_rollback() {
        let pool = FakePool::new(DbDriver::Mysql);
        pool.fail_on("INSERT", "Duplicate entry");
        let (res, events) = run(DbDriver::Mysql, &pool, &req(IfExists::Append, true, vec![vec![json!(1)]])).await;
        assert_eq!(res.unwrap_err().message, "Duplicate entry");
        let sqls: Vec<_> = pool.log().into_iter().map(|(s, _)| s).collect();
        assert_eq!(sqls[0], "START TRANSACTION");
        assert!(sqls[1].starts_with("CREATE TABLE IF NOT EXISTS `people`"));
        assert!(sqls[2].starts_with("INSERT INTO `people`"));
        assert_eq!(sqls[3], "ROLLBACK");
        assert_eq!(pool.closed(), vec![true]);
        assert_eq!(events.len(), 1);
    }

    #[tokio::test]
    async fn no_create_without_create_table() {
        let pool = FakePool::new(DbDriver::Postgresql);
        let (res, events) = run(DbDriver::Postgresql, &pool, &req(IfExists::Error, false, vec![])).await;
        res.unwrap();
        let sqls: Vec<_> = pool.log().into_iter().map(|(s, _)| s).collect();
        assert_eq!(sqls, ["BEGIN", "COMMIT"]);
        assert_eq!(events, vec![progress("done", 0, 0)]);
    }

    #[tokio::test]
    async fn oracle_flow() {
        let pool = FakePool::new(DbDriver::Oracle);
        pool.fail_on("DROP", "ORA-00942: table or view does not exist");
        let rows = vec![vec![json!(1), json!("a"), json!(true)], vec![json!(2), Value::Null]];
        let (res, _) = run(DbDriver::Oracle, &pool, &req(IfExists::Replace, true, rows)).await;
        res.unwrap();
        let log = pool.log();
        let sqls: Vec<_> = log.iter().map(|(s, _)| s.as_str()).collect();
        assert_eq!(sqls[0], "DROP TABLE \"PEOPLE\"");
        assert!(sqls[1].starts_with("CREATE TABLE \"PEOPLE\" (\n  \"ID\" NUMBER(10)"));
        assert_eq!(sqls[2], "INSERT INTO \"PEOPLE\" (\"ID\", \"NAME\", \"OK\") VALUES (:1, :2, :3)");
        // Rows are bound as they are.
        assert_eq!(log[3].1, vec![json!(2), Value::Null]);
        assert_eq!(sqls[4], "COMMIT");

        // ORA-00955 is tolerated in append mode only.
        let pool = FakePool::new(DbDriver::Oracle);
        pool.fail_on("CREATE", "ORA-00955: name is already used by an existing object");
        let (res, events) = run(DbDriver::Oracle, &pool, &req(IfExists::Append, true, vec![])).await;
        res.unwrap();
        assert_eq!(events[0]["phase"], "create");
        let pool = FakePool::new(DbDriver::Oracle);
        pool.fail_on("CREATE", "ORA-00955: name is already used by an existing object");
        let (res, _) = run(DbDriver::Oracle, &pool, &req(IfExists::Error, true, vec![])).await;
        assert!(res.unwrap_err().message.contains("ORA-00955"));
        assert_eq!(pool.log().last().unwrap().0, "ROLLBACK");
    }

    #[tokio::test]
    async fn mssql_flow() {
        let pool = FakePool::new(DbDriver::Mssql);
        let r = ImportRequest { table_name: "sales.orders".into(), ..req(IfExists::Append, true, vec![vec![json!(1), json!("x"), json!("oui")]]) };
        let (res, _) = run(DbDriver::Mssql, &pool, &r).await;
        res.unwrap();
        let log = pool.log();
        assert_eq!(log[0].0, "BEGIN TRANSACTION");
        assert!(log[1].0.starts_with("IF OBJECT_ID(N'[sales].[orders]', N'U') IS NULL\nCREATE TABLE [sales].[orders]"));
        assert_eq!(log[2].0, "INSERT INTO [sales].[orders] ([id], [name], [ok]) VALUES (@p1, @p2, @p3)");
        assert_eq!(log[2].1, vec![json!(1), json!("x"), json!(true)]);
        assert_eq!(log[3].0, "COMMIT TRANSACTION");

        let pool = FakePool::new(DbDriver::Mssql);
        pool.fail_on("CREATE", "There is already an object named 'people'");
        let (res, _) = run(DbDriver::Mssql, &pool, &req(IfExists::Error, true, vec![])).await;
        assert!(res.is_err());
        assert_eq!(pool.log().last().unwrap().0, "ROLLBACK TRANSACTION");
    }
}
