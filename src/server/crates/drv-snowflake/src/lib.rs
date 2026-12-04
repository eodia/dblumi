//! Snowflake driver: port of `lib/snowflake.ts` (pooled and dedicated sessions,
//! `runSnowflake`, ping, schema browser, table count, database list, stats,
//! dump) and of the snowflake branches of query-executor, schema.service,
//! connection.service and routes/connections.ts.
//!
//! There is no Rust SDK: [`client`] speaks the Snowflake REST protocol the way
//! snowflake-sdk 3.3.0 does, with JSON results, and [`convert`] turns values
//! into what the SDK returns by default.

mod auth;
mod client;
pub mod convert;
mod datetime;
pub mod options;
mod pool;

use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};
use std::time::Instant;

use dblumi_driver::executor::{cap, leaves_session_clean};
use dblumi_driver::value::{js_string, js_to_number, js_truthy};
use dblumi_driver::{
    async_trait, BatchHooks, BatchOptions, ConnectContext, DbDriver, DbSchema, Driver, DriverError, DriverPool,
    DriverResult, ExecutionResult, PoolOptions, QueryColumn, Row, RunOptions, SchemaColumn, SchemaForeignKey,
    SchemaItem, SchemaItemType, Statement,
};
use regex::Regex;
use serde_json::{json, Value};

pub use client::Session;
use convert::SfValue;
pub use options::{
    construct_hostname, is_private_key, literal as snowflake_literal, normalize_private_key, parse_target, sf_exact,
    sf_ident, snowflake_account, snowflake_options, type_from_json as snowflake_type_from_json, Target,
};
pub use pool::SessionPool;

/// Rows of a table exported by `dump_table`.
const DUMP_MAX_ROWS: u64 = 100_000;
/// SHOW commands return at most 10 000 rows.
const SHOW_ROW_CAP: usize = 10_000;

pub struct SnowflakeDriver;

pub static DRIVER: SnowflakeDriver = SnowflakeDriver;

#[async_trait]
impl Driver for SnowflakeDriver {
    fn kind(&self) -> DbDriver {
        DbDriver::Snowflake
    }

    async fn connect(&self, opts: &PoolOptions, _ctx: &ConnectContext) -> DriverResult<Arc<dyn DriverPool>> {
        Ok(Arc::new(SnowflakePool::new(opts.clone())?))
    }
}

/// Result of `runSnowflake`, values not yet serialised (dumps need the JS `Date`s).
pub struct SfResult {
    pub columns: Vec<QueryColumn>,
    keys: Vec<String>,
    cells: Vec<Vec<SfValue>>,
    pub row_count: u64,
    pub duration_ms: u64,
    pub total: u64,
}

impl SfResult {
    pub fn rows(&self) -> Vec<Row> {
        self.cells.iter().map(|c| convert::to_row(&self.keys, c)).collect()
    }

    /// `row[c.name]` for each column: the first column of that name.
    fn cell(&self, row: usize, name: &str) -> &SfValue {
        static UNDEFINED: SfValue = SfValue::Undefined;
        self.keys
            .iter()
            .position(|k| k == name)
            .and_then(|i| self.cells[row].get(i))
            .unwrap_or(&UNDEFINED)
    }

    pub fn into_execution(self) -> ExecutionResult {
        ExecutionResult {
            rows: self.rows(),
            columns: self.columns,
            row_count: self.row_count,
            duration_ms: self.duration_ms,
            total: Some(self.total),
        }
    }
}

/// `runSnowflake(conn, sql, limit, offset)`: rows `offset..offset+limit` of the
/// result (all when `limit` is `None`) and the size of the whole result.
pub async fn run_snowflake(session: &Session, sql: &str, limit: Option<u64>, offset: u64) -> DriverResult<SfResult> {
    let start = Instant::now();
    let data = session.query(sql).await?;
    let columns = convert::columns(&data.rowtype);
    let names: Vec<String> = data.rowtype.iter().map(|c| c.name.clone()).collect();
    let keys = convert::renamed_columns(&names);
    let total = data.total();
    let cells = if columns.is_empty() || total == 0 || offset >= total {
        vec![]
    } else {
        let end = limit.map_or(total, |l| total.min(offset.saturating_add(l)));
        let raw = session.rows(&data, offset, end).await?;
        convert::convert_rows(&raw, &data.rowtype, &data.context())?
    };
    Ok(SfResult {
        columns,
        keys,
        row_count: data.updated_rows().unwrap_or(cells.len() as u64),
        cells,
        duration_ms: start.elapsed().as_millis() as u64,
        total,
    })
}

