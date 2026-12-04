//! Reads a [`Snapshot`] with each dialect's catalog (pg_catalog,
//! information_schema, sys.*, ALL_* views, sqlite_master + pragmas), on one
//! dedicated session with bound parameters.

use std::collections::HashMap;
use std::sync::LazyLock;

use dblumi_engine::dblumi_driver::value::{buffer_bytes, js_number_string};
use dblumi_engine::dblumi_driver::{DbDriver, DriverError, DriverResult, Row, Session};
use regex::Regex;
use serde_json::{json, Value};

use crate::model::{Check, Column, EnumType, ForeignKey, Generated, Index, PrimaryKey, Sequence, Snapshot, Table, View};

// ── Row helpers ──────────────────────────────

fn field<'a>(row: &'a Row, key: &str) -> Option<&'a Value> {
    row.get(key).or_else(|| row.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v))
}

/// Text of a cell, `None` for NULL. Binary text (MySQL 8 catalog columns) is decoded.
pub(crate) fn text(row: &Row, key: &str) -> Option<String> {
    match field(row, key)? {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.as_f64().map(js_number_string).unwrap_or_else(|| n.to_string())),
        Value::Bool(b) => Some(b.to_string()),
        other => match buffer_bytes(other) {
            Some(bytes) => Some(String::from_utf8_lossy(&bytes).into_owned()),
            None => Some(other.to_string()),
        },
    }
}

fn string(row: &Row, key: &str) -> String {
    text(row, key).unwrap_or_default()
}

fn truthy(row: &Row, key: &str) -> bool {
    match field(row, key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => matches!(s.to_ascii_lowercase().as_str(), "yes" | "y" | "t" | "true" | "1"),
        _ => false,
    }
}

fn number(row: &Row, key: &str) -> Option<i64> {
    match field(row, key)? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// Tables in catalog order with a name → position index.
#[derive(Default)]
struct Tables {
    list: Vec<Table>,
    index: HashMap<String, usize>,
}

impl Tables {
    fn entry(&mut self, name: &str) -> &mut Table {
        let i = match self.index.get(name) {
            Some(i) => *i,
            None => {
                self.list.push(Table { name: name.to_string(), ..Default::default() });
                self.index.insert(name.to_string(), self.list.len() - 1);
                self.list.len() - 1
            }
        };
        &mut self.list[i]
    }

    fn get(&mut self, name: &str) -> Option<&mut Table> {
        let i = *self.index.get(name)?;
        self.list.get_mut(i)
    }
}

fn index_entry<'a>(table: &'a mut Table, name: &str, make: impl FnOnce() -> Index) -> &'a mut Index {
    let i = match table.indexes.iter().position(|x| x.name == name) {
        Some(i) => i,
        None => {
            table.indexes.push(make());
            table.indexes.len() - 1
        }
    };
    &mut table.indexes[i]
}

/// Best-effort catalog query: the rows, or none when the server lacks the view.
async fn optional(s: &mut dyn Session, what: &str, sql: &str, p: &[Value]) -> Vec<Row> {
    match s.query(sql, p).await {
        Ok(out) => out.rows,
        Err(e) => {
            log::debug!("{what} not read: {e}");
            vec![]
        }
    }
}

fn column_mut<'a>(tables: &'a mut Tables, table: &str, column: &str) -> Option<&'a mut Column> {
    tables.get(table)?.columns.iter_mut().find(|c| c.name == column)
}

/// The condition of a `CHECK (...)` definition.
pub(crate) fn check_expr(def: &str) -> String {
    let mut d = def.trim();
    if d.len() >= 5 && d[..5].eq_ignore_ascii_case("CHECK") {
        d = d[5..].trim();
    }
    for suffix in [" NOT VALID", " NO INHERIT"] {
        if d.len() >= suffix.len() && d[d.len() - suffix.len()..].eq_ignore_ascii_case(suffix) {
            d = d[..d.len() - suffix.len()].trim_end();
        }
    }
    crate::diff::strip_parens(d).to_string()
}

fn non_empty_text(row: &Row, key: &str) -> Option<String> {
    text(row, key).filter(|t| !t.trim().is_empty())
}

fn fk_entry<'a>(table: &'a mut Table, name: &str, make: impl FnOnce() -> ForeignKey) -> &'a mut ForeignKey {
    let i = match table.foreign_keys.iter().position(|x| x.name == name) {
        Some(i) => i,
        None => {
            table.foreign_keys.push(make());
            table.foreign_keys.len() - 1
        }
    };
    &mut table.foreign_keys[i]
}

/// `NO ACTION` (the default) becomes `None`; others are upper-cased with spaces.
pub(crate) fn fk_action(raw: Option<String>) -> Option<String> {
    let a = raw?.trim().replace('_', " ").to_uppercase();
    match a.as_str() {
        "" | "NO ACTION" | "A" => None,
        "R" => Some("RESTRICT".into()),
        "C" => Some("CASCADE".into()),
        "N" => Some("SET NULL".into()),
        "D" => Some("SET DEFAULT".into()),
        _ => Some(a),
    }
}

/// The schema a side reads when the request names none.
pub async fn default_schema(session: &mut dyn Session, driver: DbDriver, database: Option<&str>) -> DriverResult<String> {
    let sql = match driver {
        DbDriver::Postgresql => return Ok("public".into()),
        DbDriver::Sqlite => return Ok("main".into()),
        DbDriver::Mysql => {
            if let Some(db) = database.filter(|d| !d.is_empty()) {
                return Ok(db.to_string());
            }
            "SELECT DATABASE() AS s"
        }
        DbDriver::Mssql => "SELECT SCHEMA_NAME() AS s",
        DbDriver::Oracle => {
            if let Some(db) = database.filter(|d| !d.is_empty()) {
                return Ok(db.to_string());
            }
            "SELECT SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA') AS \"s\" FROM DUAL"
        }
        other => return Err(DriverError::unsupported("Comparaison", other)),
    };
    let out = session.query(sql, &[]).await?;
    out.rows.first().and_then(|r| text(r, "s")).ok_or_else(|| DriverError::new("No current schema"))
}

/// Reads one schema. `schema` is the PostgreSQL / SQL Server schema, the
/// MySQL database, the Oracle owner; ignored for SQLite.
pub async fn snapshot(session: &mut dyn Session, driver: DbDriver, schema: &str) -> DriverResult<Snapshot> {
    let mut snap = match driver {
        DbDriver::Postgresql => postgres(session, schema).await?,
        DbDriver::Mysql => mysql(session, schema).await?,
        DbDriver::Mssql => mssql(session, schema).await?,
        DbDriver::Oracle => oracle(session, schema).await?,
        DbDriver::Sqlite => sqlite(session).await?,
        other => return Err(DriverError::unsupported("Comparaison", other)),
    };
    snap.schema = schema.to_string();
    Ok(snap)
}

// ── PostgreSQL ───────────────────────────────

const PG_COLUMNS: &str = "SELECT c.relname AS table_name, a.attname AS column_name,
  format_type(a.atttypid, a.atttypmod) AS data_type, NOT a.attnotnull AS is_nullable,
  pg_get_expr(d.adbin, d.adrelid) AS column_default, a.attidentity::text AS identity,
  a.attgenerated::text AS generated, col_description(c.oid, a.attnum) AS comment,
  pg_get_serial_sequence(quote_ident(n.nspname) || '.' || quote_ident(c.relname), a.attname) AS serial_seq
FROM pg_attribute a
JOIN pg_class c ON c.oid = a.attrelid
JOIN pg_namespace n ON n.oid = c.relnamespace
LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum
WHERE n.nspname = $1 AND c.relkind IN ('r', 'p') AND NOT c.relispartition AND a.attnum > 0 AND NOT a.attisdropped
ORDER BY c.relname, a.attnum";

const PG_KEYS: &str = "SELECT c.relname AS table_name, con.conname AS constraint_name, con.contype::text AS constraint_type,
  a.attname AS column_name
