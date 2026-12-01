//! Port of `services/data-sync.service.ts`: copies tables (structure, data,
//! indexes and foreign keys) from one connection to another. Each table is
//! dropped and recreated on the target with generic column types; a failing
//! table is reported and the next one goes on.

use dblumi_engine::dblumi_driver::value::{js_string, js_truthy};
use dblumi_engine::dblumi_driver::{DbDriver, DriverPool, DriverResult, ExecutionResult, Row};
use serde_json::{json, Value};

use crate::import::{insert_sql_for, quote_id, resolve_type, BATCH_SIZE};

pub type OnProgress<'a> = &'a (dyn Fn(Value) + Send + Sync);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableMapping {
    pub source: String,
    pub target: String,
}

#[derive(Clone, Copy, Debug)]
pub struct SyncOptions {
    pub include_constraints: bool,
    pub include_data: bool,
}

/// `SyncProgress`.
pub fn progress(phase: &str, table: &str, table_index: usize, total_tables: usize, rows_inserted: usize, total_rows: usize) -> Value {
    json!({
        "phase": phase, "table": table, "tableIndex": table_index, "totalTables": total_tables,
        "rowsInserted": rows_inserted, "totalRows": total_rows,
    })
}

// ── Cross-driver type normalisation ──────────

/// `normalizeType`: a native type to the generic types of the import wizard.
pub fn normalize_type(native: &str) -> &'static str {
    let lower = native.to_lowercase();
    // JS `replace(/\(.*\)/, '')`: from the first '(' to the last ')'.
    let lower = match (lower.find('('), lower.rfind(')')) {
        (Some(open), Some(close)) if close > open => format!("{}{}", &lower[..open], &lower[close + 1..]),
        _ => lower,
    };
    match lower.trim() {
        "integer" | "int" | "int4" | "serial" | "smallint" | "int2" | "smallserial" => "integer",
        "bigint" | "int8" | "bigserial" => "bigint",
        "numeric" | "decimal" | "money" => "decimal",
        "real" | "float4" | "float" | "double precision" | "float8" | "double" | "binary_double" => "float",
        "boolean" | "bool" | "tinyint" => "boolean",
        "date" => "date",
        "timestamp" | "timestamptz" | "timestamp without time zone" | "timestamp with time zone" | "datetime" => "timestamp",
        "text" | "clob" | "mediumtext" | "longtext" | "tinytext" => "text",
        "character varying" | "varchar" | "varchar2" | "char" | "character" | "nchar" | "nvarchar" | "nvarchar2" => "varchar",
        "json" | "jsonb" | "xml" => "text",
        "uuid" => "varchar",
        "bytea" | "blob" | "raw" | "longblob" | "mediumblob" => "text",
        "enum" | "set" => "varchar",
        // Oracle NUMBER with precision.
        "number" => "decimal",
        _ => "text",
    }
}

// ── SQL ──────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnInfo {
    pub name: String,
    pub data_type: String,
    pub generic_type: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexInfo {
    pub name: String,
    pub columns: Vec<String>,
    pub unique: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FkInfo {
    pub name: String,
    pub columns: Vec<String>,
    pub ref_table: String,
    pub ref_columns: Vec<String>,
}

/// Columns of a table: SQL, its one parameter, and the keys of the name and
/// type in the rows.
pub fn read_columns_query(driver: DbDriver, table: &str) -> (&'static str, Value, [&'static str; 2]) {
    match driver {
        DbDriver::Postgresql => (
            "SELECT column_name, data_type FROM information_schema.columns WHERE table_name = $1 ORDER BY ordinal_position",
            json!(table),
            ["column_name", "data_type"],
        ),
        DbDriver::Mysql => (
            "SELECT COLUMN_NAME, DATA_TYPE FROM information_schema.COLUMNS WHERE TABLE_NAME = ? AND TABLE_SCHEMA = DATABASE() ORDER BY ORDINAL_POSITION",
            json!(table),
            ["COLUMN_NAME", "DATA_TYPE"],
        ),
        _ => (
            "SELECT COLUMN_NAME, DATA_TYPE FROM USER_TAB_COLUMNS WHERE TABLE_NAME = :1 ORDER BY COLUMN_ID",
            json!(table.to_uppercase()),
            ["COLUMN_NAME", "DATA_TYPE"],
        ),
    }
}

