//! Trino driver: port of `lib/trino.ts` (see [`client`]) and of the `trino`
//! branches of `lib/connection-manager.ts` (client creation),
//! `lib/query-executor.ts` (`executeTrino`), `services/connection.service.ts`
//! (ping), `services/schema.service.ts` (`getTrinoSchema`) and
//! `routes/connections.ts` (table-count, databases, stats, `dumpTrino`).
//!
//! Trino is pure HTTP: [`TrinoClient`] speaks the `/v1/statement` protocol with
//! reqwest exactly like `trino-client` did. Other crates may reach it with
//! `pool.as_any().downcast_ref::<TrinoPool>()`.

pub mod client;

use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use dblumi_driver::executor::inject_trino_limit;
use dblumi_driver::value::{js_string, js_to_number};
use dblumi_driver::{
    async_trait, dump, ConnectContext, DbDriver, DbSchema, Driver, DriverError, DriverPool, DriverResult,
    ExecutionResult, PoolOptions, RunOptions, SchemaColumn, SchemaItem, SchemaItemType, Statement,
};
use serde_json::{json, Value};

pub use client::{
    cell_string, connection_error, parse_trino_target, quote_trino_ident, quote_trino_string, quote_trino_table,
    server_url, RunTrinoOptions, TrinoClient, TrinoClientOptions, TrinoResult, TrinoTarget, Transport,
    TRINO_DEFAULT_PORT, TRINO_PING_TIMEOUT_MS,
};

pub struct TrinoDriver;

pub static DRIVER: TrinoDriver = TrinoDriver;

#[async_trait]
impl Driver for TrinoDriver {
    fn kind(&self) -> DbDriver {
        DbDriver::Trino
    }

    async fn connect(&self, opts: &PoolOptions, _ctx: &ConnectContext) -> DriverResult<Arc<dyn DriverPool>> {
        let pool = TrinoPool::new(opts)?;
        log::info!("Trino client created");
        Ok(Arc::new(pool))
    }
}

/// Schemas introspected in one pass when no schema is pinned on the connection.
const TRINO_MAX_SCHEMAS: usize = 50;

/// Listing a catalog's tables is cheap on Trino: one metastore listing per
/// schema. Listing its columns is not — `information_schema.columns` loads the
/// metadata of EVERY table and runs the access-control check per table. On a
/// production datalake that takes minutes, or fails outright on a single
/// unreadable table, while ordinary queries keep working because they touch one
/// table. So the table list gets its own query and a deadline, and columns are
/// best effort on top of it.
const TRINO_TABLES_TIMEOUT_MS: u64 = 30_000;
const TRINO_COLUMNS_TIMEOUT_MS: u64 = 20_000;
/// Past this many column rows the payload is too heavy for the browser anyway.
const TRINO_MAX_COLUMN_ROWS: usize = 50_000;

/// Hard row cap of a dump: a Trino table is typically a data-lake table, and the
/// whole result set is materialised in memory before being serialised.
const TRINO_DUMP_MAX_ROWS: usize = 100_000;

/// The live client of one Trino connection (stateless HTTP: nothing to close).
pub struct TrinoPool {
    client: TrinoClient,
}

impl TrinoPool {
    pub fn new(opts: &PoolOptions) -> DriverResult<Self> {
        let client = TrinoClient::new(&TrinoClientOptions {
            host: opts.host.clone(),
            port: opts.port,
            username: opts.username.clone(),
            password: opts.password.clone(),
            ssl: opts.ssl,
            database: opts.database.clone(),
        })?;
        Ok(Self { client })
    }

    pub fn client(&self) -> &TrinoClient {
        &self.client
    }

    /// `runTrino(client, sql, target, opts)`.
    pub async fn run(&self, sql: &str, target: Option<&TrinoTarget>, opts: RunTrinoOptions) -> DriverResult<TrinoResult> {
        self.client.run(sql, target, opts).await
    }

