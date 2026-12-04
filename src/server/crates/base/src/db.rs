//! The catalog: a SQLite file by default (`DATABASE_PATH`), PostgreSQL with
//! `DATABASE_URL`. Queries are written once, for SQLite, and translated for
//! PostgreSQL (`translate.rs`); rows read the same on both.
//!
//! SQLite keeps drizzle's bookkeeping (`__drizzle_migrations`) so a catalog
//! created by the former Node API (? 0.2.x) is picked up as is; PostgreSQL has
//! its own migrations (`src/server/migrations/postgres`).

mod pg;
mod tls;
mod translate;

use std::{
    path::Path,
    sync::{Arc, LazyLock, Mutex},
};

use regex::Regex;
use sha2::{Digest, Sha256};
pub use sqlite::Value;

use crate::{config::Config, ApiError};

pub type SqlResult<T> = Result<T, sqlite::Error>;

/// `params![a, b]`: positional parameters `?1, ?2?`.
#[macro_export]
macro_rules! params {
    ($($v:expr),* $(,)?) => { &[$($crate::db::Value::from($v)),*][..] };
}

pub struct Migration {
    pub tag: &'static str,
    pub when: i64,
    pub sql: &'static str,
}

include!(concat!(env!("OUT_DIR"), "/migrations.rs"));

/// A type a column can be read as, with SQLite's conversions.
pub trait Readable: sqlite::ReadableWithIndex {
    fn from_value(value: &Value) -> SqlResult<Self>;
}

impl Readable for Value {
    fn from_value(value: &Value) -> SqlResult<Self> {
        Ok(value.clone())
    }
}

/// `sqlite3_column_int64`: text is parsed, the rest is 0.
impl Readable for i64 {
    fn from_value(value: &Value) -> SqlResult<Self> {
        Ok(match value {
            Value::Integer(i) => *i,
            Value::Float(f) => *f as i64,
            Value::String(s) => leading_number(s) as i64,
            Value::Binary(b) => leading_number(&String::from_utf8_lossy(b)) as i64,
            Value::Null => 0,
        })
    }
}

impl Readable for f64 {
    fn from_value(value: &Value) -> SqlResult<Self> {
        Ok(match value {
            Value::Integer(i) => *i as f64,
            Value::Float(f) => *f,
            Value::String(s) => leading_number(s),
            Value::Binary(b) => leading_number(&String::from_utf8_lossy(b)),
            Value::Null => 0.0,
        })
    }
}

impl Readable for String {
    fn from_value(value: &Value) -> SqlResult<Self> {
        match value {
            Value::String(s) => Ok(s.clone()),
            Value::Integer(i) => Ok(i.to_string()),
            Value::Float(f) => Ok(f.to_string()),
            Value::Binary(b) => Ok(String::from_utf8_lossy(b).into_owned()),
            Value::Null => Err(sql_error("failed to read a text column".into())),
        }
    }
}

impl Readable for Vec<u8> {
    fn from_value(value: &Value) -> SqlResult<Self> {
        Ok(match value {
            Value::Binary(b) => b.clone(),
            Value::String(s) => s.clone().into_bytes(),
            Value::Integer(i) => i.to_string().into_bytes(),
            Value::Float(f) => f.to_string().into_bytes(),
            Value::Null => Vec::new(),
        })
    }
}

impl<T: Readable> Readable for Option<T> {
    fn from_value(value: &Value) -> SqlResult<Self> {
        match value {
            Value::Null => Ok(None),
            v => T::from_value(v).map(Some),
        }
    }
}

/// The number text starts with, as SQLite reads it (`'12abc'` ? 12).
fn leading_number(s: &str) -> f64 {
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\s*[+-]?(\d+(\.\d*)?|\.\d+)([eE][+-]?\d+)?").unwrap());
    RE.find(s).and_then(|m| m.as_str().trim().parse().ok()).unwrap_or(0.0)
}

/// A column index (only positions: the queries name their columns in order).
pub trait ColumnIndex {
    fn position(self) -> usize;
}

impl ColumnIndex for usize {
    fn position(self) -> usize {
        self
    }
}

enum RowInner<'a> {
    Sqlite(&'a sqlite::Statement<'a>),
    Pg(&'a [Value]),
}