/// `SELECT *` of the whole source table.
pub fn select_all_sql(driver: DbDriver, table: &str) -> String {
    format!("SELECT * FROM {}", quote_id(table, driver))
}

pub fn drop_table_sql(driver: DbDriver, table: &str) -> String {
    if driver == DbDriver::Oracle {
        format!("DROP TABLE {}", quote_id(table, driver))
    } else {
        format!("DROP TABLE IF EXISTS {}", quote_id(table, driver))
    }
}

pub fn create_table_sql(driver: DbDriver, table: &str, columns: &[ColumnInfo]) -> String {
    let defs = columns
        .iter()
        .map(|c| format!("{} {}", quote_id(&c.name, driver), resolve_type(c.generic_type, driver)))
        .collect::<Vec<_>>()
        .join(", ");
    format!("CREATE TABLE {} ({defs})", quote_id(table, driver))
}

const PG_INDEXES: &str = "SELECT i.relname AS index_name, ix.indisunique AS is_unique,
                array_agg(a.attname ORDER BY array_position(ix.indkey, a.attnum)) AS columns
         FROM pg_index ix
         JOIN pg_class t ON t.oid = ix.indrelid
         JOIN pg_class i ON i.oid = ix.indexrelid
         JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = ANY(ix.indkey)
         WHERE t.relname = $1 AND NOT ix.indisprimary
         GROUP BY i.relname, ix.indisunique";

const MYSQL_INDEXES: &str = "SELECT INDEX_NAME, GROUP_CONCAT(COLUMN_NAME ORDER BY SEQ_IN_INDEX) AS cols, NOT NON_UNIQUE AS is_unique
         FROM information_schema.STATISTICS WHERE TABLE_NAME = ? AND TABLE_SCHEMA = DATABASE() AND INDEX_NAME != 'PRIMARY'
         GROUP BY INDEX_NAME, NON_UNIQUE";

const PG_FOREIGN_KEYS: &str = "SELECT tc.constraint_name, array_agg(kcu.column_name ORDER BY kcu.ordinal_position) AS columns,
                ccu.table_name AS ref_table, array_agg(ccu.column_name ORDER BY kcu.ordinal_position) AS ref_columns,
                rc.delete_rule, rc.update_rule
         FROM information_schema.table_constraints tc
         JOIN information_schema.key_column_usage kcu ON tc.constraint_name = kcu.constraint_name
         JOIN information_schema.constraint_column_usage ccu ON ccu.constraint_name = tc.constraint_name
         JOIN information_schema.referential_constraints rc ON rc.constraint_name = tc.constraint_name
         WHERE tc.table_name = $1 AND tc.constraint_type = 'FOREIGN KEY'
         GROUP BY tc.constraint_name, ccu.table_name, rc.delete_rule, rc.update_rule";

const MYSQL_FOREIGN_KEYS: &str = "SELECT CONSTRAINT_NAME, GROUP_CONCAT(COLUMN_NAME ORDER BY ORDINAL_POSITION) AS cols,
                REFERENCED_TABLE_NAME AS ref_table, GROUP_CONCAT(REFERENCED_COLUMN_NAME ORDER BY ORDINAL_POSITION) AS ref_cols
         FROM information_schema.KEY_COLUMN_USAGE
         WHERE TABLE_NAME = ? AND TABLE_SCHEMA = DATABASE() AND REFERENCED_TABLE_NAME IS NOT NULL
         GROUP BY CONSTRAINT_NAME, REFERENCED_TABLE_NAME";

/// Index query of a source driver (Oracle: none, as in Node's MVP).
pub fn indexes_sql(driver: DbDriver) -> Option<&'static str> {
    match driver {
        DbDriver::Postgresql => Some(PG_INDEXES),
        DbDriver::Mysql => Some(MYSQL_INDEXES),
        _ => None,
    }
}

pub fn foreign_keys_sql(driver: DbDriver) -> Option<&'static str> {
    match driver {
        DbDriver::Postgresql => Some(PG_FOREIGN_KEYS),
        DbDriver::Mysql => Some(MYSQL_FOREIGN_KEYS),
        _ => None,
    }
}

/// `toStringArray`: a value that may be a string, an array, or null.
pub fn to_string_array(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Array(items)) => items.iter().map(js_string).collect(),
        Some(Value::String(s)) => s.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect(),
        _ => vec![],
    }
}

fn field(row: &Row, key: &str) -> String {
    row.get(key).map(js_string).unwrap_or_default()
}