    /// `getTrinoSchema`: introspection through the catalog's `information_schema`.
    ///
    /// Two modes, driven by the connection target ("catalog" or "catalog/schema"):
    ///  - pinned schema  -> bare table names (`orders`)
    ///  - catalog only   -> qualified names (`default.orders`), because the front-end
    ///    builds `SELECT * FROM ${tableName}` without qualification.
    ///
    /// When columns cannot be read in time, tables are served without them.
    /// Trino exposes no primary keys, no indexes, no foreign keys and no user
    /// routines: those collections are always empty.
    async fn trino_schema(&self, target: Option<&str>) -> DriverResult<DbSchema> {
        let TrinoTarget { catalog, schema } = parse_trino_target(target);
        let Some(catalog) = catalog else {
            return Err(DriverError::new(
                "Aucun catalogue Trino défini : renseignez le champ Catalogue (ex. hive ou hive/default).",
            ));
        };
        let cat = quote_trino_ident(&catalog);
        let listing = RunTrinoOptions { timeout_ms: Some(TRINO_TABLES_TIMEOUT_MS), max_rows: None };

        let (where_clause, name_expr) = match &schema {
            Some(schema) => (format!("table_schema = {}", quote_trino_string(schema)), "table_name"),
            None => {
                // `SHOW SCHEMAS` + `IN (...)` is pushed down to the connector, while a
                // `NOT IN (...)` filter makes Trino enumerate metadata for the whole catalog.
                let shown = self.run(&format!("SHOW SCHEMAS FROM {cat}"), None, listing).await?;
                let all: Vec<String> = shown
                    .data
                    .iter()
                    .map(|r| cell_string(r.first()))
                    .filter(|s| {
                        !s.is_empty() && !matches!(s.to_lowercase().as_str(), "information_schema" | "pg_catalog" | "sys")
                    })
                    .collect();
                if all.len() > TRINO_MAX_SCHEMAS {
                    log::warn!(
                        "Trino schema list truncated — pin a schema on the connection to browse the rest (catalog {catalog}, total {}, kept {TRINO_MAX_SCHEMAS})",
                        all.len()
                    );
                }
                let schemas = &all[..all.len().min(TRINO_MAX_SCHEMAS)];
                if schemas.is_empty() {
                    return Ok(DbSchema::default());
                }
                let list = schemas.iter().map(|s| quote_trino_string(s)).collect::<Vec<_>>().join(", ");
                (format!("table_schema IN ({list})"), "table_schema || '.' || table_name")
            }
        };

        let tables = self
            .run(
                &format!(
                    "SELECT {name_expr} AS table_name, table_type\n     FROM {cat}.information_schema.tables\n     WHERE {where_clause}\n     ORDER BY 1"
                ),
                None,
                listing,
            )
            .await?;

        // An empty list is ambiguous: an empty schema, or a schema that does not
        // exist at all. Resolve it here — only on that path.
        if tables.rows.is_empty() {
            if let Some(schema) = &schema {
                let shown = self.run(&format!("SHOW SCHEMAS FROM {cat}"), None, listing).await?;
                let wanted = schema.to_lowercase();
                if !shown.data.iter().any(|r| cell_string(r.first()).to_lowercase() == wanted) {
                    return Err(DriverError::new(format!(
                        "Schéma '{schema}' introuvable dans le catalogue '{catalog}' : corrigez le champ Catalogue de la connexion."
                    )));
                }
            }
        }

        // A JS Map: a repeated name replaces the item in place.
        let mut items: Vec<SchemaItem> = Vec::new();
        let mut index: HashMap<String, usize> = HashMap::new();
        for row in &tables.rows {
            let name = js_string(row.get("table_name").unwrap_or(&Value::Null));
            let kind = if row.get("table_type").and_then(Value::as_str) == Some("VIEW") {
                SchemaItemType::View
            } else {
                SchemaItemType::Table
            };
            let item = SchemaItem {
                name: name.clone(),
                kind,
                comment: String::new(),
                columns: vec![],
                indexes: vec![],
                foreign_keys: vec![],
                schema: None,
            };
            match index.get(&name) {
                Some(&i) => items[i] = item,
                None => {
                    index.insert(name, items.len());
                    items.push(item);
                }
            }
        }

        let columns = self
            .run(
                &format!(
                    "SELECT {name_expr} AS table_name, column_name, data_type, is_nullable\n       FROM {cat}.information_schema.columns\n       WHERE {where_clause}\n       ORDER BY 1, ordinal_position"
                ),
                None,
                RunTrinoOptions { timeout_ms: Some(TRINO_COLUMNS_TIMEOUT_MS), max_rows: Some(TRINO_MAX_COLUMN_ROWS) },
            )
            .await;
        match columns {
            Ok(columns) => {
                let text = |row: &dblumi_driver::Row, key: &str| {
                    js_string(row.get(key).unwrap_or(&Value::Null))
                };
                // Rows come ordered by table, so a capped drain cuts the LAST table
                // midway: leave it without columns rather than show a partial list.
                let cut_table = columns
                    .truncated
                    .then(|| columns.rows.last().map(|r| text(r, "table_name")).unwrap_or_else(|| "undefined".into()));
                // Some connectors (memory, verified on Trino 483) ignore the schema
                // prefix and list the whole catalog once per `IN (...)` entry.
                let mut seen = HashSet::new();
                for row in &columns.rows {
                    let name = text(row, "table_name");
                    if cut_table.as_deref() == Some(name.as_str()) {
                        continue;
                    }
                    let column = text(row, "column_name");
                    if !seen.insert(format!("{name}\u{0}{column}")) {
                        continue;
                    }
                    if let Some(&i) = index.get(&name) {
                        items[i].columns.push(SchemaColumn {
                            name: column,
                            data_type: text(row, "data_type"),
                            nullable: row.get("is_nullable").and_then(Value::as_str) == Some("YES"),
                            primary_key: false,
                        });
                    }
                }
                if columns.truncated {
                    log::warn!(
                        "Trino column list truncated — pin a schema on the connection to load every column (catalog {catalog}, maxRows {TRINO_MAX_COLUMN_ROWS})"
                    );
                }
            }
            Err(err) => log::warn!(
                "Trino column introspection failed — serving table names only (catalog {catalog}, tables {}): {}",
                items.len(),
                err
            ),
        }

        Ok(DbSchema { tables: items, functions: vec![] })
    }
}