FROM pg_constraint con
JOIN pg_class c ON c.oid = con.conrelid
JOIN pg_namespace n ON n.oid = c.relnamespace
CROSS JOIN LATERAL unnest(con.conkey) WITH ORDINALITY AS k(attnum, ord)
JOIN pg_attribute a ON a.attrelid = con.conrelid AND a.attnum = k.attnum
WHERE n.nspname = $1 AND con.contype IN ('p', 'u')
ORDER BY c.relname, con.conname, k.ord";

const PG_FOREIGN_KEYS: &str = "SELECT c.relname AS table_name, con.conname AS constraint_name, a.attname AS column_name,
  rn.nspname AS ref_schema, rc.relname AS ref_table, ra.attname AS ref_column,
  con.confdeltype::text AS on_delete, con.confupdtype::text AS on_update
FROM pg_constraint con
JOIN pg_class c ON c.oid = con.conrelid
JOIN pg_namespace n ON n.oid = c.relnamespace
JOIN pg_class rc ON rc.oid = con.confrelid
JOIN pg_namespace rn ON rn.oid = rc.relnamespace
CROSS JOIN LATERAL unnest(con.conkey, con.confkey) WITH ORDINALITY AS k(attnum, refnum, ord)
JOIN pg_attribute a ON a.attrelid = con.conrelid AND a.attnum = k.attnum
JOIN pg_attribute ra ON ra.attrelid = con.confrelid AND ra.attnum = k.refnum
WHERE n.nspname = $1 AND con.contype = 'f'
ORDER BY c.relname, con.conname, k.ord";

const PG_INDEXES: &str = "SELECT t.relname AS table_name, i.relname AS index_name, ix.indisunique AS is_unique,
  am.amname AS method, pg_get_expr(ix.indpred, ix.indrelid) AS predicate,
  pg_get_indexdef(ix.indexrelid, k.ord::int, true) AS column_expr
FROM pg_index ix
JOIN pg_class t ON t.oid = ix.indrelid
JOIN pg_class i ON i.oid = ix.indexrelid
JOIN pg_namespace n ON n.oid = t.relnamespace
JOIN pg_am am ON am.oid = i.relam
CROSS JOIN LATERAL unnest(ix.indkey::int2[]) WITH ORDINALITY AS k(attnum, ord)
WHERE n.nspname = $1 AND t.relkind IN ('r', 'p') AND NOT t.relispartition
  AND NOT EXISTS (SELECT 1 FROM pg_constraint con WHERE con.conindid = ix.indexrelid AND con.contype IN ('p', 'u', 'x'))
ORDER BY t.relname, i.relname, k.ord";

const PG_VIEWS: &str = "SELECT c.relname AS view_name, c.relkind::text AS kind, pg_get_viewdef(c.oid, true) AS definition
FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
WHERE n.nspname = $1 AND c.relkind IN ('v', 'm')
ORDER BY c.relname";

const PG_TABLE_COMMENTS: &str = "SELECT c.relname AS table_name, obj_description(c.oid, 'pg_class') AS comment
FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
WHERE n.nspname = $1 AND c.relkind IN ('r', 'p') AND obj_description(c.oid, 'pg_class') IS NOT NULL";

const PG_CHECKS: &str = "SELECT c.relname AS table_name, con.conname AS name, pg_get_constraintdef(con.oid, true) AS definition
FROM pg_constraint con
JOIN pg_class c ON c.oid = con.conrelid
JOIN pg_namespace n ON n.oid = c.relnamespace
WHERE n.nspname = $1 AND con.contype = 'c' AND c.relkind IN ('r', 'p')
ORDER BY c.relname, con.conname";

const PG_ENUMS: &str = "SELECT t.typname AS name, e.enumlabel AS label
FROM pg_type t
JOIN pg_enum e ON e.enumtypid = t.oid
JOIN pg_namespace n ON n.oid = t.typnamespace
WHERE n.nspname = $1
ORDER BY t.typname, e.enumsortorder";

// Sequences owned by a column (serial, identity) come with their column.
const PG_SEQUENCES: &str = "SELECT s.sequencename AS name, s.data_type::text AS data_type, s.start_value::text AS start_value,
  s.increment_by::text AS increment_by, s.min_value::text AS min_value, s.max_value::text AS max_value, s.cycle AS cycle
FROM pg_sequences s
WHERE s.schemaname = $1 AND NOT EXISTS (
  SELECT 1 FROM pg_class c
  JOIN pg_namespace n ON n.oid = c.relnamespace
  JOIN pg_depend d ON d.classid = 'pg_class'::regclass AND d.objid = c.oid AND d.deptype IN ('a', 'i')
  WHERE n.nspname = s.schemaname AND c.relname = s.sequencename)
ORDER BY s.sequencename";

static NEXTVAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^nextval\(").unwrap());

async fn postgres(s: &mut dyn Session, schema: &str) -> DriverResult<Snapshot> {
    let p = [json!(schema)];
    let mut tables = Tables::default();
    let columns = match s.query(PG_COLUMNS, &p).await {
        Ok(out) => out.rows,
        // PostgreSQL < 12: no generated columns.
        Err(_) => s.query(&PG_COLUMNS.replace("a.attgenerated::text", "''::text"), &p).await?.rows,
    };
    for r in columns {
        let table = tables.entry(&string(&r, "table_name"));
        let mut default = text(&r, "column_default");
        let identity = string(&r, "identity");
        let owned_sequence = text(&r, "serial_seq").is_some();
        let auto = match identity.as_str() {
            "a" => Some("always".to_string()),
            "d" => Some("identity".to_string()),
            _ if owned_sequence && default.as_deref().is_some_and(|d| NEXTVAL.is_match(d)) => Some("serial".to_string()),
            _ => None,
        };
        if auto.is_some() {
            default = None;
        }
        let generated = match string(&r, "generated").as_str() {
            "s" => default.take().map(|e| Generated { expression: e, stored: true }),
            "v" => default.take().map(|e| Generated { expression: e, stored: false }),
            _ => None,
        };
        table.columns.push(Column {
            name: string(&r, "column_name"),
            data_type: string(&r, "data_type"),
            nullable: truthy(&r, "is_nullable"),
            default,
            auto_increment: auto,
            generated,
            comment: text(&r, "comment"),
            ..Default::default()
        });
    }
    for r in optional(s, "PostgreSQL table comments", PG_TABLE_COMMENTS, &p).await {
        if let Some(table) = tables.get(&string(&r, "table_name")) {
            table.comment = text(&r, "comment");
        }
    }
    for r in optional(s, "PostgreSQL checks", PG_CHECKS, &p).await {
        if let Some(table) = tables.get(&string(&r, "table_name")) {
            table.checks.push(Check { name: string(&r, "name"), expression: check_expr(&string(&r, "definition")) });
        }
    }
    let mut enums: Vec<EnumType> = Vec::new();
    for r in optional(s, "PostgreSQL enums", PG_ENUMS, &p).await {
        let name = string(&r, "name");
        if enums.last().is_none_or(|e| e.name != name) {
            enums.push(EnumType { name, values: vec![] });
        }
        if let Some(e) = enums.last_mut() {
            e.values.push(string(&r, "label"));
        }
    }
    let sequences = optional(s, "PostgreSQL sequences", PG_SEQUENCES, &p)
        .await
        .iter()
        .map(|r| Sequence {
            name: string(r, "name"),
            data_type: text(r, "data_type"),
            start: number(r, "start_value"),
            increment: number(r, "increment_by"),
            min_value: number(r, "min_value"),
            max_value: number(r, "max_value"),
            cycle: truthy(r, "cycle"),
        })
        .collect();
    for r in s.query(PG_KEYS, &p).await?.rows {
        let Some(table) = tables.get(&string(&r, "table_name")) else { continue };
        let name = string(&r, "constraint_name");
        let column = string(&r, "column_name");
        if string(&r, "constraint_type") == "p" {
            table.primary_key.get_or_insert_with(|| PrimaryKey { name: Some(name), columns: vec![] }).columns.push(column);
        } else {
            index_entry(table, &name, || Index { name: name.clone(), unique: true, constraint: true, ..Default::default() })
                .columns
                .push(column);
        }
    }
    for r in s.query(PG_INDEXES, &p).await?.rows {
        let Some(table) = tables.get(&string(&r, "table_name")) else { continue };
        let name = string(&r, "index_name");
        let idx = index_entry(table, &name, || Index {
            name: name.clone(),
            unique: truthy(&r, "is_unique"),
            raw: true,
            method: text(&r, "method").filter(|m| m != "btree"),
            predicate: text(&r, "predicate"),
            ..Default::default()
        });
        idx.columns.push(string(&r, "column_expr"));
    }
    for r in s.query(PG_FOREIGN_KEYS, &p).await?.rows {
        let Some(table) = tables.get(&string(&r, "table_name")) else { continue };
        let name = string(&r, "constraint_name");
        let fk = fk_entry(table, &name, || ForeignKey {
            name: name.clone(),
            ref_schema: text(&r, "ref_schema").filter(|rs| rs != schema),
            ref_table: string(&r, "ref_table"),
            on_delete: fk_action(text(&r, "on_delete")),
            on_update: fk_action(text(&r, "on_update")),
            ..Default::default()
        });
        fk.columns.push(string(&r, "column_name"));
        fk.ref_columns.push(string(&r, "ref_column"));
    }
    let views = s
        .query(PG_VIEWS, &p)
        .await?
        .rows
        .iter()
        .map(|r| View {
            name: string(r, "view_name"),
            definition: string(r, "definition"),
            materialized: string(r, "kind") == "m",
            full_statement: false,
        })
        .collect();
    Ok(Snapshot { schema: String::new(), tables: tables.list, views, enums, sequences })
}

// ── MySQL / MariaDB ──────────────────────────

const MY_COLUMNS: &str = "SELECT c.TABLE_NAME AS table_name, c.COLUMN_NAME AS column_name, c.COLUMN_TYPE AS data_type,
  c.IS_NULLABLE AS is_nullable, c.COLUMN_DEFAULT AS column_default, c.EXTRA AS extra, c.DATA_TYPE AS base_type,
  c.GENERATION_EXPRESSION AS generation_expression, c.COLUMN_COMMENT AS column_comment, c.COLLATION_NAME AS collation_name,
  t.TABLE_COLLATION AS table_collation, t.TABLE_COMMENT AS table_comment
FROM information_schema.COLUMNS c
JOIN information_schema.TABLES t ON t.TABLE_SCHEMA = c.TABLE_SCHEMA AND t.TABLE_NAME = c.TABLE_NAME
WHERE c.TABLE_SCHEMA = ? AND t.TABLE_TYPE = 'BASE TABLE'
ORDER BY c.TABLE_NAME, c.ORDINAL_POSITION";

const MY_INDEXES: &str = "SELECT TABLE_NAME AS table_name, INDEX_NAME AS index_name, NON_UNIQUE AS non_unique,
  COLUMN_NAME AS column_name, SUB_PART AS sub_part, INDEX_TYPE AS index_type
FROM information_schema.STATISTICS
WHERE TABLE_SCHEMA = ?
ORDER BY TABLE_NAME, INDEX_NAME, SEQ_IN_INDEX";

const MY_FOREIGN_KEYS: &str = "SELECT k.TABLE_NAME AS table_name, k.CONSTRAINT_NAME AS constraint_name, k.COLUMN_NAME AS column_name,
  k.REFERENCED_TABLE_SCHEMA AS ref_schema, k.REFERENCED_TABLE_NAME AS ref_table, k.REFERENCED_COLUMN_NAME AS ref_column,
  r.DELETE_RULE AS on_delete, r.UPDATE_RULE AS on_update
FROM information_schema.KEY_COLUMN_USAGE k
JOIN information_schema.REFERENTIAL_CONSTRAINTS r
  ON r.CONSTRAINT_SCHEMA = k.CONSTRAINT_SCHEMA AND r.CONSTRAINT_NAME = k.CONSTRAINT_NAME AND r.TABLE_NAME = k.TABLE_NAME
WHERE k.TABLE_SCHEMA = ? AND k.REFERENCED_TABLE_NAME IS NOT NULL
ORDER BY k.TABLE_NAME, k.CONSTRAINT_NAME, k.ORDINAL_POSITION";

const MY_CHECKS: &str = "SELECT tc.TABLE_NAME AS table_name, cc.CONSTRAINT_NAME AS name, cc.CHECK_CLAUSE AS expression
FROM information_schema.TABLE_CONSTRAINTS tc
JOIN information_schema.CHECK_CONSTRAINTS cc ON cc.CONSTRAINT_SCHEMA = tc.CONSTRAINT_SCHEMA AND cc.CONSTRAINT_NAME = tc.CONSTRAINT_NAME
WHERE tc.TABLE_SCHEMA = ? AND tc.CONSTRAINT_TYPE = 'CHECK'
ORDER BY tc.TABLE_NAME, cc.CONSTRAINT_NAME";

static MY_ON_UPDATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bon update ([a-z_]+(?:\(\d*\))?)").unwrap());

/// MySQL escapes the quotes of the expressions it shows (`\'a\'`).
pub(crate) fn mysql_unescape(expr: &str) -> String {
    expr.replace("\\'", "'")
}

/// What `EXTRA` says of a column: generated (`Some(stored)`), `ON UPDATE` expression.
pub(crate) fn mysql_extra(extra: &str) -> (Option<bool>, Option<String>) {
    let lower = extra.to_ascii_lowercase();
    let generated = if lower.contains("stored generated") || lower.contains("persistent generated") {
        Some(true)
    } else if lower.contains("virtual generated") {
        Some(false)
    } else {
        None
    };
    (generated, MY_ON_UPDATE.captures(extra).map(|c| c[1].to_string()))
}

const MY_VIEWS: &str = "SELECT TABLE_NAME AS view_name, VIEW_DEFINITION AS definition
FROM information_schema.VIEWS WHERE TABLE_SCHEMA = ? ORDER BY TABLE_NAME";

static MY_DEFAULT_EXPR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(current_timestamp|now|localtime|localtimestamp|curdate|current_date|current_time)\b").unwrap());
static NUMERIC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^-?\d+(\.\d+)?([eE][-+]?\d+)?$").unwrap());
static MY_BIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^b'[01]*'$").unwrap());

/// `COLUMN_DEFAULT` as SQL: MySQL gives literals unquoted (`abc`), MariaDB
/// quoted (`'abc'`) and `NULL` as text; expressions are flagged by `EXTRA`.
pub(crate) fn mysql_default(raw: Option<String>, extra: &str, base_type: &str) -> Option<String> {
    let raw = raw?;
    if raw.eq_ignore_ascii_case("NULL") {
        return None;
    }
    if raw.starts_with('\'') || MY_BIT.is_match(&raw) {
        return Some(raw);
    }
    if extra.to_ascii_uppercase().contains("DEFAULT_GENERATED") {
        return Some(if MY_DEFAULT_EXPR.is_match(&raw) { raw } else { format!("({raw})") });
    }
    if MY_DEFAULT_EXPR.is_match(&raw) {
        return Some(raw);
    }
    let numeric_type = matches!(
        base_type.to_ascii_lowercase().as_str(),
        "tinyint" | "smallint" | "mediumint" | "int" | "integer" | "bigint" | "decimal" | "numeric" | "float" | "double" | "real"
    );
    if numeric_type && NUMERIC.is_match(&raw) {
        return Some(raw);
    }
    Some(format!("'{}'", raw.replace('\\', "\\\\").replace('\'', "''")))
}

async fn mysql(s: &mut dyn Session, schema: &str) -> DriverResult<Snapshot> {
    let p = [json!(schema)];
    let mut tables = Tables::default();
    let columns = match s.query(MY_COLUMNS, &p).await {
        Ok(out) => out.rows,
        // Old servers without generated columns.
        Err(_) => s.query(&MY_COLUMNS.replace("c.GENERATION_EXPRESSION", "NULL"), &p).await?.rows,
    };
    for r in columns {
        let table = tables.entry(&string(&r, "table_name"));
        if table.columns.is_empty() {
            table.comment = non_empty_text(&r, "table_comment");
        }
        let extra = string(&r, "extra");
        let auto = extra.to_ascii_lowercase().contains("auto_increment").then(|| "auto_increment".to_string());
        let (stored, on_update) = mysql_extra(&extra);
        let generated = stored.and_then(|stored| {
            non_empty_text(&r, "generation_expression").map(|e| Generated { expression: mysql_unescape(&e), stored })
        });
        let collation = text(&r, "collation_name").filter(|c| Some(c) != text(&r, "table_collation").as_ref());
        table.columns.push(Column {
            name: string(&r, "column_name"),
            data_type: string(&r, "data_type"),
            nullable: truthy(&r, "is_nullable"),
            default: if generated.is_some() { None } else { mysql_default(text(&r, "column_default"), &extra, &string(&r, "base_type")) },
            auto_increment: auto,
            generated,
            comment: non_empty_text(&r, "column_comment"),
            on_update,
            collation,
            ..Default::default()
        });
    }
    for r in optional(s, "MySQL checks", MY_CHECKS, &p).await {
        if let Some(table) = tables.get(&string(&r, "table_name")) {
            let name = string(&r, "name");
            if !table.checks.iter().any(|c| c.name == name) {
                table.checks.push(Check { name, expression: mysql_unescape(&string(&r, "expression")) });
            }
        }
    }
    for r in s.query(MY_INDEXES, &p).await?.rows {
        let Some(table) = tables.get(&string(&r, "table_name")) else { continue };
        let name = string(&r, "index_name");
        // Functional key parts (8.0.13+) have no column: not compared.
        let Some(column) = text(&r, "column_name") else { continue };
        if name == "PRIMARY" {
            table.primary_key.get_or_insert_with(|| PrimaryKey { name: None, columns: vec![] }).columns.push(column);
            continue;
        }
        let kind = string(&r, "index_type").to_ascii_uppercase();
        let idx = index_entry(table, &name, || Index {
            name: name.clone(),
            unique: !truthy(&r, "non_unique"),
            raw: true,
            method: matches!(kind.as_str(), "FULLTEXT" | "SPATIAL").then(|| kind.clone()),
            ..Default::default()
        });
        let quoted = format!("`{}`", column.replace('`', "``"));
        idx.columns.push(match number(&r, "sub_part") {
            Some(n) => format!("{quoted}({n})"),
            None => quoted,
        });
    }
    for r in s.query(MY_FOREIGN_KEYS, &p).await?.rows {
        let Some(table) = tables.get(&string(&r, "table_name")) else { continue };
        let name = string(&r, "constraint_name");
        let fk = fk_entry(table, &name, || ForeignKey {
            name: name.clone(),
            ref_schema: text(&r, "ref_schema").filter(|rs| rs != schema),
            ref_table: string(&r, "ref_table"),
            on_delete: fk_action(text(&r, "on_delete")),
            on_update: fk_action(text(&r, "on_update")),
            ..Default::default()
        });
        fk.columns.push(string(&r, "column_name"));
        fk.ref_columns.push(string(&r, "ref_column"));
    }
    // Definitions name the tables `db`.`t`: drop the compared database so two
    // databases with the same views compare equal.
    let own = format!("`{}`.", schema.replace('`', "``"));
    let views = s
        .query(MY_VIEWS, &p)
        .await?
        .rows
        .iter()
        .map(|r| View {
            name: string(r, "view_name"),
            definition: string(r, "definition").replace(&own, ""),
            materialized: false,
            full_statement: false,
        })
        .collect();
    Ok(Snapshot { schema: String::new(), tables: tables.list, views, ..Default::default() })
}

// ── SQL Server ───────────────────────────────

const MS_COLUMNS: &str = "SELECT t.name AS table_name, c.name AS column_name, ty.name AS type_name, c.max_length AS max_length,
  c.precision AS precision, c.scale AS scale, c.is_nullable AS is_nullable, c.is_identity AS is_identity,
  dc.name AS default_name, dc.definition AS column_default, cc.definition AS computed, cc.is_persisted AS persisted
FROM sys.tables t
JOIN sys.schemas s ON s.schema_id = t.schema_id
JOIN sys.columns c ON c.object_id = t.object_id
JOIN sys.types ty ON ty.user_type_id = c.user_type_id
LEFT JOIN sys.default_constraints dc ON dc.object_id = c.default_object_id
LEFT JOIN sys.computed_columns cc ON cc.object_id = c.object_id AND cc.column_id = c.column_id
WHERE s.name = @p1 AND t.is_ms_shipped = 0
ORDER BY t.name, c.column_id";

const MS_INDEXES: &str = "SELECT t.name AS table_name, i.name AS index_name, i.is_primary_key AS is_primary, i.is_unique AS is_unique,
  i.is_unique_constraint AS is_unique_constraint, i.type_desc AS type_desc, c.name AS column_name,
  ic.is_descending_key AS is_desc, i.filter_definition AS predicate
FROM sys.indexes i
JOIN sys.tables t ON t.object_id = i.object_id
JOIN sys.schemas s ON s.schema_id = t.schema_id
JOIN sys.index_columns ic ON ic.object_id = i.object_id AND ic.index_id = i.index_id
JOIN sys.columns c ON c.object_id = ic.object_id AND c.column_id = ic.column_id
WHERE s.name = @p1 AND t.is_ms_shipped = 0 AND i.type > 0 AND ic.key_ordinal > 0
ORDER BY t.name, i.name, ic.key_ordinal";

const MS_FOREIGN_KEYS: &str = "SELECT t.name AS table_name, fk.name AS constraint_name, pc.name AS column_name,
  rs.name AS ref_schema, rt.name AS ref_table, rc.name AS ref_column,
  fk.delete_referential_action_desc AS on_delete, fk.update_referential_action_desc AS on_update
FROM sys.foreign_keys fk
JOIN sys.tables t ON t.object_id = fk.parent_object_id
JOIN sys.schemas s ON s.schema_id = t.schema_id
JOIN sys.foreign_key_columns fkc ON fkc.constraint_object_id = fk.object_id
JOIN sys.columns pc ON pc.object_id = fkc.parent_object_id AND pc.column_id = fkc.parent_column_id
JOIN sys.tables rt ON rt.object_id = fk.referenced_object_id
JOIN sys.schemas rs ON rs.schema_id = rt.schema_id
JOIN sys.columns rc ON rc.object_id = fkc.referenced_object_id AND rc.column_id = fkc.referenced_column_id
WHERE s.name = @p1
ORDER BY t.name, fk.name, fkc.constraint_column_id";

const MS_CHECKS: &str = "SELECT t.name AS table_name, ck.name AS name, ck.definition AS expression
FROM sys.check_constraints ck
JOIN sys.tables t ON t.object_id = ck.parent_object_id
JOIN sys.schemas s ON s.schema_id = t.schema_id
WHERE s.name = @p1 AND t.is_ms_shipped = 0
ORDER BY t.name, ck.name";

const MS_VIEWS: &str = "SELECT v.name AS view_name, m.definition AS definition
FROM sys.views v
JOIN sys.schemas s ON s.schema_id = v.schema_id
JOIN sys.sql_modules m ON m.object_id = v.object_id
WHERE s.name = @p1
ORDER BY v.name";

/// The declared type from `sys.columns` / `sys.types`.
pub(crate) fn mssql_type(name: &str, max_length: i64, precision: i64, scale: i64) -> String {
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "varchar" | "char" | "varbinary" | "binary" => {
            if max_length < 0 {
                format!("{lower}(max)")
            } else {
                format!("{lower}({max_length})")
            }
        }
        "nvarchar" | "nchar" => {
            if max_length < 0 {
                format!("{lower}(max)")
            } else {
                format!("{lower}({})", max_length / 2)
            }
        }
        "decimal" | "numeric" => format!("{lower}({precision},{scale})"),
        "datetime2" | "time" | "datetimeoffset" => format!("{lower}({scale})"),
        "float" if precision != 53 && precision > 0 => format!("float({precision})"),
        _ => name.to_string(),
    }
}