pub fn parse_indexes(driver: DbDriver, rows: &[Row]) -> Vec<IndexInfo> {
    let (name, cols) = if driver == DbDriver::Postgresql { ("index_name", "columns") } else { ("INDEX_NAME", "cols") };
    rows.iter()
        .map(|r| IndexInfo {
            name: field(r, name),
            columns: to_string_array(r.get(cols)),
            unique: r.get("is_unique").is_some_and(js_truthy),
        })
        .collect()
}

pub fn parse_foreign_keys(driver: DbDriver, rows: &[Row]) -> Vec<FkInfo> {
    let keys = if driver == DbDriver::Postgresql {
        ["constraint_name", "columns", "ref_table", "ref_columns"]
    } else {
        ["CONSTRAINT_NAME", "cols", "ref_table", "ref_cols"]
    };
    rows.iter()
        .map(|r| FkInfo {
            name: field(r, keys[0]),
            columns: to_string_array(r.get(keys[1])),
            ref_table: field(r, keys[2]),
            ref_columns: to_string_array(r.get(keys[3])),
        })
        .collect()
}

/// `createConstraints`: indexes first, then foreign keys.
pub fn constraint_statements(driver: DbDriver, table: &str, indexes: &[IndexInfo], fks: &[FkInfo]) -> Vec<String> {
    let q = |s: &str| quote_id(s, driver);
    let list = |cols: &[String]| cols.iter().map(|c| q(c)).collect::<Vec<_>>().join(", ");
    let mut stmts = Vec::new();
    for idx in indexes {
        let unique = if idx.unique { "UNIQUE " } else { "" };
        stmts.push(format!("CREATE {unique}INDEX {} ON {} ({})", q(&idx.name), q(table), list(&idx.columns)));
    }
    for fk in fks {
        stmts.push(format!(
            "ALTER TABLE {} ADD CONSTRAINT {} FOREIGN KEY ({}) REFERENCES {} ({})",
            q(table),
            q(&fk.name),
            list(&fk.columns),
            q(&fk.ref_table),
            list(&fk.ref_columns)
        ));
    }
    stmts
}

// ── Execution ────────────────────────────────

/// One statement on its own connection (Node acquires one per step).
async fn query_once(pool: &dyn DriverPool, sql: &str, params: &[Value]) -> DriverResult<ExecutionResult> {
    let mut session = pool.session().await?;
    let result = session.query(sql, params).await;
    session.close(result.is_err()).await;
    result
}

async fn read_columns(pool: &dyn DriverPool, driver: DbDriver, table: &str) -> DriverResult<Vec<ColumnInfo>> {
    let (sql, param, [name, ty]) = read_columns_query(driver, table);
    let res = query_once(pool, sql, &[param]).await?;
    Ok(res
        .rows
        .iter()
        .map(|r| {
            let data_type = field(r, ty);
            ColumnInfo { name: field(r, name), generic_type: normalize_type(&data_type), data_type }
        })
        .collect())
}

async fn create_table(pool: &dyn DriverPool, driver: DbDriver, table: &str, columns: &[ColumnInfo]) -> DriverResult<()> {
    let mut session = pool.session().await?;
    let result = async {
        let dropped = session.query(&drop_table_sql(driver, table), &[]).await;
        // PostgreSQL / Oracle: the table may not exist.
        if driver == DbDriver::Mysql {
            dropped?;
        }
        session.query(&create_table_sql(driver, table, columns), &[]).await.map(|_| ())
    }
    .await;
    session.close(result.is_err()).await;
    result
}

async fn insert_rows(
    pool: &dyn DriverPool,
    driver: DbDriver,
    table: &str,
    columns: &[ColumnInfo],
    rows: &[Row],
    on_batch: &(dyn Fn(usize) + Send + Sync),
) -> DriverResult<()> {
    let names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
    let values = |row: &Row| -> Vec<Value> { names.iter().map(|c| row.get(*c).cloned().unwrap_or(Value::Null)).collect() };
    let mut session = pool.session().await?;
    let result = async {
        match driver {
            DbDriver::Postgresql => session.query("BEGIN", &[]).await.map(|_| ())?,
            DbDriver::Mysql => session.query("START TRANSACTION", &[]).await.map(|_| ())?,
            _ => {}
        }
        for (i, batch) in rows.chunks(BATCH_SIZE).enumerate() {
            if driver == DbDriver::Oracle {
                let sql = insert_sql_for(table, &names, driver, 1);
                for row in batch {
                    session.query(&sql, &values(row)).await?;
                }
            } else {
                let sql = insert_sql_for(table, &names, driver, batch.len());
                let params: Vec<Value> = batch.iter().flat_map(values).collect();
                session.query(&sql, &params).await?;
            }
            on_batch(((i + 1) * BATCH_SIZE).min(rows.len()));
        }
        session.query("COMMIT", &[]).await.map(|_| ())
    }
    .await;
    if result.is_err() {
        let _ = session.query("ROLLBACK", &[]).await;
    }
    session.close(result.is_err()).await;
    result
}