/// The current row of a query.
pub struct Statement<'a>(RowInner<'a>);

impl Statement<'_> {
    pub fn read<T: Readable, I: ColumnIndex>(&self, index: I) -> SqlResult<T> {
        let index = index.position();
        match &self.0 {
            RowInner::Sqlite(s) => s.read::<T, usize>(index),
            RowInner::Pg(values) => match values.get(index) {
                Some(v) => T::from_value(v),
                None => Err(sql_error(format!("the index is out of range ({index})"))),
            },
        }
    }
}

enum Backend {
    Sqlite(sqlite::ConnectionThreadSafe),
    Pg(Box<pg::PgConn>),
}

/// A connection, with the few helpers the handlers need.
pub struct Conn(Backend);

impl Conn {
    pub fn is_postgres(&self) -> bool {
        matches!(self.0, Backend::Pg(_))
    }

    /// Statements without parameters, separated by `;`, sent as they are.
    pub fn batch(&self, sql: &str) -> SqlResult<()> {
        match &self.0 {
            Backend::Sqlite(c) => c.execute(sql),
            Backend::Pg(c) => c.batch(sql),
        }
    }

    /// Runs one statement; the number of rows it changed.
    pub fn execute(&self, sql: &str, params: &[Value]) -> SqlResult<usize> {
        match &self.0 {
            Backend::Sqlite(c) => {
                let mut s = c.prepare(sql)?;
                s.bind(params)?;
                while s.next()? == sqlite::State::Row {}
                Ok(c.change_count())
            }
            Backend::Pg(c) => c.execute(sql, params),
        }
    }

    /// The first row, read by `f`.
    pub fn query_opt<T>(
        &self,
        sql: &str,
        params: &[Value],
        f: impl FnOnce(&Statement) -> SqlResult<T>,
    ) -> SqlResult<Option<T>> {
        match &self.0 {
            Backend::Sqlite(c) => {
                let mut s = c.prepare(sql)?;
                s.bind(params)?;
                if s.next()? == sqlite::State::Row {
                    f(&Statement(RowInner::Sqlite(&s))).map(Some)
                } else {
                    Ok(None)
                }
            }
            Backend::Pg(c) => match c.query(sql, params)?.first() {
                Some(row) => f(&Statement(RowInner::Pg(row))).map(Some),
                None => Ok(None),
            },
        }
    }

    pub fn query_all<T>(
        &self,
        sql: &str,
        params: &[Value],
        mut f: impl FnMut(&Statement) -> SqlResult<T>,
    ) -> SqlResult<Vec<T>> {
        match &self.0 {
            Backend::Sqlite(c) => {
                let mut s = c.prepare(sql)?;
                s.bind(params)?;
                let mut rows = Vec::new();
                while s.next()? == sqlite::State::Row {
                    rows.push(f(&Statement(RowInner::Sqlite(&s)))?);
                }
                Ok(rows)
            }
            Backend::Pg(c) => c.query(sql, params)?.iter().map(|row| f(&Statement(RowInner::Pg(row)))).collect(),
        }
    }

    /// `f` in a transaction: committed on `Ok`, rolled back on `Err`.
    pub fn transaction<T>(&self, f: impl FnOnce(&Conn) -> SqlResult<T>) -> SqlResult<T> {
        self.batch("BEGIN")?;
        match f(self) {
            Ok(v) => {
                self.batch("COMMIT")?;
                Ok(v)
            }
            Err(e) => {
                let _ = self.batch("ROLLBACK");
                Err(e)
            }
        }
    }
}

#[derive(Clone)]
pub struct Db {
    conn: Arc<Mutex<Conn>>,
}

impl Db {
    /// The catalog of `config`: PostgreSQL when `DATABASE_URL` is set, the
    /// SQLite file `DATABASE_PATH` otherwise.
    pub fn connect(config: &Config) -> SqlResult<Self> {
        match &config.database_url {
            Some(url) => Self::open_postgres(url, None),
            None => Self::open(&config.database_path),
        }
    }