async fn mssql(s: &mut dyn Session, schema: &str) -> DriverResult<Snapshot> {
    let p = [json!(schema)];
    let mut tables = Tables::default();
    for r in s.query(MS_COLUMNS, &p).await?.rows {
        let table = tables.entry(&string(&r, "table_name"));
        table.columns.push(Column {
            name: string(&r, "column_name"),
            data_type: mssql_type(
                &string(&r, "type_name"),
                number(&r, "max_length").unwrap_or(0),
                number(&r, "precision").unwrap_or(0),
                number(&r, "scale").unwrap_or(0),
            ),
            nullable: truthy(&r, "is_nullable"),
            default: text(&r, "column_default"),
            auto_increment: truthy(&r, "is_identity").then(|| "identity".to_string()),
            default_name: text(&r, "default_name"),
            generated: text(&r, "computed").map(|e| Generated { expression: e, stored: truthy(&r, "persisted") }),
            ..Default::default()
        });
    }
    for r in optional(s, "SQL Server checks", MS_CHECKS, &p).await {
        if let Some(table) = tables.get(&string(&r, "table_name")) {
            table.checks.push(Check { name: string(&r, "name"), expression: check_expr(&string(&r, "expression")) });
        }
    }
    for r in s.query(MS_INDEXES, &p).await?.rows {
        let Some(table) = tables.get(&string(&r, "table_name")) else { continue };
        let name = string(&r, "index_name");
        let column = string(&r, "column_name");
        if truthy(&r, "is_primary") {
            table.primary_key.get_or_insert_with(|| PrimaryKey { name: Some(name), columns: vec![] }).columns.push(column);
            continue;
        }
        let constraint = truthy(&r, "is_unique_constraint");
        let clustered = string(&r, "type_desc").eq_ignore_ascii_case("CLUSTERED");
        let idx = index_entry(table, &name, || Index {
            name: name.clone(),
            unique: truthy(&r, "is_unique"),
            constraint,
            raw: true,
            method: clustered.then(|| "CLUSTERED".to_string()),
            predicate: text(&r, "predicate"),
            ..Default::default()
        });
        let quoted = format!("[{}]", column.replace(']', "]]"));
        idx.columns.push(if truthy(&r, "is_desc") { format!("{quoted} DESC") } else { quoted });
    }
    for r in s.query(MS_FOREIGN_KEYS, &p).await?.rows {
        let Some(table) = tables.get(&string(&r, "table_name")) else { continue };
        let name = string(&r, "constraint_name");
        let fk = fk_entry(table, &name, || ForeignKey {
            name: name.clone(),
            ref_schema: text(&r, "ref_schema").filter(|rs| rs != schema),
            ref_table: string(&r, "ref_table"),
            on_delete: fk_action(text(&r, "on_delete")),
            on_update: fk_action(text(&r, "on_update")),
            ..Default::default()
        });
        fk.columns.push(string(&r, "column_name"));
        fk.ref_columns.push(string(&r, "ref_column"));
    }
    let views = s
        .query(MS_VIEWS, &p)
        .await?
        .rows
        .iter()
        .map(|r| View {
            name: string(r, "view_name"),
            definition: string(r, "definition"),
            materialized: false,
            full_statement: true,
        })
        .collect();
    Ok(Snapshot { schema: String::new(), tables: tables.list, views, ..Default::default() })
}