async fn create_constraints(pool: &dyn DriverPool, stmts: &[String]) -> DriverResult<()> {
    if stmts.is_empty() {
        return Ok(());
    }
    let mut session = pool.session().await?;
    let mut result = Ok(());
    for s in stmts {
        if let Err(e) = session.query(s, &[]).await {
            result = Err(e);
            break;
        }
    }
    session.close(result.is_err()).await;
    result
}

async fn read_list(pool: &dyn DriverPool, sql: Option<&str>, table: &str) -> DriverResult<Vec<Row>> {
    match sql {
        Some(sql) => Ok(query_once(pool, sql, &[json!(table)]).await?.rows),
        None => Ok(vec![]),
    }
}

#[allow(clippy::too_many_arguments)]
async fn sync_table(
    source_pool: &dyn DriverPool,
    source_driver: DbDriver,
    target_pool: &dyn DriverPool,
    target_driver: DbDriver,
    mapping: &TableMapping,
    options: SyncOptions,
    label: &str,
    i: usize,
    total_tables: usize,
    on_progress: OnProgress<'_>,
) -> DriverResult<()> {
    let TableMapping { source, target } = mapping;
    on_progress(progress("schema", label, i, total_tables, 0, 0));

    let columns = read_columns(source_pool, source_driver, source).await?;
    let rows = if options.include_data {
        query_once(source_pool, &select_all_sql(source_driver, source), &[]).await?.rows
    } else {
        vec![]
    };

    on_progress(progress("create", label, i, total_tables, 0, rows.len()));
    create_table(target_pool, target_driver, target, &columns).await?;

    if !rows.is_empty() {
        let total = rows.len();
        let on_batch = |inserted: usize| on_progress(progress("insert", label, i, total_tables, inserted, total));
        insert_rows(target_pool, target_driver, target, &columns, &rows, &on_batch).await?;
    }

    if options.include_constraints {
        let indexes = parse_indexes(source_driver, &read_list(source_pool, indexes_sql(source_driver), source).await?);
        let fks = parse_foreign_keys(source_driver, &read_list(source_pool, foreign_keys_sql(source_driver), source).await?);
        if !indexes.is_empty() || !fks.is_empty() {
            create_constraints(target_pool, &constraint_statements(target_driver, target, &indexes, &fks)).await?;
        }
    }

    on_progress(progress("table-done", label, i, total_tables, rows.len(), rows.len()));
    Ok(())
}

