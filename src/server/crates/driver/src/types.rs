//! Driver-agnostic types shared by the engine and every driver crate
//! (port of `lib/drivers.ts`, `lib/format.ts` and the types of
//! `lib/query-executor.ts` / `lib/connection-manager.ts`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The `driver` column of a connection. Serde names are the Node ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DbDriver {
    Postgresql,
    Mysql,
    Oracle,
    Sqlite,
    Trino,
    Mongodb,
    Mssql,
    Snowflake,
    Redis,
    /// An API collection (the HTTP client), not a database.
    Http,
}

/// What the API can do per driver (`DRIVER_SUPPORT`). Routes check this table
/// instead of repeating `driver == …` lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DriverSupport {
    pub db_users: bool,
    pub import_wizard: bool,
    pub sync: bool,
    pub create_database: bool,
    pub functions: bool,
}

impl DbDriver {
    /// `DB_DRIVERS`, in the Node order.
    pub const ALL: [DbDriver; 10] = [
        DbDriver::Postgresql,
        DbDriver::Mysql,
        DbDriver::Oracle,
        DbDriver::Sqlite,
        DbDriver::Trino,
        DbDriver::Mongodb,
        DbDriver::Mssql,
        DbDriver::Snowflake,
        DbDriver::Redis,
        DbDriver::Http,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            DbDriver::Postgresql => "postgresql",
            DbDriver::Mysql => "mysql",
            DbDriver::Oracle => "oracle",
            DbDriver::Sqlite => "sqlite",
            DbDriver::Trino => "trino",
            DbDriver::Mongodb => "mongodb",
            DbDriver::Mssql => "mssql",
            DbDriver::Snowflake => "snowflake",
            DbDriver::Redis => "redis",
            DbDriver::Http => "http",
        }
    }

    pub fn parse(s: &str) -> Option<DbDriver> {
        DbDriver::ALL.into_iter().find(|d| d.as_str() == s)
    }

    /// `DRIVER_LABELS`: human name, for error messages.
    pub fn label(self) -> &'static str {
        match self {
            DbDriver::Postgresql => "PostgreSQL",
            DbDriver::Mysql => "MySQL",
            DbDriver::Oracle => "Oracle",
            DbDriver::Sqlite => "SQLite",
            DbDriver::Trino => "Trino",
            DbDriver::Mongodb => "MongoDB",
            DbDriver::Mssql => "SQL Server",
            DbDriver::Snowflake => "Snowflake",
            DbDriver::Redis => "Redis",
            DbDriver::Http => "API HTTP",
        }
    }

    /// `DRIVER_SUPPORT[driver]`.
    pub fn support(self) -> DriverSupport {
        let s = |db_users, import_wizard, sync, create_database, functions| DriverSupport {
            db_users,
            import_wizard,
            sync,
            create_database,
            functions,
        };
        match self {
            DbDriver::Postgresql | DbDriver::Mysql => s(true, true, true, true, true),
            DbDriver::Oracle => s(true, true, true, false, true),
            DbDriver::Mongodb => s(false, true, false, false, false),
            DbDriver::Mssql => s(false, true, false, true, true),
            DbDriver::Sqlite | DbDriver::Trino | DbDriver::Snowflake | DbDriver::Redis | DbDriver::Http => {
                s(false, false, false, false, false)
            }
        }
    }

    /// `isSqlDriver`: every driver but MongoDB and Redis speaks SQL.
    pub fn is_sql(self) -> bool {
        !matches!(self, DbDriver::Mongodb | DbDriver::Redis | DbDriver::Http)
    }
}

impl std::fmt::Display for DbDriver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// `quoteIdent`: double quotes by default, backticks for MySQL, brackets for
/// SQL Server; the closing character is escaped by doubling.
pub fn quote_ident(driver: DbDriver, name: &str) -> String {
    match driver {
        DbDriver::Mysql => format!("`{}`", name.replace('`', "``")),
        DbDriver::Mssql => format!("[{}]", name.replace(']', "]]")),
        _ => format!("\"{}\"", name.replace('"', "\"\"")),
    }
}

/// `quoteTable`: Trino, SQL Server and Snowflake list tables outside the
/// default schema as `schema.table`, each part quoted on its own. PostgreSQL
/// does too outside `public`; its table names keep any further dot.
pub fn quote_table(driver: DbDriver, name: &str) -> String {
    if matches!(driver, DbDriver::Trino | DbDriver::Mssql | DbDriver::Snowflake) && name.contains('.') {
        return name.split('.').map(|part| quote_ident(driver, part)).collect::<Vec<_>>().join(".");
    }
    if driver == DbDriver::Postgresql {
        if let Some((schema, table)) = name.split_once('.') {
            return format!("{}.{}", quote_ident(driver, schema), quote_ident(driver, table));
        }
    }
    quote_ident(driver, name)
}