// ── Oracle ───────────────────────────────────

const ORA_COLUMNS: &str = "SELECT c.TABLE_NAME AS \"table_name\", c.COLUMN_NAME AS \"column_name\", c.DATA_TYPE AS \"data_type\",
  c.DATA_LENGTH AS \"data_length\", c.CHAR_LENGTH AS \"char_length\", c.CHAR_USED AS \"char_used\",
  c.DATA_PRECISION AS \"data_precision\", c.DATA_SCALE AS \"data_scale\", c.NULLABLE AS \"nullable\"
FROM ALL_TAB_COLUMNS c
JOIN ALL_TABLES t ON t.OWNER = c.OWNER AND t.TABLE_NAME = c.TABLE_NAME
WHERE c.OWNER = :1 AND t.TABLE_NAME NOT LIKE 'BIN$%'
ORDER BY c.TABLE_NAME, c.COLUMN_ID";

// DATA_DEFAULT is a LONG: read apart, best-effort.
const ORA_DEFAULTS: &str = "SELECT TABLE_NAME AS \"table_name\", COLUMN_NAME AS \"column_name\", DATA_DEFAULT AS \"column_default\"
FROM ALL_TAB_COLUMNS WHERE OWNER = :1";

// Oracle 12c+.
const ORA_IDENTITY: &str = "SELECT TABLE_NAME AS \"table_name\", COLUMN_NAME AS \"column_name\", GENERATION_TYPE AS \"generation\"
FROM ALL_TAB_IDENTITY_COLS WHERE OWNER = :1";

const ORA_CONSTRAINTS: &str = "SELECT c.TABLE_NAME AS \"table_name\", c.CONSTRAINT_NAME AS \"constraint_name\",
  c.CONSTRAINT_TYPE AS \"constraint_type\", cc.COLUMN_NAME AS \"column_name\", r.OWNER AS \"ref_schema\",
  r.TABLE_NAME AS \"ref_table\", rcc.COLUMN_NAME AS \"ref_column\", c.DELETE_RULE AS \"on_delete\"
FROM ALL_CONSTRAINTS c
JOIN ALL_CONS_COLUMNS cc ON cc.OWNER = c.OWNER AND cc.CONSTRAINT_NAME = c.CONSTRAINT_NAME
LEFT JOIN ALL_CONSTRAINTS r ON r.OWNER = c.R_OWNER AND r.CONSTRAINT_NAME = c.R_CONSTRAINT_NAME
LEFT JOIN ALL_CONS_COLUMNS rcc ON rcc.OWNER = r.OWNER AND rcc.CONSTRAINT_NAME = r.CONSTRAINT_NAME AND rcc.POSITION = cc.POSITION
WHERE c.OWNER = :1 AND c.CONSTRAINT_TYPE IN ('P', 'U', 'R') AND c.TABLE_NAME NOT LIKE 'BIN$%'
ORDER BY c.TABLE_NAME, c.CONSTRAINT_NAME, cc.POSITION";

const ORA_INDEXES: &str = "SELECT i.TABLE_NAME AS \"table_name\", i.INDEX_NAME AS \"index_name\", i.UNIQUENESS AS \"uniqueness\",
  ic.COLUMN_NAME AS \"column_name\"
FROM ALL_INDEXES i
JOIN ALL_IND_COLUMNS ic ON ic.INDEX_OWNER = i.OWNER AND ic.INDEX_NAME = i.INDEX_NAME
WHERE i.OWNER = :1 AND i.TABLE_OWNER = i.OWNER AND i.INDEX_TYPE IN ('NORMAL', 'BITMAP') AND i.TABLE_NAME NOT LIKE 'BIN$%'
  AND NOT EXISTS (SELECT 1 FROM ALL_CONSTRAINTS c WHERE c.OWNER = i.OWNER AND c.INDEX_NAME = i.INDEX_NAME AND c.CONSTRAINT_TYPE IN ('P', 'U'))
ORDER BY i.TABLE_NAME, i.INDEX_NAME, ic.COLUMN_POSITION";

// 11g+ (VIRTUAL_COLUMN), 12c+ (SEARCH_CONDITION_VC): best effort.
const ORA_VIRTUAL: &str = "SELECT TABLE_NAME AS \"table_name\", COLUMN_NAME AS \"column_name\"
FROM ALL_TAB_COLS WHERE OWNER = :1 AND VIRTUAL_COLUMN = 'YES' AND HIDDEN_COLUMN = 'NO'";