    pub fn open(path: &str) -> SqlResult<Self> {
        let absolute = std::path::absolute(path).unwrap_or_else(|_| Path::new(path).to_path_buf());
        if let Some(dir) = absolute.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let conn = sqlite::Connection::open_thread_safe(&absolute)?;
        log::info!("SQLite database opened: {}", absolute.display());
        Self::configure(conn)
    }

    pub fn open_in_memory() -> SqlResult<Self> {
        Self::configure(sqlite::Connection::open_thread_safe(":memory:")?)
    }

    /// PostgreSQL at `url`, in `schema` if given (tests).
    pub fn open_postgres(url: &str, schema: Option<&str>) -> SqlResult<Self> {
        let target = pg::Target::parse(url, schema)?;
        let description = target.describe();
        // Connecting blocks on the catalog runtime: off any async task.
        let conn = std::thread::scope(|s| s.spawn(|| pg::PgConn::connect(target)).join())
            .map_err(|_| sql_error("PostgreSQL connection panicked".into()))??;
        log::info!("PostgreSQL database opened: {description}");
        Ok(Self { conn: Arc::new(Mutex::new(Conn(Backend::Pg(Box::new(conn))))) })
    }

    /// A fresh, migrated catalog for a test: in memory, or in a schema of its
    /// own on `DBLUMI_TEST_DATABASE_URL` when that is set.
    pub fn open_test() -> Self {
        let db = match std::env::var("DBLUMI_TEST_DATABASE_URL").ok().filter(|u| !u.is_empty()) {
            Some(url) => {
                let schema = format!("t_{}", uuid::Uuid::new_v4().simple());
                let admin = Self::open_postgres(&url, None).expect("test PostgreSQL");
                admin.run_blocking(|c| c.batch(&format!("CREATE SCHEMA \"{schema}\""))).expect("test schema");
                Self::open_postgres(&url, Some(&schema)).expect("test PostgreSQL")
            }
            None => Self::open_in_memory().expect("in-memory SQLite"),
        };
        db.migrate().expect("migrations");
        db
    }

    pub fn is_postgres(&self) -> bool {
        self.conn.lock().unwrap_or_else(|p| p.into_inner()).is_postgres()
    }

    fn configure(mut conn: sqlite::ConnectionThreadSafe) -> SqlResult<Self> {
        // libsql turns foreign keys on (cascades rely on it); the busy timeout
        // lets another process write to the same file.
        conn.execute("PRAGMA foreign_keys = ON")?;
        conn.set_busy_timeout(5000)?;
        Ok(Self { conn: Arc::new(Mutex::new(Conn(Backend::Sqlite(conn)))) })
    }

    fn lock(&self) -> SqlResult<std::sync::MutexGuard<'_, Conn>> {
        let mut guard = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        if let Backend::Pg(c) = &mut guard.0 {
            c.ensure_open()?;
        }
        Ok(guard)
    }

    /// Runs `f` on the connection, off the async workers.
    pub async fn call<F, R>(&self, f: F) -> Result<R, ApiError>
    where
        F: FnOnce(&Conn) -> SqlResult<R> + Send + 'static,
        R: Send + 'static,
    {
        let db = self.clone();
        tokio::task::spawn_blocking(move || f(&*db.lock()?))
            .await
            .map_err(ApiError::internal)?
            .map_err(ApiError::from)
    }

    /// Runs `f` on the connection from synchronous code, async context or not.
    pub fn run_blocking<R: Send>(&self, f: impl FnOnce(&Conn) -> SqlResult<R> + Send) -> SqlResult<R> {
        std::thread::scope(|s| s.spawn(|| f(&*self.lock()?)).join())
            .unwrap_or_else(|p| std::panic::resume_unwind(p))
    }

    pub fn migrate(&self) -> SqlResult<usize> {
        self.run_blocking(|conn| match conn.0 {
            Backend::Sqlite(_) => migrate(conn),
            Backend::Pg(_) => migrate_postgres(conn),
        })
    }
}