/// `formatBytes`: human-readable size (KB / MB / GB).
pub fn format_bytes(bytes: f64) -> String {
    if bytes > 1_073_741_824.0 {
        format!("{:.1} GB", bytes / 1_073_741_824.0)
    } else if bytes > 1_048_576.0 {
        format!("{:.1} MB", bytes / 1_048_576.0)
    } else {
        format!("{} KB", crate::value::js_number_string((bytes / 1024.0 + 0.5).floor()))
    }
}

/// Decrypted settings of a connection (`PoolOptions` of connection-manager.ts).
#[derive(Clone, Debug, PartialEq)]
pub struct PoolOptions {
    pub driver: DbDriver,
    /// MongoDB: a hostname, or a credential-free `mongodb[+srv]://` URI.
    pub host: Option<String>,
    pub port: Option<i64>,
    /// PostgreSQL/MySQL/Oracle/MongoDB: database name. Trino: "catalog" or
    /// "catalog/schema". Snowflake: "DB" or "DB/SCHEMA". Redis: db index.
    pub database: Option<String>,
    pub username: Option<String>,
    /// Always `Some` (possibly empty) except for SQLite, like Node.
    pub password: Option<String>,
    pub ssl: bool,
    /// SQLite only.
    pub file_path: Option<String>,
    /// Driver-specific settings (Snowflake warehouse and role).
    pub options: Option<BTreeMap<String, String>>,
    /// Reach `host:port` through an SSH tunnel (opened by the engine, the
    /// drivers only ever see the local end of it).
    pub ssh: Option<SshTunnel>,
}

/// How the SSH tunnel authenticates.
#[derive(Clone, PartialEq, Eq)]
pub enum SshAuth {
    Password(String),
    /// A private key (OpenSSH/PEM text) and its passphrase, if any.
    Key { private_key: String, passphrase: Option<String> },
}

/// Decrypted SSH tunnel settings of a connection.
#[derive(Clone, PartialEq, Eq)]
pub struct SshTunnel {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: SshAuth,
}

impl std::fmt::Debug for SshTunnel {
    /// Never prints a secret.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let auth = match self.auth {
            SshAuth::Password(_) => "password",
            SshAuth::Key { .. } => "key",
        };
        f.debug_struct("SshTunnel")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &self.user)
            .field("auth", &auth)
            .finish()
    }
}

impl PoolOptions {
    pub fn new(driver: DbDriver) -> Self {
        Self {
            driver,
            host: None,
            port: None,
            database: None,
            username: None,
            password: None,
            ssl: false,
            file_path: None,
            options: None,
            ssh: None,
        }
    }

    /// `opts.options?.[key]`.
    pub fn option(&self, key: &str) -> Option<&str> {
        self.options.as_ref()?.get(key).map(String::as_str)
    }
}

/// Server-side settings a driver needs when it creates a pool.
#[derive(Clone, Debug, Default)]
pub struct ConnectContext {
    /// `DATABASE_PATH`: dblumi's own catalog, never openable as a connection.
    pub database_path: String,
    /// `SQLITE_ALLOWED_DIR`.
    pub sqlite_allowed_dir: Option<String>,
}

/// Column of a result (`QueryColumn` of `@dblumi/shared`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QueryColumn {
    pub name: String,
    #[serde(rename = "dataType")]
    pub data_type: String,
}

impl QueryColumn {
    pub fn new(name: impl Into<String>, data_type: impl Into<String>) -> Self {
        Self { name: name.into(), data_type: data_type.into() }
    }
}

/// One result row, as the Node API serialises it: an object whose keys keep
/// their first position (a duplicate column name overwrites the value in place,
/// like a JS object). Values are already in their Node JSON form.
pub type Row = serde_json::Map<String, serde_json::Value>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExecutionResult {
    pub columns: Vec<QueryColumn>,
    pub rows: Vec<Row>,
    pub row_count: u64,
    pub duration_ms: u64,
    /// Total rows of the whole result, when the driver knows it for free (Snowflake, Redis).
    pub total: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SortDirection {
    Asc,
    Desc,
}

/// One key of the grid sort (`SortSpec` is a list of them).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SortKey {
    pub column: String,
    pub direction: SortDirection,
}

pub type SortSpec = Vec<SortKey>;