const ORA_CHECKS: &str = "SELECT TABLE_NAME AS \"table_name\", CONSTRAINT_NAME AS \"name\", SEARCH_CONDITION_VC AS \"expression\",
  GENERATED AS \"generated\"
FROM ALL_CONSTRAINTS WHERE OWNER = :1 AND CONSTRAINT_TYPE = 'C' AND TABLE_NAME NOT LIKE 'BIN$%'
ORDER BY TABLE_NAME, CONSTRAINT_NAME";

const ORA_TABLE_COMMENTS: &str = "SELECT TABLE_NAME AS \"table_name\", COMMENTS AS \"comment\"
FROM ALL_TAB_COMMENTS WHERE OWNER = :1 AND TABLE_TYPE = 'TABLE' AND COMMENTS IS NOT NULL";

const ORA_COLUMN_COMMENTS: &str = "SELECT TABLE_NAME AS \"table_name\", COLUMN_NAME AS \"column_name\", COMMENTS AS \"comment\"
FROM ALL_COL_COMMENTS WHERE OWNER = :1 AND COMMENTS IS NOT NULL";

static ORA_NOT_NULL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)^\s*"?[^"\s]+"?\s+IS\s+NOT\s+NULL\s*$"#).unwrap());

const ORA_VIEWS: &str = "SELECT VIEW_NAME AS \"view_name\", TEXT AS \"definition\" FROM ALL_VIEWS WHERE OWNER = :1 ORDER BY VIEW_NAME";

/// The declared type from `ALL_TAB_COLUMNS`.
pub(crate) fn oracle_type(
    data_type: &str,
    char_length: Option<i64>,
    char_used: Option<&str>,
    precision: Option<i64>,
    scale: Option<i64>,
    data_length: Option<i64>,
) -> String {
    match data_type {
        "VARCHAR2" | "CHAR" => {
            let unit = if char_used == Some("C") { " CHAR" } else { " BYTE" };
            format!("{data_type}({}{unit})", char_length.unwrap_or(1))
        }
        "NVARCHAR2" | "NCHAR" => format!("{data_type}({})", char_length.unwrap_or(1)),
        "RAW" => format!("RAW({})", data_length.unwrap_or(1)),
        "NUMBER" => match (precision, scale) {
            (Some(p), Some(0)) => format!("NUMBER({p})"),
            (Some(p), Some(s)) => format!("NUMBER({p},{s})"),
            (Some(p), None) => format!("NUMBER({p})"),
            (None, Some(0)) => "NUMBER(38)".into(),
            (None, _) => "NUMBER".into(),
        },
        "FLOAT" => match precision {
            Some(p) if p != 126 => format!("FLOAT({p})"),
            _ => "FLOAT".into(),
        },
        other => other.to_string(),
    }
}

async fn oracle(s: &mut dyn Session, schema: &str) -> DriverResult<Snapshot> {
    let p = [json!(schema)];
    let mut tables = Tables::default();
    for r in s.query(ORA_COLUMNS, &p).await?.rows {
        let table = tables.entry(&string(&r, "table_name"));
        table.columns.push(Column {
            name: string(&r, "column_name"),
            data_type: oracle_type(
                &string(&r, "data_type"),
                number(&r, "char_length"),
                text(&r, "char_used").as_deref(),
                number(&r, "data_precision"),
                number(&r, "data_scale"),
                number(&r, "data_length"),
            ),
            nullable: string(&r, "nullable") != "N",
            ..Default::default()
        });
    }
    match s.query(ORA_DEFAULTS, &p).await {
        Ok(out) => {
            for r in out.rows {
                let Some(default) = text(&r, "column_default").map(|d| d.trim().to_string()).filter(|d| !d.is_empty()) else {
                    continue;
                };
                if let Some(table) = tables.get(&string(&r, "table_name")) {
                    let name = string(&r, "column_name");
                    if let Some(col) = table.columns.iter_mut().find(|c| c.name == name) {
                        if !default.eq_ignore_ascii_case("NULL") {
                            col.default = Some(default);
                        }
                    }
                }
            }
        }
        Err(e) => log::debug!("Oracle defaults not read: {e}"),
    }
    match s.query(ORA_IDENTITY, &p).await {
        Ok(out) => {
            for r in out.rows {
                if let Some(table) = tables.get(&string(&r, "table_name")) {
                    let name = string(&r, "column_name");
                    if let Some(col) = table.columns.iter_mut().find(|c| c.name == name) {
                        let always = string(&r, "generation").eq_ignore_ascii_case("ALWAYS");
                        col.auto_increment = Some(if always { "always" } else { "identity" }.to_string());
                        // The sequence call Oracle shows as default is the identity itself.
                        col.default = None;
                    }
                }
            }
        }
        Err(e) => log::debug!("Oracle identity columns not read: {e}"),
    }
    for r in optional(s, "Oracle virtual columns", ORA_VIRTUAL, &p).await {
        if let Some(col) = column_mut(&mut tables, &string(&r, "table_name"), &string(&r, "column_name")) {
            if let Some(expression) = col.default.take() {
                col.generated = Some(Generated { expression, stored: false });
            }
        }
    }
    for r in optional(s, "Oracle checks", ORA_CHECKS, &p).await {
        let expression = string(&r, "expression");
        // The NOT NULL of the columns are checks too.
        if expression.is_empty() || (string(&r, "generated") == "GENERATED NAME" && ORA_NOT_NULL.is_match(&expression)) {
            continue;
        }
        if let Some(table) = tables.get(&string(&r, "table_name")) {
            table.checks.push(Check { name: string(&r, "name"), expression });
        }
    }
    for r in optional(s, "Oracle table comments", ORA_TABLE_COMMENTS, &p).await {
        if let Some(table) = tables.get(&string(&r, "table_name")) {
            table.comment = non_empty_text(&r, "comment");
        }
    }
    for r in optional(s, "Oracle column comments", ORA_COLUMN_COMMENTS, &p).await {
        if let Some(col) = column_mut(&mut tables, &string(&r, "table_name"), &string(&r, "column_name")) {
            col.comment = non_empty_text(&r, "comment");
        }
    }
    for r in s.query(ORA_CONSTRAINTS, &p).await?.rows {
        let Some(table) = tables.get(&string(&r, "table_name")) else { continue };
        let name = string(&r, "constraint_name");
        let column = string(&r, "column_name");
        match string(&r, "constraint_type").as_str() {
            "P" => table.primary_key.get_or_insert_with(|| PrimaryKey { name: Some(name), columns: vec![] }).columns.push(column),
            "U" => index_entry(table, &name, || Index { name: name.clone(), unique: true, constraint: true, ..Default::default() })
                .columns
                .push(column),
            _ => {
                let fk = fk_entry(table, &name, || ForeignKey {
                    name: name.clone(),
                    ref_schema: text(&r, "ref_schema").filter(|rs| rs != schema),
                    ref_table: string(&r, "ref_table"),
                    on_delete: fk_action(text(&r, "on_delete")),
                    on_update: None,
                    ..Default::default()
                });
                fk.columns.push(column);
                fk.ref_columns.push(string(&r, "ref_column"));
            }
        }
    }
    for r in s.query(ORA_INDEXES, &p).await?.rows {
        let Some(table) = tables.get(&string(&r, "table_name")) else { continue };
        let name = string(&r, "index_name");
        index_entry(table, &name, || Index { name: name.clone(), unique: string(&r, "uniqueness") == "UNIQUE", ..Default::default() })
            .columns
            .push(string(&r, "column_name"));
    }
    let views: Vec<View> = match s.query(ORA_VIEWS, &p).await {
        Ok(out) => out
            .rows
            .iter()
            .map(|r| View {
                name: string(r, "view_name"),
                definition: string(r, "definition").trim().to_string(),
                materialized: false,
                full_statement: false,
            })
            .collect(),
        Err(e) => {
            log::debug!("Oracle views not read: {e}");
            vec![]
        }
    };
    Ok(Snapshot { schema: String::new(), tables: tables.list, views, ..Default::default() })
}