/// The PostgreSQL migrations, in order; each runs once, in one transaction
/// holding a lock so that two servers starting together don't both run it.
fn migrate_postgres(conn: &Conn) -> SqlResult<usize> {
    conn.batch(r#"CREATE TABLE IF NOT EXISTS "__dblumi_migrations" ("tag" text PRIMARY KEY, "applied_at" text NOT NULL)"#)?;
    conn.transaction(|tx| {
        tx.query_opt("SELECT pg_advisory_xact_lock(7311357204)", &[], |_| Ok(()))?;
        let done: Vec<String> = tx.query_all(r#"SELECT "tag" FROM "__dblumi_migrations""#, &[], |s| s.read(0))?;
        let mut applied = 0;
        for m in PG_MIGRATIONS {
            if done.iter().any(|t| t == m.tag) {
                continue;
            }
            tx.batch(m.sql)?;
            tx.execute(
                r#"INSERT INTO "__dblumi_migrations" ("tag", "applied_at") VALUES (?, ?)"#,
                params![m.tag, crate::time::utc_string(chrono::Utc::now())],
            )?;
            log::debug!("migration applied: {}", m.tag);
            applied += 1;
        }
        Ok(applied)
    })
}

/// The catalog tables, parents first.
const TABLES: &[&str] = &[
    "users",
    "user_attributes",
    "groups",
    "user_groups",
    "admin_rights",
    "connections",
    "data_permissions",
    "column_permissions",
    "row_policies",
    "connection_users",
    "connection_folders",
    "connection_folder_items",
    "shared_connection_folders",
    "shared_connection_folder_items",
    "saved_queries",
    "query_groups",
    "query_users",
    "saved_query_versions",
    "collab_messages",
    "password_reset_tokens",
    "revoked_tokens",
    "query_history",
    "copilot_conversations",
    "copilot_messages",
    "scheduled_tasks",
    "task_runs",
    "table_looks",
    "api_collections",
    "api_folders",
    "api_requests",
    "api_environments",
    "api_history",
    "api_tokens",
    "api_datasets",
    "api_personal_vars",
];

impl Db {
    /// Copies the SQLite catalog `source` into this PostgreSQL one, which must
    /// be empty; the rows copied, per table. One transaction: all or nothing.
    pub fn import_sqlite(&self, source: &Db) -> SqlResult<Vec<(&'static str, usize)>> {
        source.migrate()?;
        self.migrate()?;
        self.run_blocking(|target| {
            let src = source.lock()?;
            if src.is_postgres() || !target.is_postgres() {
                return Err(sql_error("import-sqlite copies a SQLite catalog into PostgreSQL".into()));
            }
            let existing = target.query_opt(r#"SELECT count(*) FROM "users""#, &[], |s| s.read::<i64, _>(0))?;
            if existing.unwrap_or(0) > 0 {
                return Err(sql_error("the PostgreSQL catalog is not empty".into()));
            }
            target.transaction(|tx| {
                // The system groups seeded by the migrations come back with the source's.
                for table in TABLES.iter().rev() {
                    tx.execute(&format!(r#"DELETE FROM "{table}""#), &[])?;
                }
                let mut copied = Vec::new();
                for table in TABLES {
                    let columns: Vec<String> =
                        src.query_all(&format!(r#"PRAGMA table_info("{table}")"#), &[], |s| s.read(1))?;
                    let list = columns.iter().map(|c| format!("\"{c}\"")).collect::<Vec<_>>().join(", ");
                    let rows: Vec<Vec<Value>> =
                        src.query_all(&format!(r#"SELECT {list} FROM "{table}""#), &[], |s| {
                            (0..columns.len()).map(|i| s.read::<Value, _>(i)).collect()
                        })?;
                    let insert = format!(
                        r#"INSERT INTO "{table}" ({list}) VALUES ({})"#,
                        vec!["?"; columns.len()].join(", ")
                    );
                    for row in &rows {
                        tx.execute(&insert, row)?;
                    }
                    copied.push((*table, rows.len()));
                }
                Ok(copied)
            })
        })
    }
}

/// drizzle's libsql migrator: every migration newer than the last recorded
/// `created_at` runs, statements split on `--> statement-breakpoint`, in one
/// transaction.
pub fn migrate(conn: &Conn) -> SqlResult<usize> {
    migrate_up_to(conn, MIGRATIONS)
}

fn migrate_up_to(conn: &Conn, migrations: &[Migration]) -> SqlResult<usize> {
    conn.batch(
        "CREATE TABLE IF NOT EXISTS \"__drizzle_migrations\" (\n\t\t\tid SERIAL PRIMARY KEY,\n\t\t\thash text NOT NULL,\n\t\t\tcreated_at numeric\n\t\t)",
    )?;
    let last: Option<f64> = conn
        .query_opt(
            "SELECT created_at FROM \"__drizzle_migrations\" ORDER BY created_at DESC LIMIT 1",
            &[],
            |s| s.read::<Option<f64>, _>(0),
        )?
        .flatten();
    conn.transaction(|tx| {
        let mut applied = 0;
        for m in migrations {
            if last.is_some_and(|last| last >= m.when as f64) {
                continue;
            }
            for statement in m.sql.split("--> statement-breakpoint") {
                if statement.trim().is_empty() {
                    continue;
                }
                match alter_column(statement) {
                    Some((table, column, definition)) => rewrite_column(tx, &table, &column, &definition)?,
                    None => tx.batch(statement)?,
                }
            }
            let hash = hex::encode(Sha256::digest(m.sql.as_bytes()));
            tx.execute(
                "INSERT INTO \"__drizzle_migrations\" (\"hash\", \"created_at\") VALUES (?, ?)",
                params![hash, m.when],
            )?;
            log::debug!("migration applied: {}", m.tag);
            applied += 1;
        }
        Ok(applied)
    })
}

/// `ALTER TABLE t ALTER COLUMN "c" TO "c" def` is a libsql extension that
/// SQLite lacks: returns (table, column, new definition) when `statement` is one.
fn alter_column(statement: &str) -> Option<(String, String, String)> {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)^\s*ALTER TABLE\s+[`"](\w+)[`"]\s+ALTER COLUMN\s+"(\w+)"\s+TO\s+("\w+"\s+.*?)\s*;?\s*$"#).unwrap()
    });
    let c = RE.captures(statement)?;
    Some((c[1].to_string(), c[2].to_string(), c[3].to_string()))
}

/// Does what libsql does for `ALTER COLUMN`: swaps the column definition in
/// the stored `CREATE TABLE`. The migrations only drop `NOT NULL`, which
/// SQLite allows editing in place.
fn rewrite_column(conn: &Conn, table: &str, column: &str, definition: &str) -> SqlResult<()> {
    let sql = conn
        .query_opt("SELECT sql FROM sqlite_master WHERE type = 'table' AND name = ?", params![table], |s| {
            s.read::<String, _>(0)
        })?
        .ok_or_else(|| sql_error(format!("no such table: {table}")))?;
    let re = Regex::new(&format!(r#"[`"]{column}[`"][^,\n]*"#)).unwrap();
    if !re.is_match(&sql) {
        return Err(sql_error(format!("no such column: {table}.{column}")));
    }
    let rewritten = re.replacen(&sql, 1, regex::NoExpand(definition)).into_owned();
    let version = conn.query_opt("PRAGMA schema_version", &[], |s| s.read::<i64, _>(0))?.unwrap_or(0);
    conn.batch("PRAGMA writable_schema = ON")?;
    let updated = conn.execute(
        "UPDATE sqlite_master SET sql = ? WHERE type = 'table' AND name = ?",
        params![rewritten, table],
    );
    conn.batch(&format!("PRAGMA schema_version = {}; PRAGMA writable_schema = OFF", version + 1))?;
    updated.map(|_| ())
}

pub(crate) fn sql_error(message: String) -> sqlite::Error {
    sqlite::Error { code: None, message: Some(message) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_altered_columns_nullable_like_libsql() {
        let db = Db::open_in_memory().unwrap();
        db.migrate().unwrap();
        let conn = db.conn.lock().unwrap();
        let sql = conn
            .query_opt("SELECT sql FROM sqlite_master WHERE name = 'connections'", &[], |s| s.read::<String, _>(0))
            .unwrap()
            .unwrap();
        assert!(sql.contains("\"host\" text,"), "{sql}");
        assert!(sql.contains("\"password_encrypted\" blob,"), "{sql}");
        conn.execute(
            "INSERT INTO users (id, email, name, role) VALUES ('u', 'a@b.c', 'A', 'admin')",
            &[],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO connections (id, name, driver, created_by) VALUES ('c', 'C', 'sqlite', 'u')",
            &[],
        )
        .unwrap();
    }

    #[test]
    fn imports_a_sqlite_catalog_into_postgres() {
        if std::env::var("DBLUMI_TEST_DATABASE_URL").map_or(true, |u| u.is_empty()) {
            return;
        }
        let source = Db::open_in_memory().unwrap();
        source.migrate().unwrap();
        source
            .run_blocking(|c| {
                c.batch(
                    "INSERT INTO users (id, email, name, role) VALUES ('u', 'a@b.c', 'A', 'admin');
                     INSERT INTO connections (id, name, driver, port, password_encrypted, created_by)
                       VALUES ('c', 'C', 'postgresql', 5432, x'00ff10', 'u');
                     INSERT INTO saved_queries (id, name, sql, created_by, sort_order) VALUES ('q', 'Q', 'select 1', 'u', NULL);",
                )
            })
            .unwrap();
        let target = Db::open_test();
        let copied = target.import_sqlite(&source).unwrap();
        assert!(copied.contains(&("connections", 1)) && copied.contains(&("saved_queries", 1)));
        let (port, password, created_at) = target
            .run_blocking(|c| {
                c.query_opt("SELECT port, password_encrypted, created_at FROM connections", &[], |s| {
                    Ok((s.read::<i64, _>(0)?, s.read::<Vec<u8>, _>(1)?, s.read::<String, _>(2)?))
                })
            })
            .unwrap()
            .unwrap();
        assert_eq!((port, password), (5432, vec![0x00, 0xff, 0x10]));
        assert_eq!(created_at.len(), "2026-01-01 00:00:00".len());
        assert!(target.import_sqlite(&source).is_err(), "not empty anymore");
    }

    #[test]
    fn former_roles_become_groups_and_grants() {
        let db = Db::open_in_memory().unwrap();
        let before = MIGRATIONS.iter().position(|m| m.tag.starts_with("0021")).unwrap();
        let conn = db.conn.lock().unwrap();
        migrate_up_to(&conn, &MIGRATIONS[..before]).unwrap();
        conn.batch(
            "INSERT INTO users (id, email, name, role) VALUES ('a', 'a@x', 'A', 'admin'), ('e', 'e@x', 'E', 'editor'), ('v', 'v@x', 'V', 'viewer');
             INSERT INTO groups (id, name, created_at, updated_at) VALUES ('g', 'Team', '', ''), ('t', 'Tous', '', '');
             INSERT INTO connections (id, name, driver, created_by) VALUES ('c', 'C', 'sqlite', 'e');
             INSERT INTO connection_groups (connection_id, group_id) VALUES ('c', 'g');",
        )
        .unwrap();
        migrate(&conn).unwrap();
        let rows = |sql: &str| conn.query_all(sql, &[], |s| s.read::<String, _>(0)).unwrap();
        assert_eq!(rows("SELECT user_id || ':' || group_id FROM user_groups ORDER BY 1"), ["a:grp-admin", "e:grp-editors"]);
        assert_eq!(
            rows("SELECT group_id || ':' || right_name FROM admin_rights ORDER BY 1"),
            ["grp-all:create_connections", "grp-editors:generate_data"]
        );
        assert_eq!(
            rows("SELECT group_id || ':' || connection_id || ':' || database_name || table_name || ':' || access FROM data_permissions"),
            ["g:c::ddl"]
        );
        assert_eq!(rows("SELECT name FROM groups WHERE id = 't'"), ["Tous (2)"]);
        assert_eq!(rows("SELECT kind FROM groups ORDER BY id"), ["custom", "admin", "all", "custom", "custom"]);
    }

    #[test]
    fn applies_every_migration_once() {
        let db = Db::open_in_memory().unwrap();
        assert_eq!(db.migrate().unwrap(), MIGRATIONS.len());
        assert_eq!(db.migrate().unwrap(), 0);
        let conn = db.conn.lock().unwrap();
        let tables = conn
            .query_opt(
                "SELECT count(*) FROM sqlite_master WHERE name IN ('users', 'connections', 'revoked_tokens')",
                &[],
                |s| s.read::<i64, _>(0),
            )
            .unwrap();
        assert_eq!(tables, Some(3));
    }
}