async fn show_rows(session: &Session, sql: &str) -> DriverResult<Vec<Row>> {
    Ok(run_snowflake(session, sql, None, 0).await?.rows())
}

/// `String(v)` of a row field (`"undefined"` when absent).
fn text(row: &Row, key: &str) -> String {
    row.get(key).map(js_string).unwrap_or_else(|| "undefined".into())
}

/// `row[key] ?? fallback`, as a string.
fn text_or(row: &Row, key: &str, fallback: &str) -> String {
    match row.get(key) {
        None | Some(Value::Null) => fallback.to_string(),
        Some(v) => js_string(v),
    }
}

fn truthy(row: Option<&Row>, key: &str) -> Option<String> {
    row.and_then(|r| r.get(key)).filter(|v| js_truthy(v)).map(js_string)
}

/// `SCHEMA.TABLE` from the schema browser, or a bare table of the target schema.
pub struct TableRef {
    pub schema_ref: String,
    pub name: String,
    pub reference: String,
}

pub fn table_ref(table: &str, database: &str, schema: Option<&str>) -> TableRef {
    let (schema_ref, name) = match table.split_once('.') {
        Some((s, n)) => (sf_exact(s), n.to_string()),
        None => (sf_ident(schema.unwrap_or("PUBLIC")), table.to_string()),
    };
    let db = sf_ident(database);
    TableRef {
        reference: format!("{db}.{schema_ref}.{}", sf_exact(&name)),
        schema_ref: format!("{db}.{schema_ref}"),
        name,
    }
}

/// Database and schema to browse: the connection target, else the session defaults.
async fn resolve_target(session: &Session, target: Option<&str>) -> DriverResult<(String, Option<String>)> {
    let parsed = parse_target(target);
    if let Some(db) = parsed.database {
        return Ok((db, parsed.schema));
    }
    let rows = show_rows(session, "SELECT CURRENT_DATABASE() AS DB, CURRENT_SCHEMA() AS SCH").await?;
    let Some(database) = truthy(rows.first(), "DB") else {
        return Err(DriverError::new(
            "Aucune base Snowflake définie : renseignez le champ Base (ex. ANALYTICS ou ANALYTICS/PUBLIC).",
        ));
    };
    Ok((database, truthy(rows.first(), "SCH")))
}

static ROUTINE_ARGS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\(([^)]*)\)").expect("regex"));
static ROUTINE_RETURN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)RETURN\s+(.+)$").expect("regex"));