/// `executeSync`.
pub async fn execute_sync(
    source_pool: &dyn DriverPool,
    source_driver: DbDriver,
    target_pool: &dyn DriverPool,
    target_driver: DbDriver,
    mapping: &[TableMapping],
    options: SyncOptions,
    on_progress: OnProgress<'_>,
) {
    log::info!(
        "Starting data sync ({} tables, {source_driver} → {target_driver}, constraints {}, data {})",
        mapping.len(),
        options.include_constraints,
        options.include_data
    );
    let total = mapping.len();
    for (i, m) in mapping.iter().enumerate() {
        let label = if m.source == m.target { m.source.clone() } else { format!("{} → {}", m.source, m.target) };
        let outcome =
            sync_table(source_pool, source_driver, target_pool, target_driver, m, options, &label, i, total, on_progress).await;
        if let Err(err) = outcome {
            log::warn!("Sync error for table {label}: {err}");
            let mut p = progress("error", &label, i, total, 0, 0);
            p["error"] = json!(err.message_or(""));
            on_progress(p);
        }
    }
    on_progress(progress("done", "", total, total, 0, 0));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakePool;
    use dblumi_engine::dblumi_driver::row;
    use std::sync::Mutex;

    #[test]
    fn normalises_types() {
        assert_eq!(normalize_type("character varying(255)"), "varchar");
        assert_eq!(normalize_type("NUMBER(10,2)"), "decimal");
        assert_eq!(normalize_type("timestamp(6) with time zone"), "timestamp");
        assert_eq!(normalize_type("TINYINT"), "boolean");
        assert_eq!(normalize_type("int4"), "integer");
        assert_eq!(normalize_type("jsonb"), "text");
        assert_eq!(normalize_type("geometry"), "text");
        assert_eq!(normalize_type("BINARY_DOUBLE"), "float");
    }

    #[test]
    fn ddl_and_constraints() {
        let cols = vec![
            ColumnInfo { name: "id".into(), data_type: "integer".into(), generic_type: "integer" },
            ColumnInfo { name: "Name".into(), data_type: "text".into(), generic_type: "text" },
        ];
        assert_eq!(create_table_sql(DbDriver::Postgresql, "t", &cols), "CREATE TABLE \"t\" (\"id\" INTEGER, \"Name\" TEXT)");
        assert_eq!(create_table_sql(DbDriver::Mysql, "t", &cols), "CREATE TABLE `t` (`id` INT, `Name` TEXT)");
        assert_eq!(create_table_sql(DbDriver::Oracle, "t", &cols), "CREATE TABLE \"T\" (\"ID\" NUMBER(10), \"NAME\" CLOB)");
        assert_eq!(drop_table_sql(DbDriver::Oracle, "t"), "DROP TABLE \"T\"");
        assert_eq!(drop_table_sql(DbDriver::Mysql, "t"), "DROP TABLE IF EXISTS `t`");
        assert_eq!(select_all_sql(DbDriver::Oracle, "t"), "SELECT * FROM \"T\"");
        assert_eq!(select_all_sql(DbDriver::Mysql, "t"), "SELECT * FROM `t`");
        let idx = vec![IndexInfo { name: "i1".into(), columns: vec!["a".into(), "b".into()], unique: true }];
        let fks = vec![FkInfo { name: "fk".into(), columns: vec!["a".into()], ref_table: "p".into(), ref_columns: vec!["id".into()] }];
        assert_eq!(
            constraint_statements(DbDriver::Mysql, "t", &idx, &fks),
            [
                "CREATE UNIQUE INDEX `i1` ON `t` (`a`, `b`)",
                "ALTER TABLE `t` ADD CONSTRAINT `fk` FOREIGN KEY (`a`) REFERENCES `p` (`id`)",
            ]
        );
        assert_eq!(read_columns_query(DbDriver::Oracle, "abc").1, json!("ABC"));
    }

    #[test]
    fn parses_introspection_rows() {
        let pg = vec![row([("index_name", json!("i")), ("is_unique", json!(false)), ("columns", json!(["a", "b"]))])];
        assert_eq!(parse_indexes(DbDriver::Postgresql, &pg), [IndexInfo { name: "i".into(), columns: vec!["a".into(), "b".into()], unique: false }]);
        let my = vec![row([("INDEX_NAME", json!("i")), ("cols", json!("a, b,")), ("is_unique", json!(1))])];
        assert_eq!(parse_indexes(DbDriver::Mysql, &my)[0].columns, ["a", "b"]);
        assert!(parse_indexes(DbDriver::Mysql, &my)[0].unique);
        let fk = vec![row([("CONSTRAINT_NAME", json!("f")), ("cols", json!("x")), ("ref_table", json!("p")), ("ref_cols", json!("id"))])];
        assert_eq!(parse_foreign_keys(DbDriver::Mysql, &fk)[0].ref_columns, ["id"]);
        assert!(to_string_array(Some(&Value::Null)).is_empty());
    }

    #[tokio::test]
    async fn pg_to_mysql() {
        let source = FakePool::new(DbDriver::Postgresql);
        source.reply(
            "information_schema.columns",
            vec![
                row([("column_name", json!("id")), ("data_type", json!("integer"))]),
                row([("column_name", json!("name")), ("data_type", json!("character varying"))]),
            ],
        );
        let rows: Vec<Row> = (0..250).map(|i| row([("id", json!(i)), ("name", json!(format!("n{i}")))])).collect();
        source.reply("SELECT * FROM", rows);
        source.reply("pg_index", vec![row([("index_name", json!("by_name")), ("is_unique", json!(true)), ("columns", json!(["name"]))])]);
        let target = FakePool::new(DbDriver::Mysql);
        target.fail_on("CREATE TABLE `broken`", "Access denied");

        let events = Mutex::new(Vec::new());
        let push = |v: Value| events.lock().unwrap().push(v);
        let mapping = vec![
            TableMapping { source: "people".into(), target: "people".into() },
            TableMapping { source: "people".into(), target: "broken".into() },
        ];
        execute_sync(&source, DbDriver::Postgresql, &target, DbDriver::Mysql, &mapping, SyncOptions { include_constraints: true, include_data: true }, &push).await;

        assert_eq!(source.sqls()[1], "SELECT * FROM \"people\"");
        let sqls = target.sqls();
        assert_eq!(sqls[0], "DROP TABLE IF EXISTS `people`");
        assert_eq!(sqls[1], "CREATE TABLE `people` (`id` INT, `name` VARCHAR(255))");
        assert_eq!(sqls[2], "START TRANSACTION");
        assert!(sqls[3].starts_with("INSERT INTO `people` (`id`, `name`) VALUES (?, ?), (?, ?)"));
        assert_eq!(target.log()[4].1.len(), 100);
        assert_eq!(sqls[5], "COMMIT");
        assert_eq!(sqls[6], "CREATE UNIQUE INDEX `by_name` ON `people` (`name`)");

        let events = events.into_inner().unwrap();
        let phases: Vec<String> = events.iter().map(|e| e["phase"].as_str().unwrap().to_string()).collect();
        assert_eq!(phases, ["schema", "create", "insert", "insert", "table-done", "schema", "create", "error", "done"]);
        assert_eq!(
            events[3],
            json!({ "phase": "insert", "table": "people", "tableIndex": 0, "totalTables": 2, "rowsInserted": 250, "totalRows": 250 })
        );
        assert_eq!(
            events[7],
            json!({ "phase": "error", "table": "people → broken", "tableIndex": 1, "totalTables": 2, "rowsInserted": 0, "totalRows": 0, "error": "Access denied" })
        );
        assert_eq!(events[8], json!({ "phase": "done", "table": "", "tableIndex": 2, "totalTables": 2, "rowsInserted": 0, "totalRows": 0 }));
    }

    #[tokio::test]
    async fn structure_only_to_oracle_ignores_drop_errors() {
        let source = FakePool::new(DbDriver::Mysql);
        source.reply("information_schema.COLUMNS", vec![row([("COLUMN_NAME", json!("id")), ("DATA_TYPE", json!("bigint"))])]);
        let target = FakePool::new(DbDriver::Oracle);
        target.fail_on("DROP", "ORA-00942: table or view does not exist");
        let events = Mutex::new(Vec::new());
        let push = |v: Value| events.lock().unwrap().push(v);
        let mapping = vec![TableMapping { source: "t".into(), target: "t".into() }];
        execute_sync(&source, DbDriver::Mysql, &target, DbDriver::Oracle, &mapping, SyncOptions { include_constraints: false, include_data: false }, &push).await;
        assert_eq!(source.sqls().len(), 1);
        // One connection per step, as Node acquires them.
        assert_eq!((source.sessions(), target.sessions()), (1, 1));
        assert_eq!(target.sqls(), ["DROP TABLE \"T\"", "CREATE TABLE \"T\" (\"ID\" NUMBER(19))"]);
        let phases: Vec<String> = events.lock().unwrap().iter().map(|e| e["phase"].as_str().unwrap().to_string()).collect();
        assert_eq!(phases, ["schema", "create", "table-done", "done"]);
    }

    #[tokio::test]
    async fn oracle_inserts_row_by_row() {
        let source = FakePool::new(DbDriver::Postgresql);
        source.reply("information_schema.columns", vec![row([("column_name", json!("a")), ("data_type", json!("text"))])]);
        source.reply("SELECT * FROM", vec![row([("a", json!("x"))]), row([("b", json!("y"))])]);
        let target = FakePool::new(DbDriver::Oracle);
        let push = |_: Value| {};
        let mapping = vec![TableMapping { source: "s".into(), target: "d".into() }];
        execute_sync(&source, DbDriver::Postgresql, &target, DbDriver::Oracle, &mapping, SyncOptions { include_constraints: false, include_data: true }, &push).await;
        let log = target.log();
        assert_eq!(log[2].0, "INSERT INTO \"D\" (\"A\") VALUES (:1)");
        assert_eq!(log[3].1, vec![Value::Null]);
        assert_eq!(log[4].0, "COMMIT");
    }
}