// ── SQLite ───────────────────────────────────

static AUTOINCREMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bAUTOINCREMENT\b").unwrap());

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tok {
    Word,
    Quoted,
    Str,
    /// A parenthesised group, parentheses included.
    Group,
    Other,
}

/// Top-level tokens of SQLite DDL (quotes and nested parentheses kept whole).
fn sql_tokens(s: &str) -> Vec<(Tok, &str)> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let close_of = |q: u8| if q == b'[' { b']' } else { q };
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
        } else if c == b'-' && b.get(i + 1) == Some(&b'-') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if c == b'/' && b.get(i + 1) == Some(&b'*') {
            i = s[i + 2..].find("*/").map_or(b.len(), |e| i + 2 + e + 2);
        } else if matches!(c, b'\'' | b'"' | b'`' | b'[') {
            let close = close_of(c);
            let start = i;
            i += 1;
            while i < b.len() {
                if b[i] == close {
                    if close != b']' && b.get(i + 1) == Some(&close) {
                        i += 2;
                        continue;
                    }
                    break;
                }
                i += 1;
            }
            i = (i + 1).min(b.len());
            out.push((if c == b'\'' { Tok::Str } else { Tok::Quoted }, &s[start..i]));
        } else if c == b'(' {
            let start = i;
            let mut depth = 0;
            let mut quote: Option<u8> = None;
            while i < b.len() {
                let ch = b[i];
                match quote {
                    Some(q) if ch == close_of(q) => quote = None,
                    Some(_) => {}
                    None if matches!(ch, b'\'' | b'"' | b'`' | b'[') => quote = Some(ch),
                    None if ch == b'(' => depth += 1,
                    None if ch == b')' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    None => {}
                }
                i += 1;
            }
            i = (i + 1).min(b.len());
            out.push((Tok::Group, &s[start..i]));
        } else if c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80 {
            let start = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'$' || b[i] >= 0x80) {
                i += 1;
            }
            out.push((Tok::Word, &s[start..i]));
        } else {
            out.push((Tok::Other, &s[i..i + 1]));
            i += 1;
        }
    }
    out
}

fn unquote(t: &str) -> String {
    let b = t.as_bytes();
    if b.len() >= 2 && matches!((b[0], b[b.len() - 1]), (b'"', b'"') | (b'`', b'`') | (b'[', b']') | (b'\'', b'\'')) {
        let q = &t[..1];
        return t[1..t.len() - 1].replace(&format!("{q}{q}"), q);
    }
    t.to_string()
}

fn inner(group: &str) -> &str {
    group.strip_prefix('(').and_then(|g| g.strip_suffix(')')).unwrap_or(group).trim()
}

/// What `pragma_table_info` lacks, read from the `CREATE TABLE` text: the
/// checks (unnamed ones named after their text) and the generation
/// expressions by column.
pub(crate) fn sqlite_ddl(ddl: &str) -> (Vec<Check>, HashMap<String, Generated>) {
    let mut checks = Vec::new();
    let mut generated = HashMap::new();
    let top = sql_tokens(ddl);
    let Some((_, body)) = top.iter().find(|(k, _)| *k == Tok::Group) else { return (checks, generated) };
    let body = inner(body);
    let tokens = sql_tokens(body);
    let is = |t: &(Tok, &str), w: &str| t.0 == Tok::Word && t.1.eq_ignore_ascii_case(w);
    for def in tokens.split(|t| t.0 == Tok::Other && t.1 == ",") {
        let Some(first) = def.first() else { continue };
        let table_level = ["CONSTRAINT", "CHECK", "PRIMARY", "UNIQUE", "FOREIGN"].iter().any(|w| is(first, w));
        let column = (!table_level).then(|| unquote(first.1));
        let mut name: Option<String> = None;
        let mut i = usize::from(!table_level);
        while i < def.len() {
            if is(&def[i], "CONSTRAINT") && i + 1 < def.len() {
                name = Some(unquote(def[i + 1].1));
                i += 2;
                continue;
            }
            if is(&def[i], "CHECK") && def.get(i + 1).is_some_and(|t| t.0 == Tok::Group) {
                let expression = inner(def[i + 1].1).to_string();
                let name = name.take().unwrap_or_else(|| format!("CHECK ({expression})"));
                checks.push(Check { name, expression });
                i += 2;
                continue;
            }
            if let Some(col) = &column {
                if is(&def[i], "AS") && def.get(i + 1).is_some_and(|t| t.0 == Tok::Group) {
                    let stored = def[i + 2..].iter().any(|t| is(t, "STORED"));
                    generated.insert(col.clone(), Generated { expression: inner(def[i + 1].1).to_string(), stored });
                    i += 2;
                    continue;
                }
            }
            if !is(&def[i], "CONSTRAINT") {
                name = name.filter(|_| def[i].0 == Tok::Word && !is(&def[i], "PRIMARY") && !is(&def[i], "UNIQUE") && !is(&def[i], "NOT") && !is(&def[i], "DEFAULT") && !is(&def[i], "REFERENCES") && !is(&def[i], "COLLATE"));
            }
            i += 1;
        }
    }
    (checks, generated)
}