/// Builds the schema browser from the SHOW outputs (`getSnowflakeSchema`).
#[allow(clippy::too_many_arguments)]
fn build_schema(
    pinned_schema: bool,
    cols: &[Row],
    views: &[Row],
    tables_info: &[Row],
    pks: &[Row],
    fks: &[Row],
    fns: &[Row],
    procs: &[Row],
) -> DbSchema {
    let name = |row: &Row, sch: &str, tbl: &str| {
        if pinned_schema {
            text(row, tbl)
        } else {
            format!("{}.{}", text(row, sch), text(row, tbl))
        }
    };
    let skip = |row: &Row| text(row, "schema_name").to_uppercase() == "INFORMATION_SCHEMA";
    let view_names: HashSet<String> = views.iter().map(|v| name(v, "schema_name", "name")).collect();
    let comments: HashMap<String, String> =
        tables_info.iter().map(|t| (name(t, "schema_name", "name"), text_or(t, "comment", ""))).collect();
    let pk_cols: HashSet<(String, String)> =
        pks.iter().map(|p| (name(p, "schema_name", "table_name"), text(p, "column_name"))).collect();

    let mut tables: Vec<SchemaItem> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for c in cols {
        if skip(c) {
            continue;
        }
        let key = name(c, "schema_name", "table_name");
        let i = *index.entry(key.clone()).or_insert_with(|| {
            tables.push(SchemaItem {
                name: key.clone(),
                kind: if view_names.contains(&key) { SchemaItemType::View } else { SchemaItemType::Table },
                comment: comments.get(&key).cloned().unwrap_or_default(),
                columns: vec![],
                indexes: vec![],
                foreign_keys: vec![],
                schema: Some(text(c, "schema_name")),
            });
            tables.len() - 1
        });
        let column = text(c, "column_name");
        tables[i].columns.push(SchemaColumn {
            data_type: type_from_json_field(c.get("data_type")),
            nullable: text(c, "null?").to_lowercase() != "false",
            primary_key: pk_cols.contains(&(key, column.clone())),
            name: column,
        });
    }
    for fk in fks {
        let Some(&i) = index.get(&name(fk, "fk_schema_name", "fk_table_name")) else { continue };
        let fk_name = text_or(fk, "fk_name", "");
        let t = &mut tables[i];
        let pos = match t.foreign_keys.iter().position(|f| f.name == fk_name) {
            Some(p) => p,
            None => {
                t.foreign_keys.push(SchemaForeignKey {
                    name: fk_name,
                    fields: vec![],
                    referenced_database: json!(text_or(fk, "pk_schema_name", "")),
                    referenced_table: name(fk, "pk_schema_name", "pk_table_name"),
                    referenced_fields: vec![],
                    on_delete: json!(text_or(fk, "delete_rule", "NO ACTION")),
                    on_update: json!(text_or(fk, "update_rule", "NO ACTION")),
                });
                t.foreign_keys.len() - 1
            }
        };
        t.foreign_keys[pos].fields.push(text(fk, "fk_column_name"));
        t.foreign_keys[pos].referenced_fields.push(text(fk, "pk_column_name"));
    }
    // "arguments" reads `MY_FN(NUMBER, VARCHAR) RETURN NUMBER`.
    let routine = |r: &Row, kind: &str| {
        let sig = text_or(r, "arguments", "");
        let args = ROUTINE_ARGS.captures(&sig).and_then(|c| c.get(1)).map_or("", |m| m.as_str());
        let ret = ROUTINE_RETURN.captures(&sig).and_then(|c| c.get(1)).map_or("", |m| m.as_str());
        dblumi_driver::row([
            ("name", json!(name(r, "schema_name", "name"))),
            ("kind", json!(kind)),
            ("return_type", json!(ret)),
            ("arguments", json!(args)),
            ("language", json!(text_or(r, "language", "sql").to_lowercase())),
        ])
    };
    let user_defined = |r: &&Row| text_or(r, "is_builtin", "N") != "Y" && !skip(r);
    let functions = fns
        .iter()
        .filter(user_defined)
        .map(|f| routine(f, "function"))
        .chain(procs.iter().filter(user_defined).map(|p| routine(p, "procedure")))
        .collect();
    DbSchema { tables, functions }
}

fn type_from_json_field(v: Option<&Value>) -> String {
    match v {
        // `JSON.parse(String(undefined))` throws, then `String(undefined ?? 'UNKNOWN')`.
        None => "UNKNOWN".into(),
        Some(v) => snowflake_type_from_json(v),
    }
}

/// The pool of one Snowflake connection (`SnowflakeClient`).
pub struct SnowflakePool {
    sessions: SessionPool,
}

impl SnowflakePool {
    pub fn new(opts: PoolOptions) -> DriverResult<Self> {
        Ok(Self { sessions: SessionPool::new(opts, None)? })
    }

    /// A pool talking to `base_url` instead of `https://<account>.snowflakecomputing.com`.
    pub fn with_endpoint(opts: PoolOptions, base_url: impl Into<String>) -> DriverResult<Self> {
        Ok(Self { sessions: SessionPool::new(opts, Some(base_url.into()))? })
    }

    /// `client.dedicated(fn)` around one statement or batch: the session is always logged out.
    async fn run_dedicated(&self, sql: &str, limit: Option<u64>, offset: u64, target: Option<&str>) -> DriverResult<SfResult> {
        let session = self.sessions.dedicated(target).await?;
        let result = run_snowflake(&session, sql, limit, offset).await;
        session.close().await;
        result
    }

    pub async fn stats_json(&self, target: Option<&str>) -> DriverResult<Value> {
        let session = self.sessions.acquire(target).await?;
        let v = show_rows(&session, "SELECT CURRENT_VERSION() AS V").await?;
        let tz = show_rows(&session, "SHOW PARAMETERS LIKE 'TIMEZONE' IN SESSION").await.unwrap_or_default();
        Ok(json!({
            "version": truthy(v.first(), "V").map(|v| format!("Snowflake {v}")),
            "encoding": "UTF-8",
            "timezone": truthy(tz.first(), "value"),
            "sizePretty": null,
            "sizeBytes": null,
        }))
    }
}