/// A statement: SQL text, or what a non-SQL driver parsed (a MongoDB command,
/// Redis arguments) in [`crate::Driver::prepare`]. The engine never looks into
/// `Native`: the driver that produced it downcasts it back.
#[derive(Clone)]
pub enum Statement {
    Sql(String),
    Native(std::sync::Arc<dyn std::any::Any + Send + Sync>),
}

impl Statement {
    /// SQL text, `""` for a native statement (`text(st)` in query-executor.ts).
    pub fn sql(&self) -> &str {
        match self {
            Statement::Sql(s) => s,
            Statement::Native(_) => "",
        }
    }

    /// The parsed command of a non-SQL driver.
    pub fn native<T: 'static>(&self) -> Option<&T> {
        match self {
            Statement::Native(v) => v.downcast_ref::<T>(),
            Statement::Sql(_) => None,
        }
    }
}

impl std::fmt::Debug for Statement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Statement::Sql(s) => f.debug_tuple("Sql").field(s).finish(),
            Statement::Native(_) => f.write_str("Native(..)"),
        }
    }
}

/// Options of one statement run from the editor (`RunOptions`).
#[derive(Clone, Debug, Default)]
pub struct RunOptions {
    /// Page size; `>= ALL_ROWS_SENTINEL` means "All" (see [`crate::executor::cap`]).
    pub limit: u32,
    pub offset: u64,
    /// The grid sort. SQL drivers receive SQL the engine already rewrote with
    /// [`crate::executor::apply_sort`] and must ignore this; MongoDB and Redis apply it.
    pub sort: SortSpec,
    /// Live target of the connection (`liveDatabaseOf`): the switch-database
    /// value, else the stored `database`. MongoDB runs against it (its own
    /// default applies when `None`/empty).
    pub target: Option<String>,
}

/// Options of a batch (`runBatch`): no offset, no sort.
#[derive(Clone, Debug, Default)]
pub struct BatchOptions {
    pub limit: u32,
    pub target: Option<String>,
}

/// `SchemaItem.columns[]`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SchemaColumn {
    pub name: String,
    #[serde(rename = "dataType")]
    pub data_type: String,
    pub nullable: bool,
    #[serde(rename = "primaryKey")]
    pub primary_key: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SchemaIndex {
    pub name: String,
    pub columns: Vec<String>,
    /// Raw driver value: a boolean, or 0/1 on MySQL (Node passes it through).
    pub unique: serde_json::Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaForeignKey {
    pub name: String,
    pub fields: Vec<String>,
    /// Raw driver values (strings, possibly null).
    pub referenced_database: serde_json::Value,
    pub referenced_table: String,
    pub referenced_fields: Vec<String>,
    pub on_delete: serde_json::Value,
    pub on_update: serde_json::Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SchemaItemType {
    Table,
    View,
    /// PostgreSQL materialized views (`materialized_view`).
    MaterializedView,
}

/// One table or view of the schema browser (`SchemaItem`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaItem {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: SchemaItemType,
    pub comment: String,
    pub columns: Vec<SchemaColumn>,
    pub indexes: Vec<SchemaIndex>,
    pub foreign_keys: Vec<SchemaForeignKey>,
    /// The schema of the item where the driver browses several (PostgreSQL,
    /// SQL Server, Snowflake); its `name` is then `schema.table` outside the
    /// default one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
}

/// `DbSchema`: `{ tables, functions }`. Function rows are objects with the keys
/// `name, kind, return_type, arguments, language` (raw driver values).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DbSchema {
    pub tables: Vec<SchemaItem>,
    pub functions: Vec<Row>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn driver_names_and_quoting() {
        assert_eq!(serde_json::to_string(&DbDriver::Postgresql).unwrap(), "\"postgresql\"");
        assert_eq!(DbDriver::parse("mssql"), Some(DbDriver::Mssql));
        assert_eq!(quote_ident(DbDriver::Mysql, "a`b"), "`a``b`");
        assert_eq!(quote_ident(DbDriver::Mssql, "a]b"), "[a]]b]");
        assert_eq!(quote_table(DbDriver::Trino, "s.t"), "\"s\".\"t\"");
        assert_eq!(quote_table(DbDriver::Postgresql, "s.t"), "\"s\".\"t\"");
        assert_eq!(quote_table(DbDriver::Postgresql, "s.t.u"), "\"s\".\"t.u\"");
        assert_eq!(quote_table(DbDriver::Postgresql, "t"), "\"t\"");
    }

    #[test]
    fn formats_bytes() {
        assert_eq!(format_bytes(2048.0), "2 KB");
        assert_eq!(format_bytes(5.0 * 1_048_576.0), "5.0 MB");
        assert_eq!(format_bytes(3.5 * 1_073_741_824.0), "3.5 GB");
    }
}