async fn sqlite(s: &mut dyn Session) -> DriverResult<Snapshot> {
    let master = s
        .query(
            "SELECT type, name, tbl_name, sql FROM sqlite_master WHERE type IN ('table', 'view', 'index') AND name NOT LIKE 'sqlite_%' ORDER BY name",
            &[],
        )
        .await?
        .rows;
    let mut tables = Tables::default();
    let mut views = Vec::new();
    let mut index_sql: HashMap<String, String> = HashMap::new();
    for r in &master {
        let name = string(r, "name");
        match string(r, "type").as_str() {
            "view" => views.push(View { name, definition: string(r, "sql"), materialized: false, full_statement: true }),
            "index" => {
                if let Some(sql) = text(r, "sql") {
                    index_sql.insert(name, sql);
                }
            }
            _ => {
                let ddl = string(r, "sql");
                let (checks, mut expressions) = sqlite_ddl(&ddl);
                // table_xinfo (3.26+) lists generated columns too.
                let cols = match s.query("SELECT * FROM pragma_table_xinfo(?) ORDER BY cid", &[json!(name)]).await {
                    Ok(out) => out.rows,
                    Err(_) => s.query("SELECT * FROM pragma_table_info(?) ORDER BY cid", &[json!(name)]).await?.rows,
                };
                let table = tables.entry(&name);
                table.checks = checks;
                let mut pk: Vec<(i64, String)> = Vec::new();
                for c in &cols {
                    let hidden = number(c, "hidden").unwrap_or(0);
                    if hidden == 1 {
                        continue;
                    }
                    let col_name = string(c, "name");
                    let pk_pos = number(c, "pk").unwrap_or(0);
                    if pk_pos > 0 {
                        pk.push((pk_pos, col_name.clone()));
                    }
                    let generated = if hidden >= 2 {
                        expressions.remove(&col_name).map(|g| Generated { stored: hidden == 3, ..g })
                    } else {
                        None
                    };
                    table.columns.push(Column {
                        name: col_name,
                        data_type: string(c, "type"),
                        nullable: !truthy(c, "notnull"),
                        default: if generated.is_some() { None } else { text(c, "dflt_value") },
                        generated,
                        ..Default::default()
                    });
                }
                pk.sort();
                if !pk.is_empty() {
                    let columns: Vec<String> = pk.into_iter().map(|(_, c)| c).collect();
                    if columns.len() == 1 && AUTOINCREMENT.is_match(&ddl) {
                        if let Some(col) = table.columns.iter_mut().find(|c| c.name == columns[0]) {
                            col.auto_increment = Some("autoincrement".into());
                        }
                    }
                    table.primary_key = Some(PrimaryKey { name: None, columns });
                }
            }
        }
    }
    for table in &mut tables.list {
        let list = s.query("SELECT * FROM pragma_index_list(?) ORDER BY name", &[json!(table.name)]).await?.rows;
        for i in &list {
            let origin = string(i, "origin");
            if origin == "pk" {
                continue;
            }
            let name = string(i, "name");
            let cols: Vec<String> = s
                .query("SELECT * FROM pragma_index_info(?) ORDER BY seqno", &[json!(name)])
                .await?
                .rows
                .iter()
                .map(|c| text(c, "name").unwrap_or_else(|| "?".into()))
                .collect();
            if origin == "u" {
                // Inline UNIQUE constraints have generated names: name them after their columns.
                table.indexes.push(Index {
                    name: format!("uq_{}_{}", table.name, cols.join("_")),
                    columns: cols,
                    unique: true,
                    constraint: true,
                    ..Default::default()
                });
            } else {
                table.indexes.push(Index {
                    definition: index_sql.get(&name).cloned(),
                    name,
                    columns: cols,
                    unique: truthy(i, "unique"),
                    ..Default::default()
                });
            }
        }
        table.indexes.sort_by(|a, b| a.name.cmp(&b.name));
        let fks = s.query("SELECT * FROM pragma_foreign_key_list(?) ORDER BY id, seq", &[json!(table.name)]).await?.rows;
        let mut by_id: Vec<(i64, ForeignKey)> = Vec::new();
        for f in &fks {
            let id = number(f, "id").unwrap_or(0);
            let pos = match by_id.iter().position(|(i, _)| *i == id) {
                Some(p) => p,
                None => {
                    by_id.push((
                        id,
                        ForeignKey {
                            ref_table: string(f, "table"),
                            on_delete: fk_action(text(f, "on_delete")),
                            on_update: fk_action(text(f, "on_update")),
                            ..Default::default()
                        },
                    ));
                    by_id.len() - 1
                }
            };
            by_id[pos].1.columns.push(string(f, "from"));
            // `to` is NULL when the reference names no column (the parent's primary key).
            by_id[pos].1.ref_columns.push(string(f, "to"));
        }
        for (_, mut fk) in by_id {
            fk.name = format!("fk_{}_{}_{}", table.name, fk.columns.join("_"), fk.ref_table);
            if fk.ref_columns.iter().all(String::is_empty) {
                fk.ref_columns.clear();
            }
            table.foreign_keys.push(fk);
        }
    }
    Ok(Snapshot { schema: String::new(), tables: tables.list, views, ..Default::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_mysql_defaults() {
        assert_eq!(mysql_default(None, "", "int"), None);
        assert_eq!(mysql_default(Some("NULL".into()), "", "varchar"), None);
        assert_eq!(mysql_default(Some("0".into()), "", "int").as_deref(), Some("0"));
        assert_eq!(mysql_default(Some("12".into()), "", "varchar").as_deref(), Some("'12'"));
        assert_eq!(mysql_default(Some("it's".into()), "", "varchar").as_deref(), Some("'it''s'"));
        assert_eq!(mysql_default(Some("'x'".into()), "", "varchar").as_deref(), Some("'x'"));
        assert_eq!(mysql_default(Some("CURRENT_TIMESTAMP".into()), "", "datetime").as_deref(), Some("CURRENT_TIMESTAMP"));
        assert_eq!(
            mysql_default(Some("current_timestamp()".into()), "DEFAULT_GENERATED on update", "datetime").as_deref(),
            Some("current_timestamp()")
        );
        assert_eq!(mysql_default(Some("uuid()".into()), "DEFAULT_GENERATED", "char").as_deref(), Some("(uuid())"));
        assert_eq!(mysql_default(Some("b'1'".into()), "", "bit").as_deref(), Some("b'1'"));
    }

    #[test]
    fn builds_mssql_types() {
        assert_eq!(mssql_type("nvarchar", 100, 0, 0), "nvarchar(50)");
        assert_eq!(mssql_type("varchar", -1, 0, 0), "varchar(max)");
        assert_eq!(mssql_type("decimal", 9, 10, 2), "decimal(10,2)");
        assert_eq!(mssql_type("datetime2", 8, 27, 7), "datetime2(7)");
        assert_eq!(mssql_type("float", 8, 53, 0), "float");
        assert_eq!(mssql_type("int", 4, 10, 0), "int");
    }

    #[test]
    fn builds_oracle_types() {
        assert_eq!(oracle_type("VARCHAR2", Some(20), Some("C"), None, None, Some(80)), "VARCHAR2(20 CHAR)");
        assert_eq!(oracle_type("VARCHAR2", Some(20), Some("B"), None, None, Some(20)), "VARCHAR2(20 BYTE)");
        assert_eq!(oracle_type("NUMBER", None, None, Some(10), Some(2), None), "NUMBER(10,2)");
        assert_eq!(oracle_type("NUMBER", None, None, None, Some(0), None), "NUMBER(38)");
        assert_eq!(oracle_type("NUMBER", None, None, None, None, None), "NUMBER");
        assert_eq!(oracle_type("DATE", None, None, None, None, Some(7)), "DATE");
        assert_eq!(oracle_type("RAW", None, None, None, None, Some(16)), "RAW(16)");
    }

    #[test]
    fn maps_fk_actions() {
        assert_eq!(fk_action(Some("a".into())), None);
        assert_eq!(fk_action(Some("NO ACTION".into())), None);
        assert_eq!(fk_action(Some("c".into())).as_deref(), Some("CASCADE"));
        assert_eq!(fk_action(Some("SET_NULL".into())).as_deref(), Some("SET NULL"));
        assert_eq!(fk_action(Some("cascade".into())).as_deref(), Some("CASCADE"));
    }

    #[test]
    fn parses_sqlite_ddl() {
        let ddl = "CREATE TABLE \"lines\" (
  id INTEGER PRIMARY KEY, -- the key
  qty INTEGER NOT NULL CONSTRAINT qty_positive CHECK (qty > 0),
  price REAL CHECK(price >= 0) DEFAULT 0,
  label TEXT DEFAULT 'a, (b)',
  total REAL GENERATED ALWAYS AS (qty * price) STORED,
  \"up\" TEXT AS (upper(label)),
  CONSTRAINT [range] CHECK (qty < 1000 AND (price < 1e6)),
  CHECK (label <> ''),
  FOREIGN KEY (qty) REFERENCES other(id)
)";
        let (checks, generated) = sqlite_ddl(ddl);
        let got: Vec<(&str, &str)> = checks.iter().map(|c| (c.name.as_str(), c.expression.as_str())).collect();
        assert_eq!(
            got,
            [
                ("qty_positive", "qty > 0"),
                ("CHECK (price >= 0)", "price >= 0"),
                ("range", "qty < 1000 AND (price < 1e6)"),
                ("CHECK (label <> '')", "label <> ''"),
            ]
        );
        assert_eq!(generated.get("total"), Some(&Generated { expression: "qty * price".into(), stored: true }));
        assert_eq!(generated.get("up"), Some(&Generated { expression: "upper(label)".into(), stored: false }));
        assert_eq!(generated.len(), 2);
    }

    #[test]
    fn reads_check_definitions_and_mysql_extra() {
        assert_eq!(check_expr("CHECK ((price > (0)::numeric))"), "price > (0)::numeric");
        assert_eq!(check_expr("CHECK (qty > 0) NOT VALID"), "qty > 0");
        assert_eq!(check_expr("([price]>(0))"), "[price]>(0)");
        assert_eq!(mysql_extra("STORED GENERATED"), (Some(true), None));
        assert_eq!(mysql_extra("VIRTUAL GENERATED"), (Some(false), None));
        assert_eq!(mysql_extra("DEFAULT_GENERATED on update CURRENT_TIMESTAMP(3)"), (None, Some("CURRENT_TIMESTAMP(3)".into())));
        assert_eq!(mysql_unescape("concat(`a`,_utf8mb4\\'x\\')"), "concat(`a`,_utf8mb4'x')");
    }
}