#[async_trait]
impl DriverPool for TrinoPool {
    fn kind(&self) -> DbDriver {
        DbDriver::Trino
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    /// `pingTrino`: `SELECT 1`, then the catalog AND the schema are resolved, so
    /// a typo in either half fails here rather than later as an empty browser.
    async fn ping(&self, target: Option<&str>) -> DriverResult<()> {
        self.client.ping(&parse_trino_target(target), TRINO_PING_TIMEOUT_MS).await
    }

    /// `executeTrino`.
    async fn run_statement(&self, statement: &Statement, opts: &RunOptions) -> DriverResult<ExecutionResult> {
        let start = Instant::now();
        let wrapped = inject_trino_limit(statement.sql(), opts.limit, opts.offset);
        let result = self.run(&wrapped, None, RunTrinoOptions::default()).await?;
        // A DML statement returns no rows: report the coordinator's updateCount so
        // the editor does not claim "0 row" after a successful write.
        let row_count = match result.update_count {
            Some(n) if result.columns.is_empty() => n as u64,
            _ => result.row_count,
        };
        Ok(ExecutionResult {
            columns: result.columns,
            rows: result.rows,
            row_count,
            duration_ms: start.elapsed().as_millis() as u64,
            total: None,
        })
    }

    async fn schema(&self, target: Option<&str>) -> DriverResult<DbSchema> {
        self.trino_schema(target).await
    }

    /// `table` may be `schema.table` (see the schema): each segment is quoted.
    async fn table_count(&self, table: &str, target: Option<&str>) -> DriverResult<f64> {
        let target = parse_trino_target(target);
        let r = self
            .run(&format!("SELECT COUNT(*) AS c FROM {}", quote_trino_table(table)), Some(&target), RunTrinoOptions::default())
            .await?;
        Ok(js_to_number(r.data.first().and_then(|row| row.first()).unwrap_or(&Value::Null)))
    }

    /// Returned values must be re-injectable into switch-database, hence the
    /// `catalog/schema` shape once a catalog is known.
    async fn list_databases(&self, target: Option<&str>) -> DriverResult<Vec<String>> {
        let Some(catalog) = parse_trino_target(target).catalog else {
            let r = self.run("SHOW CATALOGS", None, RunTrinoOptions::default()).await?;
            return Ok(r.data.iter().map(|row| cell_string(row.first())).collect());
        };
        let r = self
            .run(
                &format!("SELECT schema_name FROM {}.information_schema.schemata ORDER BY 1", quote_trino_ident(&catalog)),
                None,
                RunTrinoOptions::default(),
            )
            .await?;
        Ok(r.data
            .iter()
            .map(|row| cell_string(row.first()))
            .filter(|s| !s.is_empty() && s != "information_schema")
            .map(|s| format!("{catalog}/{s}"))
            .collect())
    }

    /// Trino has no catalog-level size metric.
    async fn stats(&self, _target: Option<&str>) -> DriverResult<Value> {
        let r = self.run("SELECT version()", None, RunTrinoOptions::default()).await?;
        let version = cell_string(r.data.first().and_then(|row| row.first()));
        Ok(json!({
            "version": format!("Trino {version}"),
            "encoding": "UTF-8",
            "timezone": null,
            "sizePretty": null,
            "sizeBytes": null,
        }))
    }

    /// `dumpTrino`. Rows are read POSITIONALLY. `SHOW CREATE TABLE` fails on a
    /// view — the error surfaces as is. Catalog/schema are those of the client.
    async fn dump_table(&self, table: &str, include_data: bool, _target: Option<&str>) -> DriverResult<String> {
        let ident = quote_trino_table(table);
        let mut parts = vec![format!("-- Table: {}", dump::comment_safe(table))];
        let ddl = self.run(&format!("SHOW CREATE TABLE {ident}"), None, RunTrinoOptions::default()).await?;
        parts.push(format!("{};", cell_string(ddl.data.first().and_then(|row| row.first()))));
        if include_data {
            let rows = self
                .run(
                    &format!("SELECT * FROM {ident}"),
                    None,
                    RunTrinoOptions { timeout_ms: None, max_rows: Some(TRINO_DUMP_MAX_ROWS) },
                )
                .await?;
            let cols = rows.columns.iter().map(|c| quote_trino_ident(&c.name)).collect::<Vec<_>>().join(", ");
            for row in &rows.data {
                let values = row.iter().map(|v| dump::escape_value(v, DbDriver::Trino)).collect::<Vec<_>>().join(", ");
                parts.push(format!("INSERT INTO {ident} ({cols}) VALUES ({values});"));
            }
            if rows.truncated {
                parts.push(format!("-- data truncated at {TRINO_DUMP_MAX_ROWS} rows"));
            }
        }
        Ok(parts.join("\n"))
    }

    /// Stateless HTTP client: nothing to close.
    async fn close(&self) {}
}