#[async_trait]
impl DriverPool for SnowflakePool {
    fn kind(&self) -> DbDriver {
        DbDriver::Snowflake
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    /// `pingSnowflake`: signs in, then checks the warehouse, database and schema
    /// so that a typo fails here rather than as an empty schema browser.
    async fn ping(&self, target: Option<&str>) -> DriverResult<()> {
        let warehouse = self.sessions.options().option("warehouse").filter(|w| !w.is_empty()).map(str::to_string);
        let session = self.sessions.acquire(target).await?;
        let ctx = show_rows(&session, "SELECT CURRENT_VERSION() AS V, CURRENT_WAREHOUSE() AS WH").await?;
        if let Some(wh) = warehouse {
            if truthy(ctx.first(), "WH").is_none() {
                return Err(DriverError::new(format!("Warehouse '{wh}' introuvable ou inaccessible avec ce rôle.")));
            }
        }
        let Target { database: Some(database), schema } = parse_target(target) else { return Ok(()) };
        let schemas = show_rows(&session, &format!("SHOW SCHEMAS IN DATABASE {}", sf_ident(&database))).await?;
        if let Some(schema) = schema {
            if !schemas.iter().any(|r| text(r, "name").to_uppercase() == schema.to_uppercase()) {
                return Err(DriverError::new(format!("Schéma '{schema}' introuvable dans la base '{database}'.")));
            }
        }
        Ok(())
    }

    /// Statements that change session state (`USE`, `ALTER SESSION`, `BEGIN`…)
    /// run on a dedicated session and never reach the pool.
    async fn run_statement(&self, statement: &Statement, opts: &RunOptions) -> DriverResult<ExecutionResult> {
        let sql = statement.sql();
        let limit = cap(opts.limit).map(u64::from);
        let target = opts.target.as_deref();
        let result = if leaves_session_clean(sql, DbDriver::Snowflake) {
            let session = self.sessions.acquire(target).await?;
            run_snowflake(&session, sql, limit, opts.offset).await?
        } else {
            self.run_dedicated(sql, limit, opts.offset, target).await?
        };
        Ok(result.into_execution())
    }

    /// The whole batch runs on one dedicated session, logged out afterwards.
    async fn run_batch(&self, statements: &[Statement], opts: &BatchOptions, hooks: &mut dyn BatchHooks) -> DriverResult<()> {
        let session = self.sessions.dedicated(opts.target.as_deref()).await?;
        let limit = cap(opts.limit).map(u64::from);
        let mut outcome = Ok(());
        for (i, st) in statements.iter().enumerate() {
            hooks.on_start(i).await;
            match run_snowflake(&session, st.sql(), limit, 0).await {
                Ok(r) => hooks.on_result(i, r.into_execution()).await,
                Err(e) => {
                    outcome = Err(e);
                    break;
                }
            }
        }
        session.close().await;
        outcome
    }

    /// `getSnowflakeSchema`. SHOW commands read metadata without a running
    /// warehouse, so browsing never spends credits. With a pinned schema,
    /// tables keep a bare name; across a database they are `SCHEMA.TABLE`.
    async fn schema(&self, target: Option<&str>) -> DriverResult<DbSchema> {
        let session = self.sessions.acquire(target).await?;
        let (database, schema) = resolve_target(&session, target).await?;
        let scope = match &schema {
            Some(s) => format!("SCHEMA {}.{}", sf_ident(&database), sf_ident(s)),
            None => format!("DATABASE {}", sf_ident(&database)),
        };
        let s = &*session;
        let sql = ["COLUMNS", "VIEWS", "TABLES", "PRIMARY KEYS", "IMPORTED KEYS", "USER FUNCTIONS", "PROCEDURES"]
            .map(|what| format!("SHOW {what} IN {scope}"));
        let (cols, views, tables_info, pks, fks, fns, procs) = tokio::join!(
            show_rows(s, &sql[0]),
            show_rows(s, &sql[1]),
            show_rows(s, &sql[2]),
            show_rows(s, &sql[3]),
            show_rows(s, &sql[4]),
            show_rows(s, &sql[5]),
            show_rows(s, &sql[6]),
        );
        let (cols, views, tables_info, pks, fks) = (cols?, views?, tables_info?, pks?, fks?);
        if cols.len() >= SHOW_ROW_CAP {
            log::warn!(
                "Snowflake SHOW COLUMNS capped at 10 000 rows — pin a schema to browse the rest (database {database}, schema {schema:?})"
            );
        }
        Ok(build_schema(
            schema.is_some(),
            &cols,
            &views,
            &tables_info,
            &pks,
            &fks,
            &fns.unwrap_or_default(),
            &procs.unwrap_or_default(),
        ))
    }

    /// `countSnowflakeTable`: row count from table metadata (no warehouse
    /// needed), `COUNT(*)` for views.
    async fn table_count(&self, table: &str, target: Option<&str>) -> DriverResult<f64> {
        let session = self.sessions.acquire(target).await?;
        let (database, schema) = resolve_target(&session, target).await?;
        let t = table_ref(table, &database, schema.as_deref());
        // LIKE is case-insensitive and `_` a wildcard here: keep the exact match only.
        let shown = show_rows(
            &session,
            &format!("SHOW TABLES LIKE {} IN SCHEMA {}", snowflake_literal(&json!(t.name)), t.schema_ref),
        )
        .await?;
        if let Some(rows) = shown.iter().find(|r| text(r, "name") == t.name).and_then(|r| r.get("rows")) {
            if !rows.is_null() {
                return Ok(js_to_number(rows));
            }
        }
        let rows = show_rows(&session, &format!("SELECT COUNT(*) AS N FROM {}", t.reference)).await?;
        Ok(rows.first().and_then(|r| r.get("N")).filter(|v| !v.is_null()).map_or(0.0, js_to_number))
    }

    /// Databases, or `DB/SCHEMA` targets once a database is pinned (re-injectable into switch-database).
    async fn list_databases(&self, target: Option<&str>) -> DriverResult<Vec<String>> {
        let session = self.sessions.acquire(target).await?;
        let Some(database) = parse_target(target).database else {
            return Ok(show_rows(&session, "SHOW DATABASES").await?.iter().map(|r| text(r, "name")).collect());
        };
        let schemas = show_rows(&session, &format!("SHOW SCHEMAS IN DATABASE {}", sf_ident(&database))).await?;
        Ok(schemas
            .iter()
            .map(|r| text(r, "name"))
            .filter(|s| s.to_uppercase() != "INFORMATION_SCHEMA")
            .map(|s| format!("{database}/{s}"))
            .collect())
    }

    async fn stats(&self, target: Option<&str>) -> DriverResult<Value> {
        self.stats_json(target).await
    }

    /// `dumpSnowflakeTable`: `GET_DDL`, then one INSERT per row (100 000 at most).
    async fn dump_table(&self, table: &str, include_data: bool, target: Option<&str>) -> DriverResult<String> {
        let session = self.sessions.acquire(target).await?;
        let (database, schema) = resolve_target(&session, target).await?;
        let reference = table_ref(table, &database, schema.as_deref()).reference;
        let ddl = show_rows(&session, &format!("SELECT GET_DDL('TABLE', {}) AS DDL", snowflake_literal(&json!(reference))))
            .await?;
        let ddl = ddl.first().map(|r| text_or(r, "DDL", "")).unwrap_or_default();
        let mut parts = vec![format!("-- Table: {}", reference.replace(['\r', '\n'], " ")), ddl.trim().to_string()];
        if include_data {
            let data = run_snowflake(&session, &format!("SELECT * FROM {reference}"), Some(DUMP_MAX_ROWS), 0).await?;
            let cols = data
                .columns
                .iter()
                .map(|c| format!("\"{}\"", c.name.replace('"', "\"\"")))
                .collect::<Vec<_>>()
                .join(", ");
            for i in 0..data.cells.len() {
                let values = data
                    .columns
                    .iter()
                    .map(|c| options::value_literal(data.cell(i, &c.name)))
                    .collect::<Vec<_>>()
                    .join(", ");
                parts.push(format!("INSERT INTO {reference} ({cols}) VALUES ({values});"));
            }
            if data.total > DUMP_MAX_ROWS {
                parts.push(format!("-- data truncated at {DUMP_MAX_ROWS} rows"));
            }
        }
        Ok(parts.join("\n"))
    }

    async fn close(&self) {
        self.sessions.close().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(v: Value) -> Row {
        v.as_object().cloned().unwrap()
    }

    #[test]
    fn builds_table_references() {
        let t = table_ref("orders", "analytics", None);
        assert_eq!((t.schema_ref.as_str(), t.name.as_str()), ("analytics.PUBLIC", "orders"));
        assert_eq!(t.reference, "analytics.PUBLIC.\"orders\"");
        let t = table_ref("raw.ORDERS.2024", "SALES DB", Some("x"));
        assert_eq!(t.reference, "\"SALES DB\".\"raw\".\"ORDERS.2024\"");
        assert_eq!(table_ref("T", "DB", Some("s")).reference, "DB.s.T");
    }

    #[test]
    fn builds_the_schema_browser_from_show_outputs() {
        let cols = vec![
            r(json!({"schema_name": "RAW", "table_name": "ORDERS", "column_name": "ID", "data_type": r#"{"type":"FIXED","precision":38,"scale":0}"#, "null?": "false"})),
            r(json!({"schema_name": "RAW", "table_name": "ORDERS", "column_name": "CUST", "data_type": r#"{"type":"TEXT","length":10}"#, "null?": "true"})),
            r(json!({"schema_name": "RAW", "table_name": "V", "column_name": "X", "data_type": r#"{"type":"REAL"}"#, "null?": "true"})),
            r(json!({"schema_name": "INFORMATION_SCHEMA", "table_name": "T", "column_name": "X", "data_type": "{}", "null?": "true"})),
        ];
        let views = vec![r(json!({"schema_name": "RAW", "name": "V"}))];
        let tables = vec![r(json!({"schema_name": "RAW", "name": "ORDERS", "comment": "all orders"}))];
        let pks = vec![r(json!({"schema_name": "RAW", "table_name": "ORDERS", "column_name": "ID"}))];
        let fks = vec![r(json!({
            "fk_schema_name": "RAW", "fk_table_name": "ORDERS", "fk_name": "FK_C", "fk_column_name": "CUST",
            "pk_schema_name": "RAW", "pk_table_name": "CUSTOMERS", "pk_column_name": "ID", "delete_rule": null, "update_rule": "CASCADE"
        }))];
        let fns = vec![
            r(json!({"schema_name": "RAW", "name": "ADD1", "arguments": "ADD1(NUMBER, VARCHAR) RETURN NUMBER", "language": "SQL", "is_builtin": "N"})),
            r(json!({"schema_name": "RAW", "name": "BUILTIN", "arguments": "B() RETURN NUMBER", "is_builtin": "Y"})),
        ];
        let procs = vec![r(json!({"schema_name": "RAW", "name": "P", "arguments": "P() RETURN VARCHAR", "language": "JAVASCRIPT"}))];
        let s = build_schema(false, &cols, &views, &tables, &pks, &fks, &fns, &procs);
        assert_eq!(s.tables.len(), 2);
        let orders = &s.tables[0];
        assert_eq!((orders.name.as_str(), orders.kind, orders.comment.as_str()), ("RAW.ORDERS", SchemaItemType::Table, "all orders"));
        assert_eq!(orders.columns[0].data_type, "NUMBER(38,0)");
        assert!(orders.columns[0].primary_key && !orders.columns[0].nullable);
        assert_eq!(orders.columns[1].data_type, "VARCHAR(10)");
        let fk = &orders.foreign_keys[0];
        assert_eq!(fk.referenced_table, "RAW.CUSTOMERS");
        assert_eq!((fk.on_delete.clone(), fk.on_update.clone()), (json!("NO ACTION"), json!("CASCADE")));
        assert_eq!(fk.referenced_database, json!("RAW"));
        assert_eq!(s.tables[1].kind, SchemaItemType::View);
        assert_eq!(s.functions.len(), 2);
        assert_eq!(
            Value::Object(s.functions[0].clone()),
            json!({"name": "RAW.ADD1", "kind": "function", "return_type": "NUMBER", "arguments": "NUMBER, VARCHAR", "language": "sql"})
        );
        assert_eq!(s.functions[1]["kind"], json!("procedure"));
        assert_eq!(s.functions[1]["language"], json!("javascript"));
        let pinned = build_schema(true, &cols, &views, &tables, &pks, &fks, &fns, &procs);
        assert_eq!(pinned.tables[0].name, "ORDERS");
    }
}
