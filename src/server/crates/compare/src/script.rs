//! The migration that makes the TARGET look like the SOURCE, as ordered
//! statements (each with its risk) and the script text built from them.
//! The order lets it run top to bottom: views and constraints that depend on
//! what changes out of the way first, types, tables created and altered, then
//! indexes, constraints, foreign keys and views (recreated base views first).
//! Objects found only in the target are dropped only with `include_drops`;
//! otherwise their statements stay in the script, commented.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use dblumi_engine::dblumi_driver::{quote_ident, DbDriver};
use regex::Regex;

use crate::diff::{normalize_type, strip_parens, ColumnDiff, ItemDiff, SchemaDiff, Status, TableDiff};
use crate::model::{mentions, Check, Column, EnumType, ForeignKey, Index, Migration, PrimaryKey, Risk, ScriptBuilder, Sequence, Snapshot, Table, View};

#[derive(Clone, Debug, Default)]
pub struct ScriptOptions {
    pub include_drops: bool,
    /// The objects to migrate (`name` or `schema.name`); `None` = every difference.
    pub objects: Option<Vec<String>>,
}

/// Can the script be generated for this driver (the diff works for all compared ones)?
pub fn supports_script(driver: DbDriver) -> bool {
    matches!(driver, DbDriver::Postgresql | DbDriver::Mysql | DbDriver::Sqlite | DbDriver::Mssql | DbDriver::Oracle)
}

/// A SQL string literal (MySQL also escapes backslashes).
pub fn sql_string(driver: DbDriver, s: &str) -> String {
    let s = if driver == DbDriver::Mysql { s.replace('\\', "\\\\") } else { s.to_string() };
    format!("'{}'", s.replace('\'', "''"))
}

// ── Type changes ─────────────────────────────

#[derive(Clone, Debug, PartialEq)]
enum Family {
    /// Maximum length, `None` = unbounded.
    Text(Option<u64>),
    /// Size in bytes.
    Int(u8),
    /// Precision and scale, `None` = unconstrained.
    Num(Option<(u64, u64)>),
    Float(u8),
    Binary(Option<u64>),
    /// `d`ate, `t`ime or time`s`tamp, with the fractional seconds precision.
    Time(char, Option<u64>),
    Bool,
    Other(String),
}

fn family(driver: DbDriver, ty: &str) -> Family {
    let t = ty.trim().to_lowercase();
    let (base, args) = match (t.find('('), t.rfind(')')) {
        (Some(o), Some(c)) if c > o => (format!("{} {}", &t[..o], &t[c + 1..]), t[o + 1..c].to_string()),
        _ => (t.clone(), String::new()),
    };
    let base = base.split_whitespace().filter(|w| !matches!(*w, "unsigned" | "signed" | "zerofill")).collect::<Vec<_>>().join(" ");
    let nums: Vec<Option<u64>> = args.split(',').map(|a| a.split_whitespace().next().and_then(|n| n.parse().ok())).collect();
    let first = nums.first().copied().flatten();
    let max = args.trim() == "max";
    let len = if max { None } else { first };
    match base.as_str() {
        "varchar" | "character varying" | "nvarchar" | "varchar2" | "nvarchar2" | "national character varying" | "national varchar" => {
            Family::Text(len)
        }
        "char" | "character" | "nchar" | "bpchar" | "national character" | "national char" => {
            Family::Text(if max { None } else { Some(first.unwrap_or(1)) })
        }
        "text" if driver == DbDriver::Mysql => Family::Text(Some(65_535)),
        "tinytext" => Family::Text(Some(255)),
        "mediumtext" => Family::Text(Some(16_777_215)),
        "text" | "citext" | "clob" | "nclob" | "ntext" | "longtext" | "string" | "long" => Family::Text(None),
        "bit" if driver == DbDriver::Mssql => Family::Bool,
        "boolean" | "bool" => Family::Bool,
        "tinyint" => Family::Int(1),
        "smallint" | "int2" | "smallserial" => Family::Int(2),
        "mediumint" => Family::Int(3),
        "int" | "integer" | "int4" | "serial" => Family::Int(4),
        "bigint" | "int8" | "bigserial" => Family::Int(8),
        "numeric" | "decimal" | "number" | "dec" => Family::Num(first.map(|p| (p, nums.get(1).copied().flatten().unwrap_or(0)))),
        "real" | "float4" | "binary_float" => Family::Float(4),
        "float" | "double" | "double precision" | "float8" | "binary_double" => Family::Float(8),
        "bytea" | "blob" | "longblob" | "mediumblob" | "image" | "long raw" => Family::Binary(None),
        "tinyblob" => Family::Binary(Some(255)),
        "varbinary" | "binary" | "raw" => Family::Binary(len),
        "date" => Family::Time('d', None),
        "time" | "timetz" | "time with time zone" | "time without time zone" => Family::Time('t', first),
        b if b.starts_with("timestamp") || b.starts_with("datetime") || b == "smalldatetime" => Family::Time('s', first),
        _ => Family::Other(normalize_type(driver, ty)),
    }
}

fn int_digits(size: u8) -> u64 {
    match size {
        1 => 3,
        2 => 5,
        3 => 8,
        4 => 10,
        _ => 19,
    }
}

/// `true` when `to` holds less than `from` (`None` = unbounded).
fn shorter(from: Option<u64>, to: Option<u64>) -> bool {
    match (from, to) {
        (_, None) => false,
        (None, Some(_)) => true,
        (Some(a), Some(b)) => b < a,
    }
}

/// The risk of changing a column from the target type `from` to the source
/// type `to`, and whether PostgreSQL needs `USING col::type` (no implicit cast).
fn type_change(driver: DbDriver, col: &str, from: &str, to: &str) -> (Option<Risk>, bool) {
    let danger = || Some(Risk::danger(format!("Réduction du type de {col} ({from} → {to}) : des valeurs peuvent être tronquées ou perdues.")));
    let warning = || Some(Risk::warning(format!("Changement de type de {col} ({from} → {to}) : la conversion peut échouer sur les données existantes.")));
    use Family::*;
    match (family(driver, from), family(driver, to)) {
        (Text(a), Text(b)) | (Binary(a), Binary(b)) => (if shorter(a, b) { danger() } else { None }, false),
        (Int(a), Int(b)) | (Float(a), Float(b)) => (if b < a { danger() } else { None }, false),
        (Num(a), Num(b)) => {
            let narrower = match (a, b) {
                (_, None) => false,
                (None, Some(_)) => true,
                (Some((p1, s1)), Some((p2, s2))) => s2 < s1 || p2.saturating_sub(s2) < p1.saturating_sub(s1),
            };
            (if narrower { danger() } else { None }, false)
        }
        (Time(k1, p1), Time(k2, p2)) if k1 == k2 => (if p1.is_some() && shorter(p1, p2) { danger() } else { None }, false),
        (Time('s', _), Time('d', _)) => (danger(), false),
        (Time('d', _), Time('s', _)) => (None, false),
        (Bool, Bool) => (None, false),
        (Other(a), Other(b)) if a == b => (None, false),
        (Int(a), Num(Some((p, s)))) => (if p.saturating_sub(s) < int_digits(a) { danger() } else { None }, false),
        (Int(_), Num(None) | Float(_)) => (None, false),
        (Num(_) | Float(_), Int(_)) => (danger(), false),
        (Num(_), Float(_)) | (Float(_), Num(_)) => (warning(), false),
        (Int(a), Text(len)) => (if shorter(Some(int_digits(a) + 1), len) { danger() } else { None }, false),
        (_, Text(None)) => (None, false),
        (_, Text(Some(_))) => (warning(), false),
        _ => (warning(), true),
    }
}

/// Must the column be dropped and added again (computed columns)?
fn recreate_column(driver: DbDriver, s: &Column, t: &Column) -> bool {
    match (&s.generated, &t.generated) {
        (None, None) => false,
        (Some(a), Some(b)) => {
            let same = crate::diff::normalize_expr(&a.expression) == crate::diff::normalize_expr(&b.expression);
            if driver == DbDriver::Mysql {
                a.stored != b.stored
            } else {
                !same || a.stored != b.stored
            }
        }
        _ => true,
    }
}

// ── Statement text ───────────────────────────

static MSSQL_VIEW_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)^(\s*CREATE\s+(?:OR\s+ALTER\s+)?VIEW\s+)(\[[^\]]+\]|"[^"]+"|[A-Za-z_][A-Za-z0-9_$#@]*)(\s|\()"#).unwrap()
});

struct Out {
    driver: DbDriver,
    schema: String,
    include_drops: bool,
    b: ScriptBuilder,
    pending: Option<String>,
}

impl Out {
    fn q(&self, name: &str) -> String {
        quote_ident(self.driver, name)
    }

    /// A table/view/index of the target schema.
    fn obj(&self, name: &str) -> String {
        match self.driver {
            DbDriver::Postgresql | DbDriver::Mssql | DbDriver::Oracle => format!("{}.{}", self.q(&self.schema), self.q(name)),
            _ => self.q(name),
        }
    }

    /// Starts a section, written when its first statement or note comes.
    fn section(&mut self, title: &str) {
        self.pending = Some(title.to_string());
    }

    fn flush(&mut self) {
        if let Some(title) = self.pending.take() {
            self.b.section(title);
        }
    }

    fn note(&mut self, text: impl Into<String>) {
        self.flush();
        self.b.note(text);
    }

    fn emit(&mut self, kind: &'static str, name: &str, sql: String, commented: bool, risk: Option<Risk>) {
        self.flush();
        let object = if name.is_empty() { String::new() } else { format!("{}.{name}", self.schema) };
        self.b.push(kind, object, sql, commented, risk);
    }

    fn stmt(&mut self, kind: &'static str, name: &str, sql: String, risk: Option<Risk>) {
        self.emit(kind, name, sql, false, risk);
    }

    /// A statement that removes something that exists only in the target.
    fn drop_stmt(&mut self, kind: &'static str, name: &str, sql: String, risk: Option<Risk>) {
        let commented = !self.include_drops;
        self.emit(kind, name, sql, commented, risk);
    }

    fn lit(&self, s: &str) -> String {
        sql_string(self.driver, s)
    }

    fn cols(&self, cols: &[String]) -> String {
        cols.iter().map(|c| self.q(c)).collect::<Vec<_>>().join(", ")
    }

    fn index_cols(&self, idx: &Index) -> String {
        if idx.raw {
            idx.columns.join(", ")
        } else {
            self.cols(&idx.columns)
        }
    }

    fn default_sql(&self, col: &Column) -> Option<String> {
        col.default.clone().filter(|d| !d.trim().is_empty())
    }

    /// `name type …` of a column, as in CREATE TABLE / ADD COLUMN.
    fn column_def(&self, col: &Column) -> String {
        let name = self.q(&col.name);
        let default = self.default_sql(col).map(|d| format!(" DEFAULT {d}")).unwrap_or_default();
        let not_null = if col.nullable { "" } else { " NOT NULL" };
        let null = if col.nullable { " NULL" } else { " NOT NULL" };
        let ty = &col.data_type;
        let mysql_extra = |s: &mut String| {
            if let Some(c) = col.comment.as_deref().filter(|c| !c.is_empty()) {
                s.push_str(&format!(" COMMENT {}", self.lit(c)));
            }
        };
        let collate = match (&col.collation, self.driver) {
            (Some(c), DbDriver::Mysql) => format!(" COLLATE {c}"),
            _ => String::new(),
        };
        if let Some(g) = &col.generated {
            let expr = format!("({})", strip_parens(&g.expression));
            let kind = if g.stored { "STORED" } else { "VIRTUAL" };
            return match self.driver {
                DbDriver::Mssql => format!("{name} AS {expr}{}", if g.stored { " PERSISTED" } else { "" }),
                DbDriver::Oracle => format!("{name} {ty} GENERATED ALWAYS AS {expr} VIRTUAL"),
                DbDriver::Mysql => {
                    let mut s = format!("{name} {ty}{collate} GENERATED ALWAYS AS {expr} {kind}{null}");
                    mysql_extra(&mut s);
                    s
                }
                _ => format!("{name} {ty} GENERATED ALWAYS AS {expr} {kind}{not_null}"),
            };
        }
        match self.driver {
            DbDriver::Postgresql => match col.auto_increment.as_deref() {
                Some("serial") => {
                    let ty = match ty.to_lowercase().as_str() {
                        "bigint" => "bigserial".to_string(),
                        "smallint" => "smallserial".to_string(),
                        "integer" | "int" | "int4" => "serial".to_string(),
                        _ => ty.clone(),
                    };
                    format!("{name} {ty}{not_null}")
                }
                Some("always") => format!("{name} {ty} GENERATED ALWAYS AS IDENTITY{not_null}"),
                Some(_) => format!("{name} {ty} GENERATED BY DEFAULT AS IDENTITY{not_null}"),
                None => format!("{name} {ty}{default}{not_null}"),
            },
            DbDriver::Mysql => {
                let auto = if col.auto_increment.is_some() { " AUTO_INCREMENT" } else { "" };
                let on_update = col.on_update.as_ref().map(|u| format!(" ON UPDATE {u}")).unwrap_or_default();
                let mut s = format!("{name} {ty}{collate}{null}{default}{on_update}{auto}");
                mysql_extra(&mut s);
                s
            }
            DbDriver::Mssql => {
                let identity = if col.auto_increment.is_some() { " IDENTITY(1,1)" } else { "" };
                format!("{name} {ty}{identity}{null}{default}")
            }
            DbDriver::Oracle => match col.auto_increment.as_deref() {
                Some("always") => format!("{name} {ty} GENERATED ALWAYS AS IDENTITY{not_null}"),
                Some(_) => format!("{name} {ty} GENERATED BY DEFAULT AS IDENTITY{not_null}"),
                None => format!("{name} {ty}{default}{not_null}"),
            },
            _ => format!("{name} {ty}{not_null}{default}"),
        }
    }

    fn fk_clause(&self, fk: &ForeignKey) -> String {
        let ref_table = match &fk.ref_schema {
            Some(s) => format!("{}.{}", self.q(s), self.q(&fk.ref_table)),
            None => self.obj(&fk.ref_table),
        };
        let ref_cols = if fk.ref_columns.is_empty() { String::new() } else { format!(" ({})", self.cols(&fk.ref_columns)) };
        let mut sql = format!("FOREIGN KEY ({}) REFERENCES {ref_table}{ref_cols}", self.cols(&fk.columns));
        let allowed = |action: &str, on_update: bool| match self.driver {
            DbDriver::Oracle => !on_update && matches!(action, "CASCADE" | "SET NULL"),
            DbDriver::Mssql => action != "RESTRICT",
            _ => true,
        };
        if let Some(a) = fk.on_delete.as_deref().filter(|a| allowed(a, false)) {
            sql.push_str(&format!(" ON DELETE {a}"));
        }
        if let Some(a) = fk.on_update.as_deref().filter(|a| allowed(a, true)) {
            sql.push_str(&format!(" ON UPDATE {a}"));
        }
        sql
    }

    fn pk_clause(&self, table: &str, pk: &PrimaryKey) -> String {
        let cols = self.cols(&pk.columns);
        match (self.driver, &pk.name) {
            (DbDriver::Mysql | DbDriver::Sqlite, _) => format!("PRIMARY KEY ({cols})"),
            (_, Some(name)) => format!("CONSTRAINT {} PRIMARY KEY ({cols})", self.q(name)),
            (DbDriver::Mssql, None) => format!("CONSTRAINT {} PRIMARY KEY ({cols})", self.q(&format!("PK_{table}"))),
            (_, None) => format!("PRIMARY KEY ({cols})"),
        }
    }

    /// SQLite names its unnamed checks after their text (see introspection).
    fn check_clause(&self, c: &Check) -> String {
        let expr = strip_parens(&c.expression);
        if c.name.is_empty() || (self.driver == DbDriver::Sqlite && c.name.starts_with("CHECK")) {
            format!("CHECK ({expr})")
        } else {
            format!("CONSTRAINT {} CHECK ({expr})", self.q(&c.name))
        }
    }

    /// `CREATE TABLE` with its columns, primary key and checks. SQLite cannot
    /// add constraints later: its foreign keys and unique constraints go inline.
    fn create_table(&self, table: &Table, as_name: &str) -> String {
        let mut defs: Vec<String> = Vec::new();
        let sqlite_inline_pk = self.driver == DbDriver::Sqlite
            && table.primary_key.as_ref().is_some_and(|pk| pk.columns.len() == 1)
            && table.columns.iter().any(|c| c.auto_increment.is_some());
        for col in &table.columns {
            if sqlite_inline_pk && col.auto_increment.is_some() {
                defs.push(format!("{} {} PRIMARY KEY AUTOINCREMENT", self.q(&col.name), col.data_type));
            } else {
                defs.push(self.column_def(col));
            }
        }
        if let Some(pk) = table.primary_key.as_ref().filter(|_| !sqlite_inline_pk) {
            defs.push(self.pk_clause(&table.name, pk));
        }
        if self.driver == DbDriver::Sqlite {
            for idx in table.indexes.iter().filter(|i| i.constraint) {
                defs.push(format!("UNIQUE ({})", self.cols(&idx.columns)));
            }
            for fk in &table.foreign_keys {
                defs.push(self.fk_clause(fk));
            }
        }
        for c in &table.checks {
            defs.push(self.check_clause(c));
        }
        let comment = match (&table.comment, self.driver) {
            (Some(c), DbDriver::Mysql) if !c.is_empty() => format!(" COMMENT = {}", self.lit(c)),
            _ => String::new(),
        };
        format!("CREATE TABLE {} (\n  {}\n){comment}", self.obj(as_name), defs.join(",\n  "))
    }

    fn create_index(&self, table: &str, idx: &Index) -> String {
        let t = self.obj(table);
        let cols = self.index_cols(idx);
        if self.driver == DbDriver::Sqlite {
            if let Some(def) = &idx.definition {
                return def.trim().trim_end_matches(';').to_string();
            }
        }
        if idx.constraint && !matches!(self.driver, DbDriver::Mysql | DbDriver::Sqlite) {
            return format!("ALTER TABLE {t} ADD CONSTRAINT {} UNIQUE ({cols})", self.q(&idx.name));
        }
        let unique = if idx.unique { "UNIQUE " } else { "" };
        let predicate = idx.predicate.as_ref().map(|p| format!(" WHERE {p}")).unwrap_or_default();
        match self.driver {
            DbDriver::Postgresql => {
                let using = idx.method.as_ref().map(|m| format!(" USING {m}")).unwrap_or_default();
                format!("CREATE {unique}INDEX {} ON {t}{using} ({cols}){predicate}", self.q(&idx.name))
            }
            DbDriver::Mysql => {
                let kind = match idx.method.as_deref() {
                    Some(m @ ("FULLTEXT" | "SPATIAL")) => format!("{m} "),
                    _ => unique.to_string(),
                };
                format!("CREATE {kind}INDEX {} ON {t} ({cols})", self.q(&idx.name))
            }
            DbDriver::Mssql => {
                let clustered = idx.method.as_ref().map(|m| format!("{m} ")).unwrap_or_default();
                format!("CREATE {unique}{clustered}INDEX {} ON {t} ({cols}){predicate}", self.q(&idx.name))
            }
            DbDriver::Oracle => format!("CREATE {unique}INDEX {} ON {t} ({cols})", self.obj(&idx.name)),
            _ => format!("CREATE {unique}INDEX {} ON {t} ({cols})", self.q(&idx.name)),
        }
    }

    fn drop_index(&self, table: &str, idx: &Index) -> String {
        let t = self.obj(table);
        if idx.constraint && !matches!(self.driver, DbDriver::Mysql | DbDriver::Sqlite) {
            return format!("ALTER TABLE {t} DROP CONSTRAINT {}", self.q(&idx.name));
        }
        match self.driver {
            DbDriver::Postgresql | DbDriver::Oracle => format!("DROP INDEX {}", self.obj(&idx.name)),
            DbDriver::Mysql | DbDriver::Mssql => format!("DROP INDEX {} ON {t}", self.q(&idx.name)),
            _ => format!("DROP INDEX {}", self.q(&idx.name)),
        }
    }

    fn add_fk(&self, table: &str, fk: &ForeignKey) -> String {
        format!("ALTER TABLE {} ADD CONSTRAINT {} {}", self.obj(table), self.q(&fk.name), self.fk_clause(fk))
    }

    fn drop_fk(&self, table: &str, fk: &ForeignKey) -> String {
        let keyword = if self.driver == DbDriver::Mysql { "FOREIGN KEY" } else { "CONSTRAINT" };
        format!("ALTER TABLE {} DROP {keyword} {}", self.obj(table), self.q(&fk.name))
    }

    fn add_check(&self, table: &str, c: &Check) -> String {
        format!("ALTER TABLE {} ADD {}", self.obj(table), self.check_clause(c))
    }

    fn drop_check(&self, table: &str, c: &Check) -> String {
        format!("ALTER TABLE {} DROP CONSTRAINT {}", self.obj(table), self.q(&c.name))
    }

    fn add_pk(&self, table: &str, pk: &PrimaryKey) -> String {
        format!("ALTER TABLE {} ADD {}", self.obj(table), self.pk_clause(table, pk))
    }

    fn drop_pk(&self, table: &str, pk: &PrimaryKey) -> String {
        match (&pk.name, self.driver) {
            (_, DbDriver::Mysql) => format!("ALTER TABLE {} DROP PRIMARY KEY", self.obj(table)),
            (Some(name), _) => format!("ALTER TABLE {} DROP CONSTRAINT {}", self.obj(table), self.q(name)),
            (None, _) => format!("ALTER TABLE {} DROP PRIMARY KEY", self.obj(table)),
        }
    }

    fn add_column(&self, table: &str, col: &Column) -> String {
        let t = self.obj(table);
        match self.driver {
            DbDriver::Mssql => format!("ALTER TABLE {t} ADD {}", self.column_def(col)),
            DbDriver::Oracle => format!("ALTER TABLE {t} ADD ({})", self.column_def(col)),
            _ => format!("ALTER TABLE {t} ADD COLUMN {}", self.column_def(col)),
        }
    }

    fn drop_column_sql(&self, table: &str, col: &str) -> String {
        format!("ALTER TABLE {} DROP COLUMN {}", self.obj(table), self.q(col))
    }

    /// `COMMENT ON` (PostgreSQL, Oracle) / `ALTER TABLE … COMMENT` (MySQL).
    fn table_comment(&self, table: &str, comment: Option<&str>) -> Option<String> {
        let c = comment.unwrap_or("");
        match self.driver {
            DbDriver::Postgresql if c.is_empty() => Some(format!("COMMENT ON TABLE {} IS NULL", self.obj(table))),
            DbDriver::Postgresql | DbDriver::Oracle => Some(format!("COMMENT ON TABLE {} IS {}", self.obj(table), self.lit(c))),
            DbDriver::Mysql => Some(format!("ALTER TABLE {} COMMENT = {}", self.obj(table), self.lit(c))),
            _ => None,
        }
    }

    /// Column comments outside the column definition (PostgreSQL, Oracle).
    fn column_comment(&self, table: &str, col: &str, comment: Option<&str>) -> Option<String> {
        let c = comment.unwrap_or("");
        let target = format!("{}.{}", self.obj(table), self.q(col));
        match self.driver {
            DbDriver::Postgresql if c.is_empty() => Some(format!("COMMENT ON COLUMN {target} IS NULL")),
            DbDriver::Postgresql | DbDriver::Oracle => Some(format!("COMMENT ON COLUMN {target} IS {}", self.lit(c))),
            _ => None,
        }
    }

    fn drop_view(&self, v: &View) -> String {
        let kind = if v.materialized { "MATERIALIZED VIEW" } else { "VIEW" };
        match self.driver {
            DbDriver::Oracle => format!("DROP {kind} {}", self.obj(&v.name)),
            _ => format!("DROP {kind} IF EXISTS {}", self.obj(&v.name)),
        }
    }

    fn create_view(&self, v: &View) -> String {
        let def = v.definition.trim().trim_end_matches(';').trim_end().to_string();
        if v.full_statement {
            return match self.driver {
                // CREATE VIEW must start a T-SQL batch: run it through EXEC,
                // the view named in the target schema.
                DbDriver::Mssql => {
                    let schema = self.q(&self.schema);
                    let def = MSSQL_VIEW_NAME.replace(&def, |c: &regex::Captures| format!("{}{schema}.{}{}", &c[1], &c[2], &c[3]));
                    format!("EXEC(N'{}')", def.replace('\'', "''"))
                }
                _ => def,
            };
        }
        match self.driver {
            DbDriver::Postgresql if v.materialized => format!("CREATE MATERIALIZED VIEW {} AS\n{def}", self.obj(&v.name)),
            DbDriver::Postgresql => format!("CREATE VIEW {} AS\n{def}", self.obj(&v.name)),
            _ => format!("CREATE OR REPLACE VIEW {} AS\n{def}", self.obj(&v.name)),
        }
    }

    fn create_enum(&self, e: &EnumType) -> String {
        let values: Vec<String> = e.values.iter().map(|v| self.lit(v)).collect();
        format!("CREATE TYPE {} AS ENUM ({})", self.obj(&e.name), values.join(", "))
    }

    fn sequence_options(&self, s: &Sequence, with_start: bool) -> String {
        let mut sql = String::new();
        if let Some(t) = &s.data_type {
            sql.push_str(&format!(" AS {t}"));
        }
        if let Some(i) = s.increment {
            sql.push_str(&format!(" INCREMENT BY {i}"));
        }
        if let Some(m) = s.min_value {
            sql.push_str(&format!(" MINVALUE {m}"));
        }
        if let Some(m) = s.max_value {
            sql.push_str(&format!(" MAXVALUE {m}"));
        }
        if with_start {
            if let Some(st) = s.start {
                sql.push_str(&format!(" START WITH {st}"));
            }
        }
        sql.push_str(if s.cycle { " CYCLE" } else { " NO CYCLE" });
        sql
    }

    /// The statements that turn the target column into the source one
    /// (columns to recreate are handled by the caller).
    fn alter_column(&mut self, table: &str, c: &ColumnDiff) {
        let (Some(s), Some(t)) = (&c.source, &c.target) else { return };
        let tbl = self.obj(table);
        let name = self.q(&s.name);
        let both_generated = s.generated.is_some() && t.generated.is_some();
        let has = |k: &str| c.changes.contains(&k);
        let (type_risk, using) = if has("type") { type_change(self.driver, &s.name, &t.data_type, &s.data_type) } else { (None, false) };
        let null_risk = (has("nullable") && !s.nullable)
            .then(|| Risk::warning(format!("Passage de {} en NOT NULL : échoue si des lignes existantes contiennent NULL.", s.name)));
        match self.driver {
            DbDriver::Postgresql => {
                if has("type") {
                    let ty = &s.data_type;
                    let using = if using { format!(" USING {name}::{ty}") } else { String::new() };
                    self.stmt("alter_column", table, format!("ALTER TABLE {tbl} ALTER COLUMN {name} TYPE {ty}{using}"), type_risk);
                }
                if has("nullable") {
                    let what = if s.nullable { "DROP NOT NULL" } else { "SET NOT NULL" };
                    self.stmt("alter_column", table, format!("ALTER TABLE {tbl} ALTER COLUMN {name} {what}"), null_risk);
                }
                if has("autoIncrement") {
                    match (s.auto_increment.as_deref(), t.auto_increment.as_deref()) {
                        (Some("serial"), None) => self.note(format!("{}: auto-increment (serial) to add by hand", s.name)),
                        (Some(kind), None) => {
                            let gen = if kind == "always" { "ALWAYS" } else { "BY DEFAULT" };
                            self.stmt("alter_column", table, format!("ALTER TABLE {tbl} ALTER COLUMN {name} ADD GENERATED {gen} AS IDENTITY"), None);
                        }
                        (None, Some("serial")) => self.stmt("alter_column", table, format!("ALTER TABLE {tbl} ALTER COLUMN {name} DROP DEFAULT"), None),
                        (None, Some(_)) => {
                            self.stmt("alter_column", table, format!("ALTER TABLE {tbl} ALTER COLUMN {name} DROP IDENTITY IF EXISTS"), None)
                        }
                        _ => {}
                    }
                }
                if has("default") && s.auto_increment.is_none() && s.generated.is_none() {
                    match self.default_sql(s) {
                        Some(d) => self.stmt("alter_column", table, format!("ALTER TABLE {tbl} ALTER COLUMN {name} SET DEFAULT {d}"), None),
                        None => self.stmt("alter_column", table, format!("ALTER TABLE {tbl} ALTER COLUMN {name} DROP DEFAULT"), None),
                    }
                }
                if has("comment") {
                    if let Some(sql) = self.column_comment(table, &s.name, s.comment.as_deref()) {
                        self.stmt("comment", table, sql, None);
                    }
                }
            }
            DbDriver::Mysql => {
                let def = self.column_def(s);
                self.stmt("alter_column", table, format!("ALTER TABLE {tbl} MODIFY COLUMN {def}"), Risk::merge(type_risk, null_risk));
            }
            DbDriver::Mssql => {
                if both_generated {
                    return;
                }
                let rebind = has("default") || has("type");
                if rebind {
                    if let Some(df) = &t.default_name {
                        self.stmt("alter_column", table, format!("ALTER TABLE {tbl} DROP CONSTRAINT {}", self.q(df)), None);
                    }
                }
                if has("type") || has("nullable") {
                    let null = if s.nullable { "NULL" } else { "NOT NULL" };
                    let risk = Risk::merge(type_risk, null_risk);
                    self.stmt("alter_column", table, format!("ALTER TABLE {tbl} ALTER COLUMN {name} {} {null}", s.data_type), risk);
                }
                if rebind && (has("default") || t.default_name.is_some()) {
                    if let Some(d) = self.default_sql(s) {
                        self.stmt("alter_column", table, format!("ALTER TABLE {tbl} ADD DEFAULT {d} FOR {name}"), None);
                    }
                }
                if has("autoIncrement") {
                    self.note(format!("{}: IDENTITY cannot be altered; rebuild the column by hand", s.name));
                }
            }
            DbDriver::Oracle => {
                if both_generated {
                    return;
                }
                if has("type") {
                    self.stmt("alter_column", table, format!("ALTER TABLE {tbl} MODIFY ({name} {})", s.data_type), type_risk);
                }
                if has("default") {
                    let d = self.default_sql(s).unwrap_or_else(|| "NULL".into());
                    self.stmt("alter_column", table, format!("ALTER TABLE {tbl} MODIFY ({name} DEFAULT {d})"), None);
                }
                if has("nullable") {
                    let null = if s.nullable { "NULL" } else { "NOT NULL" };
                    self.stmt("alter_column", table, format!("ALTER TABLE {tbl} MODIFY ({name} {null})"), null_risk);
                }
                if has("autoIncrement") {
                    self.note(format!("{}: identity change to make by hand", s.name));
                }
                if has("comment") {
                    if let Some(sql) = self.column_comment(table, &s.name, s.comment.as_deref()) {
                        self.stmt("comment", table, sql, None);
                    }
                }
            }
            _ => {}
        }
    }
}

fn changed<T>(items: &[ItemDiff<T>], status: Status) -> impl Iterator<Item = &ItemDiff<T>> {
    items.iter().filter(move |i| i.status == status)
}

/// SQLite can only add plain columns: anything else rebuilds the table.
fn sqlite_needs_rebuild(t: &TableDiff) -> bool {
    t.columns.iter().any(|c| match c.status {
        Status::Modified => c.changes.iter().any(|k| *k != "comment"),
        Status::Removed => true,
        Status::Added => c.source.as_ref().is_some_and(|s| {
            !s.nullable && s.default.is_none() && s.generated.is_none() || s.auto_increment.is_some() || s.generated.as_ref().is_some_and(|g| g.stored)
        }),
        Status::Identical => false,
    }) || t.primary_key.as_ref().is_some_and(|p| p.status != Status::Identical)
        || t.foreign_keys.iter().any(|f| f.status != Status::Identical)
        || t.checks.iter().any(|c| c.status != Status::Identical)
        || t.indexes.iter().any(|i| i.status != Status::Identical && i.source.as_ref().or(i.target.as_ref()).is_some_and(|x| x.constraint))
}

/// The SQLite rebuild: a new table with the source definition (plus the
/// target-only columns when they are kept), the rows copied, the old table
/// replaced, its indexes recreated.
fn sqlite_rebuild(out: &mut Out, td: &TableDiff, source: &Table, target: &Table) {
    let mut new_table = source.clone();
    let mut lost: Vec<String> = Vec::new();
    if !out.include_drops {
        for c in td.columns.iter().filter(|c| c.status == Status::Removed) {
            if let Some(t) = &c.target {
                // Kept columns must accept the rows that do not set them.
                let mut col = t.clone();
                if !col.nullable && col.default.is_none() {
                    col.nullable = true;
                }
                new_table.columns.push(col);
            }
        }
        for i in changed(&td.indexes, Status::Removed) {
            if let Some(idx) = &i.target {
                new_table.indexes.push(idx.clone());
            }
        }
    } else {
        lost = td.columns.iter().filter(|c| c.status == Status::Removed).map(|c| c.name.clone()).collect();
    }
    let tmp = format!("{}__dblumi_new", source.name);
    let copy: Vec<String> = new_table
        .columns
        .iter()
        .filter(|c| c.generated.is_none() && target.column(&c.name).is_some_and(|t| t.generated.is_none()))
        .map(|c| c.name.clone())
        .collect();
    if td.columns.iter().any(|c| c.status == Status::Removed) {
        if out.include_drops {
            out.note(format!("Rebuild of {}: the columns only in the target are dropped", source.name));
        } else {
            out.note(format!("Rebuild of {}: the columns only in the target are kept", source.name));
        }
    } else {
        out.note(format!("Rebuild of {} (SQLite cannot alter columns or constraints)", source.name));
    }
    let name = source.name.as_str();
    let create = out.create_table(&new_table, &tmp);
    out.stmt("rebuild_table", name, create, None);
    let cols = out.cols(&copy);
    let insert = format!("INSERT INTO {} ({cols}) SELECT {cols} FROM {}", out.q(&tmp), out.q(name));
    out.stmt("rebuild_table", name, insert, None);
    let mut message = format!(
        "Reconstruction de la table {name} (SQLite) : les lignes sont copiées dans une nouvelle table puis l'ancienne est supprimée ; une contrainte non respectée par les données fait échouer la copie."
    );
    if !lost.is_empty() {
        message.push_str(&format!(" Les colonnes {} et leurs données sont perdues.", lost.join(", ")));
    }
    let drop = format!("DROP TABLE {}", out.q(name));
    out.stmt("rebuild_table", name, drop, Some(Risk::danger(message)));
    let rename = format!("ALTER TABLE {} RENAME TO {}", out.q(&tmp), out.q(name));
    out.stmt("rebuild_table", name, rename, None);
    for idx in new_table.indexes.iter().filter(|i| !i.constraint) {
        let sql = out.create_index(name, idx);
        out.stmt("add_index", name, sql, None);
    }
}

/// Orders `items` so that each comes after those it depends on (`deps(a, b)`:
/// `a` needs `b`); cycles keep their original order.
pub(crate) fn topo<T: Copy>(items: Vec<T>, deps: impl Fn(T, T) -> bool) -> Vec<T> {
    let mut left = items;
    let mut out = Vec::new();
    while !left.is_empty() {
        let pos = (0..left.len()).find(|&i| !(0..left.len()).any(|j| j != i && deps(left[i], left[j]))).unwrap_or(0);
        out.push(left.remove(pos));
    }
    out
}

fn index_uses(idx: &Index, col: &str) -> bool {
    if idx.raw || idx.definition.is_some() {
        idx.columns.iter().chain(idx.definition.iter()).any(|c| mentions(c, col)) || idx.predicate.as_deref().is_some_and(|p| mentions(p, col))
    } else {
        idx.columns.iter().any(|c| c == col) || idx.predicate.as_deref().is_some_and(|p| mentions(p, col))
    }
}

fn same_columns(a: &[String], b: &[String]) -> bool {
    a.len() == b.len() && a.iter().all(|x| b.contains(x))
}

const INDEX_INFO_PG: &str =
    "Création d'index sur une table existante : bloque les écritures pendant la construction. Sur une grosse table, préférez CREATE INDEX CONCURRENTLY (hors transaction).";
const INDEX_INFO: &str = "Création d'index sur une table existante : peut être longue et verrouiller la table.";

/// The migration for `diff` (computed from `source` and `target`), on the
/// target's schema `target.schema`. `source` should already be
/// [retargeted](Snapshot::retargeted).
pub fn generate(driver: DbDriver, source: &Snapshot, target: &Snapshot, diff: &SchemaDiff, options: &ScriptOptions) -> Migration {
    let mut out = Out { driver, schema: target.schema.clone(), include_drops: options.include_drops, b: ScriptBuilder::new(), pending: None };
    let selected = |name: &str| {
        options.objects.as_ref().is_none_or(|o| o.iter().any(|x| x == name || x.strip_prefix(&format!("{}.", target.schema)) == Some(name)))
    };
    let sqlite = driver == DbDriver::Sqlite;
    let tables: Vec<&TableDiff> = diff.tables.iter().filter(|t| t.is_changed() && selected(&t.name)).collect();
    let modified: Vec<&TableDiff> = tables.iter().copied().filter(|t| t.status == Status::Modified).collect();
    let rebuilt: HashSet<&str> =
        if sqlite { modified.iter().filter(|t| sqlite_needs_rebuild(t)).map(|t| t.name.as_str()).collect() } else { HashSet::new() };
    let altered: Vec<&TableDiff> = modified.iter().copied().filter(|t| !rebuilt.contains(t.name.as_str())).collect();
    let added: Vec<&Table> = tables.iter().filter(|t| t.status == Status::Added).filter_map(|t| source.table(&t.name)).collect();
    let removed: Vec<&Table> = tables.iter().filter(|t| t.status == Status::Removed).filter_map(|t| target.table(&t.name)).collect();

    // Columns changed in place (`retyped`), dropped and added again
    // (`recreated`) or dropped: what depends on them must move out of the way.
    let mut retyped: HashMap<&str, HashSet<&str>> = HashMap::new();
    let mut recreated: HashMap<&str, HashSet<&str>> = HashMap::new();
    let mut dropped: HashMap<&str, HashSet<&str>> = HashMap::new();
    for td in &altered {
        for c in &td.columns {
            match (c.status, &c.source, &c.target) {
                (Status::Modified, Some(s), Some(t)) if recreate_column(driver, s, t) => {
                    recreated.entry(td.name.as_str()).or_default().insert(c.name.as_str());
                }
                (Status::Modified, Some(s), Some(t))
                    if c.changes.contains(&"type") && !(s.generated.is_some() && t.generated.is_some() && driver == DbDriver::Mssql) =>
                {
                    retyped.entry(td.name.as_str()).or_default().insert(c.name.as_str());
                }
                (Status::Removed, _, _) if options.include_drops => {
                    dropped.entry(td.name.as_str()).or_default().insert(c.name.as_str());
                }
                _ => {}
            }
        }
    }
    let in_set = |m: &HashMap<&str, HashSet<&str>>, t: &str, c: &str| m.get(t).is_some_and(|s| s.contains(c));
    let touched = |t: &str, c: &str| rebuilt.contains(t) || in_set(&retyped, t, c) || in_set(&recreated, t, c) || in_set(&dropped, t, c);
    let table_touched = |t: &str| rebuilt.contains(t) || retyped.contains_key(t) || recreated.contains_key(t) || dropped.contains_key(t);
    // What must be dropped then recreated because of a column: SQL Server
    // refuses to alter a column used by an index or a constraint; dropping a
    // column drops its indexes everywhere.
    let blocks = |t: &str, c: &str| in_set(&recreated, t, c) || (driver == DbDriver::Mssql && touched(t, c));

    // ── Views to drop (and recreate) ──
    let selected_views: Vec<&crate::diff::ViewDiff> = diff.views.iter().filter(|v| v.status != Status::Identical && selected(&v.name)).collect();
    let mut view_drop: Vec<&View> = Vec::new();
    let mut view_drop_commented: Vec<&View> = Vec::new();
    for v in &selected_views {
        if let Some(view) = target.views.iter().find(|x| x.name == v.name) {
            match v.status {
                Status::Modified => view_drop.push(view),
                Status::Removed if options.include_drops => view_drop.push(view),
                Status::Removed => view_drop_commented.push(view),
                _ => {}
            }
        }
    }
    let mut dependents: Vec<&View> = Vec::new();
    if matches!(driver, DbDriver::Postgresql | DbDriver::Sqlite) {
        let touched_tables: Vec<&str> = altered.iter().map(|t| t.name.as_str()).chain(rebuilt.iter().copied()).filter(|t| table_touched(t)).collect();
        loop {
            let found: Vec<&View> = target
                .views
                .iter()
                .filter(|v| !view_drop.iter().any(|d| d.name == v.name))
                .filter(|v| {
                    touched_tables.iter().any(|t| mentions(&v.definition, t)) || view_drop.iter().any(|d| d.name != v.name && mentions(&v.definition, &d.name))
                })
                .collect();
            if found.is_empty() {
                break;
            }
            for v in found {
                view_drop_commented.retain(|c| c.name != v.name);
                view_drop.push(v);
                dependents.push(v);
            }
        }
    }
    // Recreated: the source definition of the selected views, the target one
    // of the dependents kept as they are.
    let mut view_create: Vec<&View> = Vec::new();
    for v in &selected_views {
        if matches!(v.status, Status::Added | Status::Modified) {
            if let Some(view) = source.views.iter().find(|x| x.name == v.name) {
                view_create.push(view);
            }
        }
    }
    for v in &dependents {
        let is_selected_change = selected_views.iter().any(|s| s.name == v.name && s.status != Status::Removed);
        let removed_for_good = selected_views.iter().any(|s| s.name == v.name && s.status == Status::Removed) && options.include_drops;
        if !is_selected_change && !removed_for_good {
            view_create.push(v);
        }
    }

    // ── Indexes, checks and primary keys of the altered tables ──
    let mut idx_drop: Vec<(&str, &Index, bool)> = Vec::new();
    let mut idx_add: Vec<(&str, &Index, Option<Risk>)> = Vec::new();
    let mut chk_drop: Vec<(&str, &Check, bool)> = Vec::new();
    let mut chk_add: Vec<(&str, &Check, Option<Risk>)> = Vec::new();
    let mut pk_drop: Vec<(&str, &PrimaryKey, bool)> = Vec::new();
    let mut pk_add: Vec<(&str, &PrimaryKey, Option<Risk>)> = Vec::new();
    let index_risk = |idx: &Index| {
        if idx.unique || idx.constraint {
            Some(Risk::warning("Index ou contrainte unique sur une table existante : échoue si des doublons existent."))
        } else if driver == DbDriver::Postgresql {
            Some(Risk::info(INDEX_INFO_PG))
        } else {
            Some(Risk::info(INDEX_INFO))
        }
    };
    let check_risk = || Some(Risk::warning("Contrainte CHECK ajoutée sur une table existante : échoue si des lignes ne la respectent pas."));
    let pk_risk = || Some(Risk::warning("Clé primaire ajoutée sur une table existante : échoue si des doublons ou des NULL existent."));
    for td in &altered {
        let t = td.name.as_str();
        let col_blocks = |cols: &[String]| cols.iter().any(|c| blocks(t, c));
        for i in &td.indexes {
            let dep = |idx: &Index| td.columns.iter().any(|c| blocks(t, &c.name) && index_uses(idx, &c.name));
            match (i.status, &i.source, &i.target) {
                (Status::Modified, Some(s), Some(x)) => {
                    idx_drop.push((t, x, false));
                    idx_add.push((t, s, index_risk(s)));
                }
                (Status::Removed, _, Some(x)) if dep(x) && !options.include_drops => {
                    idx_drop.push((t, x, false));
                    idx_add.push((t, x, None));
                }
                (Status::Removed, _, Some(x)) => idx_drop.push((t, x, !options.include_drops)),
                (Status::Added, Some(s), _) => idx_add.push((t, s, index_risk(s))),
                (Status::Identical, Some(s), Some(x)) if dep(x) => {
                    idx_drop.push((t, x, false));
                    idx_add.push((t, s, None));
                }
                _ => {}
            }
        }
        for c in &td.checks {
            let dep = |k: &Check| td.columns.iter().any(|c| blocks(t, &c.name) && mentions(&k.expression, &c.name));
            match (c.status, &c.source, &c.target) {
                (Status::Modified, Some(s), Some(x)) => {
                    chk_drop.push((t, x, false));
                    chk_add.push((t, s, check_risk()));
                }
                (Status::Removed, _, Some(x)) if dep(x) && !options.include_drops => {
                    chk_drop.push((t, x, false));
                    chk_add.push((t, x, None));
                }
                (Status::Removed, _, Some(x)) => chk_drop.push((t, x, !options.include_drops)),
                (Status::Added, Some(s), _) => chk_add.push((t, s, check_risk())),
                (Status::Identical, Some(s), Some(x)) if dep(x) => {
                    chk_drop.push((t, x, false));
                    chk_add.push((t, s, None));
                }
                _ => {}
            }
        }
        if let Some(p) = &td.primary_key {
            match (p.status, &p.source, &p.target) {
                (Status::Modified, Some(s), Some(x)) => {
                    pk_drop.push((t, x, false));
                    pk_add.push((t, s, pk_risk()));
                }
                (Status::Removed, _, Some(x)) if col_blocks(&x.columns) && !options.include_drops => {
                    pk_drop.push((t, x, false));
                    pk_add.push((t, x, None));
                }
                (Status::Removed, _, Some(x)) => pk_drop.push((t, x, !options.include_drops)),
                (Status::Added, Some(s), _) => pk_add.push((t, s, pk_risk())),
                (Status::Identical, Some(s), Some(x)) if col_blocks(&x.columns) => {
                    pk_drop.push((t, x, false));
                    pk_add.push((t, s, None));
                }
                _ => {}
            }
        }
    }

    // ── Foreign keys (inline on SQLite) ──
    let mut fk_drop: Vec<(&str, &ForeignKey, bool)> = Vec::new();
    let mut fk_add: Vec<(&str, &ForeignKey, Option<Risk>)> = Vec::new();
    if !sqlite {
        // A referenced key dropped (and recreated): its foreign keys go first.
        let key_dropped = |table: &str, cols: &[String]| {
            pk_drop.iter().any(|(t, pk, commented)| !commented && *t == table && same_columns(&pk.columns, cols))
                || idx_drop.iter().any(|(t, idx, commented)| !commented && *t == table && idx.unique && same_columns(&idx.columns, cols))
        };
        // MySQL refuses to drop the index a foreign key uses.
        let own_index_dropped = |table: &str, cols: &[String]| {
            driver == DbDriver::Mysql
                && idx_drop.iter().any(|(t, idx, commented)| !commented && *t == table && idx.columns.len() >= cols.len() && idx.columns[..cols.len()] == *cols)
        };
        let fk_dep = |table: &str, fk: &ForeignKey| {
            fk.columns.iter().any(|c| touched(table, c))
                || own_index_dropped(table, &fk.columns)
                || fk.ref_schema.is_none() && (fk.ref_columns.iter().any(|c| touched(&fk.ref_table, c)) || key_dropped(&fk.ref_table, &fk.ref_columns))
        };
        let fk_risk = || Some(Risk::warning("Clé étrangère ajoutée sur une table existante : échoue si des lignes n'ont pas de parent."));
        for t in &target.tables {
            if removed.iter().any(|r| r.name == t.name) {
                continue;
            }
            let td = altered.iter().find(|d| d.name == t.name);
            for fk in &t.foreign_keys {
                let status = td.and_then(|d| d.foreign_keys.iter().find(|f| f.target.as_ref() == Some(fk)));
                let dep = fk_dep(&t.name, fk);
                match status.map(|s| (s.status, s.source.as_ref())) {
                    Some((Status::Modified, Some(s))) => {
                        fk_drop.push((&t.name, fk, false));
                        fk_add.push((&t.name, s, fk_risk()));
                    }
                    Some((Status::Removed, _)) if dep && !options.include_drops => {
                        fk_drop.push((&t.name, fk, false));
                        fk_add.push((&t.name, fk, None));
                    }
                    Some((Status::Removed, _)) => fk_drop.push((&t.name, fk, !options.include_drops)),
                    _ if dep => {
                        fk_drop.push((&t.name, fk, false));
                        fk_add.push((&t.name, fk, None));
                    }
                    _ => {}
                }
            }
        }
        for td in &altered {
            for f in changed(&td.foreign_keys, Status::Added) {
                if let Some(s) = &f.source {
                    fk_add.push((&td.name, s, fk_risk()));
                }
            }
        }
        for t in &added {
            for fk in &t.foreign_keys {
                fk_add.push((&t.name, fk, None));
            }
        }
    }

    // ── The script ──
    let pragma = sqlite && (!rebuilt.is_empty() || (!removed.is_empty() && options.include_drops));
    if pragma {
        out.stmt("pragma", "", "PRAGMA foreign_keys = OFF".into(), None);
    }

    // 1. Views out of the way, those depending on others first.
    out.section("Views");
    let drop_order = topo(view_drop.iter().chain(view_drop_commented.iter()).copied().collect(), |a: &View, b: &View| {
        mentions(&b.definition, &a.name)
    });
    for v in drop_order {
        let sql = out.drop_view(v);
        let risk = v.materialized.then(|| Risk::info(format!("La vue matérialisée {} sera recréée et recalculée.", v.name)));
        if view_drop.iter().any(|d| d.name == v.name) {
            out.stmt("drop_view", &v.name, sql, risk);
        } else {
            out.drop_stmt("drop_view", &v.name, sql, risk);
        }
    }

    // 2. Foreign keys, indexes, checks and primary keys that change, go away
    //    or stand in the way.
    out.section("Foreign keys and indexes to drop");
    for (t, fk, commented) in &fk_drop {
        let sql = out.drop_fk(t, fk);
        out.emit("drop_fk", t, sql, *commented, None);
    }
    for (t, idx, commented) in &idx_drop {
        let sql = out.drop_index(t, idx);
        let kind = if idx.constraint { "drop_unique" } else { "drop_index" };
        out.emit(kind, t, sql, *commented, None);
    }
    for (t, c, commented) in &chk_drop {
        let sql = out.drop_check(t, c);
        out.emit("drop_check", t, sql, *commented, None);
    }
    for (t, pk, commented) in &pk_drop {
        let sql = out.drop_pk(t, pk);
        out.emit("drop_pk", t, sql, *commented, None);
    }

    // 3. Tables only in the target, children first.
    out.section("Tables only in the target");
    let removed_order = topo(removed.clone(), |a: &Table, b: &Table| {
        b.foreign_keys.iter().any(|f| f.ref_schema.is_none() && f.ref_table == a.name && b.name != a.name)
    });
    for t in removed_order {
        let sql = format!("DROP TABLE {}", out.obj(&t.name));
        out.drop_stmt("drop_table", &t.name, sql, Some(Risk::danger(format!("Supprime la table {} et toutes ses données.", t.name))));
    }

    // 4. Types and sequences (PostgreSQL).
    out.section("Types and sequences");
    for e in diff.enums.iter().filter(|e| selected(&e.name)) {
        match (e.status, &e.source, &e.target) {
            (Status::Added, Some(s), _) => {
                let sql = out.create_enum(s);
                out.stmt("create_type", &s.name, sql, None);
            }
            (Status::Modified, Some(s), Some(t)) => {
                let kept: Vec<&String> = s.values.iter().filter(|v| t.values.contains(v)).collect();
                let order: Vec<&String> = t.values.iter().filter(|v| s.values.contains(v)).collect();
                if kept != order || t.values.iter().any(|v| !s.values.contains(v)) {
                    out.note(format!(
                        "Type {}: values removed or reordered ({} → {}) cannot be altered; recreate the type by hand",
                        s.name,
                        t.values.join(", "),
                        s.values.join(", ")
                    ));
                }
                for (i, v) in s.values.iter().enumerate() {
                    if t.values.contains(v) {
                        continue;
                    }
                    let position = if i > 0 {
                        format!(" AFTER {}", out.lit(&s.values[i - 1]))
                    } else {
                        s.values.iter().find(|x| t.values.contains(x)).map(|x| format!(" BEFORE {}", out.lit(x))).unwrap_or_default()
                    };
                    let sql = format!("ALTER TYPE {} ADD VALUE {}{position}", out.obj(&s.name), out.lit(v));
                    let risk = Risk::info("Nouvelle valeur d'enum : elle n'est utilisable qu'après la validation de la transaction (PostgreSQL < 12 refuse ADD VALUE dans une transaction).");
                    out.stmt("alter_type", &s.name, sql, Some(risk));
                }
            }
            _ => {}
        }
    }
    for q in diff.sequences.iter().filter(|q| selected(&q.name)) {
        match (q.status, &q.source, &q.target) {
            (Status::Added, Some(s), _) => {
                let sql = format!("CREATE SEQUENCE {}{}", out.obj(&s.name), out.sequence_options(s, true));
                out.stmt("create_sequence", &s.name, sql, None);
            }
            (Status::Modified, Some(s), _) => {
                let sql = format!("ALTER SEQUENCE {}{}", out.obj(&s.name), out.sequence_options(s, false));
                out.stmt("alter_sequence", &s.name, sql, None);
            }
            _ => {}
        }
    }

    // 5. New tables.
    out.section("New tables");
    for t in &added {
        let sql = out.create_table(t, &t.name);
        out.stmt("create_table", &t.name, sql, None);
        if driver != DbDriver::Mysql {
            if let Some(sql) = t.comment.as_deref().and_then(|c| out.table_comment(&t.name, Some(c))) {
                out.stmt("comment", &t.name, sql, None);
            }
        }
        for c in t.columns.iter().filter(|c| c.comment.is_some()) {
            if let Some(sql) = out.column_comment(&t.name, &c.name, c.comment.as_deref()) {
                out.stmt("comment", &t.name, sql, None);
            }
        }
    }

    // 6. Changed tables.
    for td in &modified {
        let (Some(s), Some(t)) = (source.table(&td.name), target.table(&td.name)) else { continue };
        let name = td.name.as_str();
        out.section(&format!("Table {name}"));
        if rebuilt.contains(name) {
            sqlite_rebuild(&mut out, td, s, t);
            continue;
        }
        for c in td.columns.iter().filter(|c| c.status == Status::Added) {
            if let Some(col) = &c.source {
                let sql = out.add_column(name, col);
                let risk = (!col.nullable && out.default_sql(col).is_none() && col.auto_increment.is_none() && col.generated.is_none()).then(|| {
                    Risk::warning(format!(
                        "La colonne {} est NOT NULL sans valeur par défaut : l'ajout échoue si la table contient des lignes.",
                        col.name
                    ))
                });
                out.stmt("add_column", name, sql, risk);
                if let Some(sql) = col.comment.as_deref().and_then(|cm| out.column_comment(name, &col.name, Some(cm))) {
                    out.stmt("comment", name, sql, None);
                }
            }
        }
        for c in td.columns.iter().filter(|c| c.status == Status::Modified) {
            let (Some(sc), Some(tc)) = (&c.source, &c.target) else { continue };
            if recreate_column(driver, sc, tc) {
                let message = match (&sc.generated, &tc.generated) {
                    (Some(_), None) => format!("La colonne {} devient calculée : elle est supprimée puis recréée, ses valeurs actuelles sont perdues.", sc.name),
                    (None, Some(_)) => format!(
                        "La colonne calculée {} devient une colonne ordinaire : elle est supprimée puis recréée vide (les valeurs calculées sont perdues).",
                        sc.name
                    ),
                    _ => format!("La colonne calculée {} est supprimée puis recréée avec sa nouvelle expression.", sc.name),
                };
                let risk = if sc.generated.is_some() && tc.generated.is_some() { Risk::warning(message) } else { Risk::danger(message) };
                if driver == DbDriver::Mssql {
                    if let Some(df) = &tc.default_name {
                        let sql = format!("ALTER TABLE {} DROP CONSTRAINT {}", out.obj(name), out.q(df));
                        out.stmt("drop_column", name, sql, None);
                    }
                }
                let sql = out.drop_column_sql(name, &sc.name);
                out.stmt("drop_column", name, sql, Some(risk));
                let sql = out.add_column(name, sc);
                out.stmt("add_column", name, sql, None);
            } else {
                out.alter_column(name, c);
            }
        }
        for c in td.columns.iter().filter(|c| c.status == Status::Removed) {
            if let Some(col) = &c.target {
                if driver == DbDriver::Mssql {
                    if let Some(df) = &col.default_name {
                        let sql = format!("ALTER TABLE {} DROP CONSTRAINT {}", out.obj(name), out.q(df));
                        out.drop_stmt("drop_column", name, sql, None);
                    }
                }
                let sql = out.drop_column_sql(name, &col.name);
                let risk = Risk::danger(format!("Supprime la colonne {} de {name} et ses données.", col.name));
                out.drop_stmt("drop_column", name, sql, Some(risk));
            }
        }
        if let Some(c) = td.comment.as_ref().filter(|c| c.status != Status::Identical) {
            if let Some(sql) = out.table_comment(name, c.source.as_deref()) {
                out.stmt("comment", name, sql, None);
            }
        }
        for (t, pk, risk) in pk_add.iter().filter(|(t, ..)| *t == name) {
            let sql = out.add_pk(t, pk);
            out.stmt("add_pk", t, sql, risk.clone());
        }
    }

    // 7. Indexes and unique constraints.
    out.section("Indexes");
    for t in &added {
        for idx in t.indexes.iter().filter(|i| !(sqlite && i.constraint)) {
            let sql = out.create_index(&t.name, idx);
            out.stmt(if idx.constraint { "add_unique" } else { "add_index" }, &t.name, sql, None);
        }
    }
    for (t, idx, risk) in &idx_add {
        let sql = out.create_index(t, idx);
        out.stmt(if idx.constraint { "add_unique" } else { "add_index" }, t, sql, risk.clone());
    }

    // 8. Checks.
    out.section("Check constraints");
    for (t, c, risk) in &chk_add {
        let sql = out.add_check(t, c);
        out.stmt("add_check", t, sql, risk.clone());
    }

    // 9. Foreign keys.
    out.section("Foreign keys");
    for (t, fk, risk) in &fk_add {
        let sql = out.add_fk(t, fk);
        out.stmt("add_fk", t, sql, risk.clone());
    }

    // 10. Views, those others depend on first.
    out.section("Views to create");
    let create_order = topo(view_create, |a: &View, b: &View| a.name != b.name && mentions(&a.definition, &b.name));
    for v in create_order {
        let sql = out.create_view(v);
        out.stmt("create_view", &v.name, sql, None);
    }

    // 11. Types and sequences to drop, once nothing uses them any more.
    out.section("Types and sequences to drop");
    for e in diff.enums.iter().filter(|e| e.status == Status::Removed && selected(&e.name)) {
        if let Some(t) = &e.target {
            let sql = format!("DROP TYPE {}", out.obj(&t.name));
            out.drop_stmt("drop_type", &t.name, sql, Some(Risk::warning(format!("Supprime le type {} : échoue s'il est encore utilisé.", t.name))));
        }
    }
    for q in diff.sequences.iter().filter(|q| q.status == Status::Removed && selected(&q.name)) {
        if let Some(t) = &q.target {
            let sql = format!("DROP SEQUENCE {}", out.obj(&t.name));
            let risk = Risk::warning(format!("Supprime la séquence {} : échoue si une colonne l'utilise encore ; sa valeur courante est perdue.", t.name));
            out.drop_stmt("drop_sequence", &t.name, sql, Some(risk));
        }
    }

    if pragma {
        out.section("Foreign key checks");
        out.stmt("pragma", "", "PRAGMA foreign_keys = ON".into(), None);
    }

    let mut header = vec![
        format!("-- dblumi schema comparison ({}): makes the target look like the source", driver.label()),
        "-- Review it before running it.".to_string(),
    ];
    if out.b.statements.iter().any(|s| s.commented) {
        header.push("-- The statements that remove objects found only in the target are commented out.".to_string());
    }
    out.b.finish(header, "No difference: the target already matches the source.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::diff;
    use crate::model::{Check, Column, EnumType, ForeignKey, Generated, Index, PrimaryKey, RiskLevel, Sequence, Snapshot, Table, View};

    fn col(name: &str, ty: &str, nullable: bool) -> Column {
        Column { name: name.into(), data_type: ty.into(), nullable, ..Default::default() }
    }

    fn snap(schema: &str, tables: Vec<Table>) -> Snapshot {
        Snapshot { schema: schema.into(), tables, ..Default::default() }
    }

    fn users(driver: DbDriver) -> Table {
        let (int, text) = match driver {
            DbDriver::Mysql => ("int", "varchar(100)"),
            DbDriver::Mssql => ("int", "nvarchar(100)"),
            DbDriver::Oracle => ("NUMBER(10)", "VARCHAR2(100 CHAR)"),
            DbDriver::Sqlite => ("INTEGER", "TEXT"),
            _ => ("integer", "character varying(100)"),
        };
        let mut id = col("id", int, false);
        id.auto_increment = Some(match driver {
            DbDriver::Postgresql => "serial",
            DbDriver::Mysql => "auto_increment",
            DbDriver::Sqlite => "autoincrement",
            _ => "identity",
        }
        .into());
        let mut status = col("status", text, false);
        status.default = Some("'active'".into());
        Table {
            name: "users".into(),
            columns: vec![id, col("email", text, false), status],
            primary_key: Some(PrimaryKey {
                name: matches!(driver, DbDriver::Postgresql | DbDriver::Mssql | DbDriver::Oracle).then(|| "users_pkey".into()),
                columns: vec!["id".into()],
            }),
            indexes: vec![Index { name: "users_email".into(), columns: vec!["email".into()], unique: true, ..Default::default() }],
            ..Default::default()
        }
    }

    fn orders(driver: DbDriver) -> Table {
        let int = match driver {
            DbDriver::Oracle => "NUMBER(10)",
            DbDriver::Sqlite => "INTEGER",
            DbDriver::Postgresql => "integer",
            _ => "int",
        };
        Table {
            name: "orders".into(),
            columns: vec![col("id", int, false), col("user_id", int, true)],
            primary_key: Some(PrimaryKey { name: None, columns: vec!["id".into()] }),
            indexes: vec![],
            foreign_keys: vec![ForeignKey {
                name: "orders_user_fk".into(),
                columns: vec!["user_id".into()],
                ref_table: "users".into(),
                ref_columns: vec!["id".into()],
                on_delete: Some("CASCADE".into()),
                on_update: Some("CASCADE".into()),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    fn migration(driver: DbDriver, source: &Snapshot, target: &Snapshot, options: ScriptOptions) -> Migration {
        let d = diff(driver, source, target, true);
        generate(driver, source, target, &d, &options)
    }

    fn script(driver: DbDriver, source: &Snapshot, target: &Snapshot, include_drops: bool) -> String {
        migration(driver, source, target, ScriptOptions { include_drops, objects: None }).script
    }

    fn find<'a>(m: &'a Migration, sql: &str) -> &'a crate::model::Statement {
        m.statements.iter().find(|s| s.sql.contains(sql)).unwrap_or_else(|| panic!("`{sql}` missing in:\n{}", m.script))
    }

    fn assert_order(script: &str, parts: &[&str]) {
        let mut at = 0;
        for p in parts {
            match script[at..].find(p) {
                Some(i) => at += i + p.len(),
                None => panic!("`{p}` missing or out of order in:\n{script}"),
            }
        }
    }

    #[test]
    fn identical_schemas_give_an_empty_script() {
        let s = snap("public", vec![users(DbDriver::Postgresql)]);
        let out = script(DbDriver::Postgresql, &s, &s.clone(), true);
        assert!(out.contains("-- No difference"), "{out}");
        assert!(!out.contains("CREATE"));
    }

    #[test]
    fn postgres_new_tables_then_indexes_then_foreign_keys() {
        let s = snap("app", vec![users(DbDriver::Postgresql), orders(DbDriver::Postgresql)]);
        let t = snap("staging", vec![]);
        let out = script(DbDriver::Postgresql, &s, &t, false);
        assert_order(
            &out,
            &[
                "CREATE TABLE \"staging\".\"users\" (\n  \"id\" serial NOT NULL,\n  \"email\" character varying(100) NOT NULL,\n  \"status\" character varying(100) DEFAULT 'active' NOT NULL,\n  CONSTRAINT \"users_pkey\" PRIMARY KEY (\"id\")\n);",
                "CREATE TABLE \"staging\".\"orders\"",
                "CREATE UNIQUE INDEX \"users_email\" ON \"staging\".\"users\" (\"email\");",
                "ALTER TABLE \"staging\".\"orders\" ADD CONSTRAINT \"orders_user_fk\" FOREIGN KEY (\"user_id\") REFERENCES \"staging\".\"users\" (\"id\") ON DELETE CASCADE ON UPDATE CASCADE;",
            ],
        );
    }

    #[test]
    fn postgres_alters_columns() {
        let mut src = users(DbDriver::Postgresql);
        let mut tgt = src.clone();
        src.columns.push(col("age", "integer", true));
        tgt.columns[1] = col("email", "text", true);
        tgt.columns[2].default = None;
        tgt.columns.push(col("legacy", "text", true));
        let out = script(DbDriver::Postgresql, &snap("public", vec![src.clone()]), &snap("public", vec![tgt.clone()]), false);
        assert_order(
            &out,
            &[
                "ALTER TABLE \"public\".\"users\" ADD COLUMN \"age\" integer;",
                "ALTER TABLE \"public\".\"users\" ALTER COLUMN \"email\" TYPE character varying(100);",
                "ALTER TABLE \"public\".\"users\" ALTER COLUMN \"email\" SET NOT NULL;",
                "ALTER TABLE \"public\".\"users\" ALTER COLUMN \"status\" SET DEFAULT 'active';",
                "-- ALTER TABLE \"public\".\"users\" DROP COLUMN \"legacy\";",
            ],
        );
        assert!(out.contains("are commented out"));
        let out = script(DbDriver::Postgresql, &snap("public", vec![src]), &snap("public", vec![tgt]), true);
        assert!(out.contains("\nALTER TABLE \"public\".\"users\" DROP COLUMN \"legacy\";"), "{out}");
    }

    #[test]
    fn drops_are_commented_unless_asked() {
        let s = snap("public", vec![]);
        let t = snap("public", vec![users(DbDriver::Postgresql)]);
        let out = script(DbDriver::Postgresql, &s, &t, false);
        assert!(out.contains("-- DROP TABLE \"public\".\"users\";"), "{out}");
        assert!(!out.contains("\nDROP TABLE"));
        let out = script(DbDriver::Postgresql, &s, &t, true);
        assert!(out.contains("\nDROP TABLE \"public\".\"users\";"), "{out}");
    }

    #[test]
    fn modified_indexes_and_foreign_keys_are_recreated() {
        let src = orders(DbDriver::Postgresql);
        let mut tgt = src.clone();
        tgt.foreign_keys[0].on_delete = None;
        tgt.indexes.push(Index { name: "orders_old".into(), columns: vec!["\"user_id\"".into()], raw: true, ..Default::default() });
        let users = users(DbDriver::Postgresql);
        let out = script(
            DbDriver::Postgresql,
            &snap("public", vec![users.clone(), src]),
            &snap("public", vec![users, tgt]),
            true,
        );
        assert_order(
            &out,
            &[
                "ALTER TABLE \"public\".\"orders\" DROP CONSTRAINT \"orders_user_fk\";",
                "DROP INDEX \"public\".\"orders_old\";",
                "ALTER TABLE \"public\".\"orders\" ADD CONSTRAINT \"orders_user_fk\" FOREIGN KEY",
            ],
        );
    }

    #[test]
    fn primary_key_change() {
        let src = users(DbDriver::Postgresql);
        let mut tgt = src.clone();
        tgt.primary_key = Some(PrimaryKey { name: Some("old_pk".into()), columns: vec!["email".into()] });
        let out = script(DbDriver::Postgresql, &snap("public", vec![src]), &snap("public", vec![tgt]), false);
        assert_order(
            &out,
            &[
                "ALTER TABLE \"public\".\"users\" DROP CONSTRAINT \"old_pk\";",
                "ALTER TABLE \"public\".\"users\" ADD CONSTRAINT \"users_pkey\" PRIMARY KEY (\"id\");",
            ],
        );
    }

    #[test]
    fn postgres_views() {
        let mut s = snap("public", vec![]);
        let mut t = snap("public", vec![]);
        s.views = vec![
            View { name: "v".into(), definition: "SELECT 1 AS a;".into(), ..Default::default() },
            View { name: "m".into(), definition: "SELECT 2".into(), materialized: true, ..Default::default() },
        ];
        t.views = vec![
            View { name: "v".into(), definition: "SELECT 2 AS a".into(), ..Default::default() },
            View { name: "old".into(), definition: "SELECT 3".into(), ..Default::default() },
        ];
        let out = script(DbDriver::Postgresql, &s, &t, false);
        assert_order(
            &out,
            &[
                "DROP VIEW IF EXISTS \"public\".\"v\";",
                "-- DROP VIEW IF EXISTS \"public\".\"old\";",
                "CREATE VIEW \"public\".\"v\" AS\nSELECT 1 AS a;",
                "CREATE MATERIALIZED VIEW \"public\".\"m\" AS\nSELECT 2;",
            ],
        );
    }

    #[test]
    fn postgres_identity_and_index_methods() {
        let mut id = col("id", "bigint", false);
        id.auto_increment = Some("identity".into());
        let t = Table {
            name: "docs".into(),
            columns: vec![id, col("body", "jsonb", true)],
            indexes: vec![Index {
                name: "docs_body".into(),
                columns: vec!["body".into()],
                raw: true,
                method: Some("gin".into()),
                predicate: Some("(body IS NOT NULL)".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        let out = script(DbDriver::Postgresql, &snap("public", vec![t]), &snap("public", vec![]), false);
        assert!(out.contains("\"id\" bigint GENERATED BY DEFAULT AS IDENTITY NOT NULL"), "{out}");
        assert!(out.contains("CREATE INDEX \"docs_body\" ON \"public\".\"docs\" USING gin (body) WHERE (body IS NOT NULL);"), "{out}");
    }

    #[test]
    fn mysql_script() {
        let mut src_users = users(DbDriver::Mysql);
        src_users.indexes[0].raw = true;
        src_users.indexes[0].columns = vec!["`email`(50)".into()];
        let s = snap("app", vec![src_users.clone(), orders(DbDriver::Mysql)]);
        let out = script(DbDriver::Mysql, &s, &snap("app2", vec![]), false);
        assert_order(
            &out,
            &[
                "CREATE TABLE `users` (\n  `id` int NOT NULL AUTO_INCREMENT,\n  `email` varchar(100) NOT NULL,\n  `status` varchar(100) NOT NULL DEFAULT 'active',\n  PRIMARY KEY (`id`)\n);",
                "CREATE UNIQUE INDEX `users_email` ON `users` (`email`(50));",
                "ALTER TABLE `orders` ADD CONSTRAINT `orders_user_fk` FOREIGN KEY (`user_id`) REFERENCES `users` (`id`) ON DELETE CASCADE ON UPDATE CASCADE;",
            ],
        );
        let mut tgt = src_users.clone();
        tgt.columns[1] = col("email", "varchar(50)", true);
        tgt.foreign_keys = vec![orders(DbDriver::Mysql).foreign_keys[0].clone()];
        tgt.primary_key = Some(PrimaryKey { name: None, columns: vec!["email".into()] });
        let out = script(DbDriver::Mysql, &snap("a", vec![src_users]), &snap("b", vec![tgt]), true);
        assert_order(
            &out,
            &[
                "ALTER TABLE `users` DROP FOREIGN KEY `orders_user_fk`;",
                "ALTER TABLE `users` DROP PRIMARY KEY;",
                "ALTER TABLE `users` MODIFY COLUMN `email` varchar(100) NOT NULL;",
                "ALTER TABLE `users` ADD PRIMARY KEY (`id`);",
            ],
        );
    }

    #[test]
    fn mysql_fulltext_index() {
        let mut t = users(DbDriver::Mysql);
        t.indexes = vec![Index { name: "ft".into(), columns: vec!["`email`".into()], raw: true, method: Some("FULLTEXT".into()), ..Default::default() }];
        let out = script(DbDriver::Mysql, &snap("a", vec![t]), &snap("b", vec![]), false);
        assert!(out.contains("CREATE FULLTEXT INDEX `ft` ON `users` (`email`);"), "{out}");
    }

    #[test]
    fn mssql_script() {
        let s = snap("dbo", vec![users(DbDriver::Mssql), orders(DbDriver::Mssql)]);
        let out = script(DbDriver::Mssql, &s, &snap("sales", vec![]), false);
        assert_order(
            &out,
            &[
                "CREATE TABLE [sales].[users] (\n  [id] int IDENTITY(1,1) NOT NULL,\n  [email] nvarchar(100) NOT NULL,\n  [status] nvarchar(100) NOT NULL DEFAULT 'active',\n  CONSTRAINT [users_pkey] PRIMARY KEY ([id])\n);",
                "CREATE TABLE [sales].[orders] (\n  [id] int NOT NULL,\n  [user_id] int NULL,\n  CONSTRAINT [PK_orders] PRIMARY KEY ([id])\n);",
                "CREATE UNIQUE INDEX [users_email] ON [sales].[users] ([email]);",
                "ALTER TABLE [sales].[orders] ADD CONSTRAINT [orders_user_fk] FOREIGN KEY ([user_id]) REFERENCES [sales].[users] ([id]) ON DELETE CASCADE ON UPDATE CASCADE;",
            ],
        );
    }

    #[test]
    fn mssql_alters_defaults_through_their_constraint() {
        let src = users(DbDriver::Mssql);
        let mut tgt = src.clone();
        tgt.columns[2].default = Some("('old')".into());
        tgt.columns[2].default_name = Some("DF_users_status".into());
        tgt.columns[1].nullable = true;
        let mut legacy = col("legacy", "int", true);
        legacy.default = Some("((0))".into());
        legacy.default_name = Some("DF_legacy".into());
        tgt.columns.push(legacy);
        let out = script(DbDriver::Mssql, &snap("dbo", vec![src.clone()]), &snap("dbo", vec![tgt.clone()]), true);
        assert_order(
            &out,
            &[
                "ALTER TABLE [dbo].[users] ALTER COLUMN [email] nvarchar(100) NOT NULL;",
                "ALTER TABLE [dbo].[users] DROP CONSTRAINT [DF_users_status];",
                "ALTER TABLE [dbo].[users] ADD DEFAULT 'active' FOR [status];",
                "ALTER TABLE [dbo].[users] DROP CONSTRAINT [DF_legacy];",
                "ALTER TABLE [dbo].[users] DROP COLUMN [legacy];",
            ],
        );
        let out = script(DbDriver::Mssql, &snap("dbo", vec![src]), &snap("dbo", vec![tgt]), false);
        assert!(!out.contains("\nALTER TABLE [dbo].[users] DROP CONSTRAINT [DF_legacy]"), "{out}");
    }

    #[test]
    fn mssql_views_run_through_exec() {
        let mut s = snap("dbo", vec![]);
        s.views = vec![View { name: "v".into(), definition: "CREATE VIEW v AS SELECT 'a' AS x".into(), full_statement: true, ..Default::default() }];
        let out = script(DbDriver::Mssql, &s, &snap("dbo", vec![]), false);
        assert!(out.contains("EXEC(N'CREATE VIEW [dbo].v AS SELECT ''a'' AS x');"), "{out}");
    }

    #[test]
    fn oracle_script() {
        let s = snap("APP", vec![users(DbDriver::Oracle), orders(DbDriver::Oracle)]);
        let out = script(DbDriver::Oracle, &s, &snap("TEST", vec![]), false);
        assert_order(
            &out,
            &[
                "CREATE TABLE \"TEST\".\"users\" (\n  \"id\" NUMBER(10) GENERATED BY DEFAULT AS IDENTITY NOT NULL,\n  \"email\" VARCHAR2(100 CHAR) NOT NULL,\n  \"status\" VARCHAR2(100 CHAR) DEFAULT 'active' NOT NULL,",
                "CREATE UNIQUE INDEX \"TEST\".\"users_email\" ON \"TEST\".\"users\" (\"email\");",
                // No ON UPDATE in Oracle.
                "REFERENCES \"TEST\".\"users\" (\"id\") ON DELETE CASCADE;",
            ],
        );
        let src = users(DbDriver::Oracle);
        let mut tgt = src.clone();
        tgt.columns[1] = col("email", "VARCHAR2(50 CHAR)", true);
        let out = script(DbDriver::Oracle, &snap("APP", vec![src]), &snap("APP", vec![tgt]), false);
        assert_order(
            &out,
            &[
                "ALTER TABLE \"APP\".\"users\" MODIFY (\"email\" VARCHAR2(100 CHAR));",
                "ALTER TABLE \"APP\".\"users\" MODIFY (\"email\" NOT NULL);",
            ],
        );
    }

    #[test]
    fn unique_constraints_use_alter_table() {
        let mut t = users(DbDriver::Postgresql);
        t.indexes[0].constraint = true;
        let out = script(DbDriver::Postgresql, &snap("public", vec![t.clone()]), &snap("public", vec![]), false);
        assert!(out.contains("ALTER TABLE \"public\".\"users\" ADD CONSTRAINT \"users_email\" UNIQUE (\"email\");"), "{out}");
        let mut tgt = t.clone();
        tgt.indexes[0].columns = vec!["status".into()];
        let out = script(DbDriver::Postgresql, &snap("public", vec![t]), &snap("public", vec![tgt]), false);
        assert_order(&out, &["DROP CONSTRAINT \"users_email\";", "ADD CONSTRAINT \"users_email\" UNIQUE (\"email\");"]);
    }

    #[test]
    fn sqlite_new_table_has_inline_constraints() {
        let mut o = orders(DbDriver::Sqlite);
        o.indexes.push(Index { name: "uq_orders_user_id".into(), columns: vec!["user_id".into()], unique: true, constraint: true, ..Default::default() });
        let s = snap("main", vec![users(DbDriver::Sqlite), o]);
        let out = script(DbDriver::Sqlite, &s, &snap("main", vec![]), false);
        assert_order(
            &out,
            &[
                "CREATE TABLE \"users\" (\n  \"id\" INTEGER PRIMARY KEY AUTOINCREMENT,\n  \"email\" TEXT NOT NULL,\n  \"status\" TEXT NOT NULL DEFAULT 'active'\n);",
                "CREATE TABLE \"orders\" (\n  \"id\" INTEGER NOT NULL,\n  \"user_id\" INTEGER,\n  PRIMARY KEY (\"id\"),\n  UNIQUE (\"user_id\"),\n  FOREIGN KEY (\"user_id\") REFERENCES \"users\" (\"id\") ON DELETE CASCADE ON UPDATE CASCADE\n);",
                "CREATE UNIQUE INDEX \"users_email\" ON \"users\" (\"email\");",
            ],
        );
        assert!(!out.contains("PRAGMA"));
    }

    #[test]
    fn sqlite_adds_simple_columns() {
        let mut src = users(DbDriver::Sqlite);
        let tgt = src.clone();
        src.columns.push(col("age", "INTEGER", true));
        let out = script(DbDriver::Sqlite, &snap("main", vec![src]), &snap("main", vec![tgt]), false);
        assert!(out.contains("ALTER TABLE \"users\" ADD COLUMN \"age\" INTEGER;"), "{out}");
        assert!(!out.contains("__dblumi_new"));
    }

    #[test]
    fn sqlite_rebuilds_changed_tables() {
        let src = users(DbDriver::Sqlite);
        let mut tgt = src.clone();
        tgt.columns[1] = col("email", "TEXT", true);
        tgt.columns.push(col("legacy", "TEXT", false));
        let out = script(DbDriver::Sqlite, &snap("main", vec![src.clone()]), &snap("main", vec![tgt.clone()]), false);
        assert_order(
            &out,
            &[
                "PRAGMA foreign_keys = OFF;",
                "the columns only in the target are kept",
                "CREATE TABLE \"users__dblumi_new\" (\n  \"id\" INTEGER PRIMARY KEY AUTOINCREMENT,\n  \"email\" TEXT NOT NULL,\n  \"status\" TEXT NOT NULL DEFAULT 'active',\n  \"legacy\" TEXT\n);",
                "INSERT INTO \"users__dblumi_new\" (\"id\", \"email\", \"status\", \"legacy\") SELECT \"id\", \"email\", \"status\", \"legacy\" FROM \"users\";",
                "DROP TABLE \"users\";",
                "ALTER TABLE \"users__dblumi_new\" RENAME TO \"users\";",
                "CREATE UNIQUE INDEX \"users_email\" ON \"users\" (\"email\");",
                "PRAGMA foreign_keys = ON;",
            ],
        );
        let out = script(DbDriver::Sqlite, &snap("main", vec![src]), &snap("main", vec![tgt]), true);
        assert!(out.contains("INSERT INTO \"users__dblumi_new\" (\"id\", \"email\", \"status\") SELECT"), "{out}");
    }

    #[test]
    fn sqlite_uses_index_definitions() {
        let mut src = users(DbDriver::Sqlite);
        src.indexes = vec![Index {
            name: "users_lower".into(),
            columns: vec!["?".into()],
            definition: Some("CREATE INDEX users_lower ON users (lower(email)) WHERE status = 'active'".into()),
            ..Default::default()
        }];
        let mut tgt = src.clone();
        tgt.indexes.clear();
        let out = script(DbDriver::Sqlite, &snap("main", vec![src]), &snap("main", vec![tgt]), false);
        assert!(out.contains("\nCREATE INDEX users_lower ON users (lower(email)) WHERE status = 'active';"), "{out}");
    }

    #[test]
    fn foreign_keys_to_other_schemas_keep_their_schema() {
        let mut o = orders(DbDriver::Postgresql);
        o.foreign_keys[0].ref_schema = Some("auth".into());
        o.foreign_keys[0].on_update = None;
        let out = script(DbDriver::Postgresql, &snap("public", vec![o]), &snap("public", vec![]), false);
        assert!(out.contains("REFERENCES \"auth\".\"users\" (\"id\") ON DELETE CASCADE;"), "{out}");
    }

    #[test]
    fn statements_carry_kind_object_and_risk() {
        let s = snap("public", vec![]);
        let t = snap("public", vec![users(DbDriver::Postgresql)]);
        let m = migration(DbDriver::Postgresql, &s, &t, ScriptOptions::default());
        let drop = find(&m, "DROP TABLE");
        assert_eq!((drop.kind, drop.object.as_str(), drop.commented), ("drop_table", "public.users", true));
        assert_eq!(drop.risk.as_ref().map(|r| r.level), Some(RiskLevel::Danger));
        assert!(m.script.contains("-- [DANGER] Supprime la table users"), "{}", m.script);
        assert!(!drop.sql.ends_with(';'));
        let m = migration(DbDriver::Postgresql, &t, &s, ScriptOptions::default());
        let kinds: Vec<&str> = m.statements.iter().map(|s| s.kind).collect();
        assert_eq!(kinds, ["create_table", "add_index"]);
        assert!(m.statements.iter().all(|s| s.risk.is_none() && !s.commented));
    }

    #[test]
    fn objects_filter_limits_the_script() {
        let mut u = users(DbDriver::Postgresql);
        let o = orders(DbDriver::Postgresql);
        let tgt_u = u.clone();
        u.columns.push(col("age", "integer", true));
        let s = snap("public", vec![u, o]);
        let t = snap("public", vec![tgt_u]);
        let all = migration(DbDriver::Postgresql, &s, &t, ScriptOptions::default());
        assert!(all.statements.iter().any(|s| s.object == "public.orders"));
        for objects in [vec!["public.users".to_string()], vec!["users".to_string()]] {
            let m = migration(DbDriver::Postgresql, &s, &t, ScriptOptions { include_drops: false, objects: Some(objects) });
            assert!(!m.statements.is_empty());
            assert!(m.statements.iter().all(|s| s.object == "public.users"), "{}", m.script);
        }
        let none = migration(DbDriver::Postgresql, &s, &t, ScriptOptions { include_drops: false, objects: Some(vec![]) });
        assert!(none.statements.is_empty());
        assert!(none.script.contains("No difference"));
    }

    #[test]
    fn postgres_type_risks_and_using() {
        let mut src = users(DbDriver::Postgresql);
        let tgt = src.clone();
        src.columns[1].data_type = "character varying(50)".into();
        src.columns[2].data_type = "integer".into();
        src.columns[2].default = None;
        src.columns[0].data_type = "bigint".into();
        let mut price = col("price", "numeric(8,2)", false);
        let mut tgt = tgt;
        tgt.columns.push(col("price", "numeric(10,2)", true));
        price.default = Some("0".into());
        src.columns.push(price);
        let m = migration(DbDriver::Postgresql, &snap("public", vec![src]), &snap("public", vec![tgt]), ScriptOptions::default());
        let email = find(&m, "\"email\" TYPE character varying(50)");
        assert_eq!(email.risk.as_ref().map(|r| r.level), Some(RiskLevel::Danger));
        assert!(!email.sql.contains("USING"));
        let status = find(&m, "\"status\" TYPE integer");
        assert!(status.sql.ends_with("USING \"status\"::integer"), "{}", status.sql);
        assert_eq!(status.risk.as_ref().map(|r| r.level), Some(RiskLevel::Warning));
        assert_eq!(find(&m, "\"price\" TYPE numeric(8,2)").risk.as_ref().map(|r| r.level), Some(RiskLevel::Danger));
        assert_eq!(find(&m, "\"price\" SET NOT NULL").risk.as_ref().map(|r| r.level), Some(RiskLevel::Warning));
        // Widening is safe.
        assert!(find(&m, "\"id\" TYPE bigint").risk.is_none());
    }

    #[test]
    fn type_families() {
        let lvl = |from: &str, to: &str| type_change(DbDriver::Postgresql, "c", from, to).0.map(|r| r.level);
        assert_eq!(lvl("text", "varchar(10)"), Some(RiskLevel::Danger));
        assert_eq!(lvl("varchar(10)", "text"), None);
        assert_eq!(lvl("integer", "smallint"), Some(RiskLevel::Danger));
        assert_eq!(lvl("integer", "numeric(12,2)"), None);
        assert_eq!(lvl("integer", "numeric(5,2)"), Some(RiskLevel::Danger));
        assert_eq!(lvl("timestamp(6) without time zone", "timestamp(3) without time zone"), Some(RiskLevel::Danger));
        assert_eq!(lvl("timestamp without time zone", "date"), Some(RiskLevel::Danger));
        assert_eq!(lvl("integer", "text"), None);
        assert_eq!(lvl("text", "boolean"), Some(RiskLevel::Warning));
        assert!(type_change(DbDriver::Postgresql, "c", "text", "integer").1);
        assert_eq!(type_change(DbDriver::Mssql, "c", "nvarchar(max)", "nvarchar(100)").0.map(|r| r.level), Some(RiskLevel::Danger));
        assert_eq!(type_change(DbDriver::Oracle, "c", "NUMBER(10)", "NUMBER(19)").0, None);
        assert_eq!(type_change(DbDriver::Mysql, "c", "int(11) unsigned", "tinyint").0.map(|r| r.level), Some(RiskLevel::Danger));
    }

    #[test]
    fn postgres_dependent_views_and_foreign_keys_move_out_of_the_way() {
        let users_src = {
            let mut u = users(DbDriver::Postgresql);
            u.columns[0].data_type = "bigint".into();
            u
        };
        let users_tgt = users(DbDriver::Postgresql);
        let view = View { name: "active".into(), definition: "SELECT id FROM users WHERE status = 'active'".into(), ..Default::default() };
        let over = View { name: "active_count".into(), definition: "SELECT count(*) FROM active".into(), ..Default::default() };
        let other = View { name: "other".into(), definition: "SELECT 1".into(), ..Default::default() };
        let mut s = snap("public", vec![users_src, orders(DbDriver::Postgresql)]);
        let mut t = snap("public", vec![users_tgt, orders(DbDriver::Postgresql)]);
        s.views = vec![view.clone(), over.clone(), other.clone()];
        t.views = vec![view, over, other];
        let m = migration(DbDriver::Postgresql, &s, &t, ScriptOptions::default());
        assert_order(
            &m.script,
            &[
                "DROP VIEW IF EXISTS \"public\".\"active_count\";",
                "DROP VIEW IF EXISTS \"public\".\"active\";",
                "ALTER TABLE \"public\".\"orders\" DROP CONSTRAINT \"orders_user_fk\";",
                "ALTER TABLE \"public\".\"users\" ALTER COLUMN \"id\" TYPE bigint;",
                "ALTER TABLE \"public\".\"orders\" ADD CONSTRAINT \"orders_user_fk\" FOREIGN KEY",
                "CREATE VIEW \"public\".\"active\" AS\nSELECT id FROM users",
                "CREATE VIEW \"public\".\"active_count\" AS",
            ],
        );
        assert!(!m.script.contains("\"other\""), "{}", m.script);
        // The recreated foreign key was valid already: no warning.
        assert!(find(&m, "ADD CONSTRAINT \"orders_user_fk\"").risk.is_none());
    }

    #[test]
    fn removed_tables_are_dropped_children_first() {
        let t = snap("public", vec![users(DbDriver::Postgresql), orders(DbDriver::Postgresql)]);
        let out = script(DbDriver::Postgresql, &snap("public", vec![]), &t, true);
        assert_order(&out, &["DROP TABLE \"public\".\"orders\";", "DROP TABLE \"public\".\"users\";"]);
    }

    #[test]
    fn postgres_enums_and_sequences() {
        let mut s = snap("public", vec![]);
        let mut t = snap("public", vec![]);
        s.enums = vec![
            EnumType { name: "mood".into(), values: vec!["sad".into(), "ok".into(), "happy".into()] },
            EnumType { name: "color".into(), values: vec!["red".into()] },
        ];
        t.enums = vec![EnumType { name: "mood".into(), values: vec!["ok".into()] }, EnumType { name: "gone".into(), values: vec![] }];
        s.sequences = vec![Sequence { name: "invoice_no".into(), data_type: Some("bigint".into()), start: Some(1000), increment: Some(1), ..Default::default() }];
        t.sequences = vec![Sequence { name: "old_seq".into(), ..Default::default() }];
        let mut tbl = Table { name: "people".into(), columns: vec![col("mood", "mood", true)], ..Default::default() };
        tbl.columns[0].default = Some("'ok'::mood".into());
        s.tables = vec![tbl];
        let m = migration(DbDriver::Postgresql, &s, &t, ScriptOptions { include_drops: true, objects: None });
        assert_order(
            &m.script,
            &[
                "ALTER TYPE \"public\".\"mood\" ADD VALUE 'sad' BEFORE 'ok';",
                "ALTER TYPE \"public\".\"mood\" ADD VALUE 'happy' AFTER 'ok';",
                "CREATE TYPE \"public\".\"color\" AS ENUM ('red');",
                "CREATE SEQUENCE \"public\".\"invoice_no\" AS bigint INCREMENT BY 1 START WITH 1000 NO CYCLE;",
                "CREATE TABLE \"public\".\"people\"",
                "DROP TYPE \"public\".\"gone\";",
                "DROP SEQUENCE \"public\".\"old_seq\";",
            ],
        );
        assert_eq!(find(&m, "ADD VALUE 'sad'").kind, "alter_type");
        assert_eq!(find(&m, "ADD VALUE 'sad'").object, "public.mood");
        assert_eq!(find(&m, "DROP TYPE").risk.as_ref().map(|r| r.level), Some(RiskLevel::Warning));
    }

    #[test]
    fn checks_generated_columns_and_comments() {
        let mut total = col("total", "numeric", true);
        total.generated = Some(Generated { expression: "(qty * price)".into(), stored: true });
        let mut qty = col("qty", "integer", false);
        qty.comment = Some("Quantité".into());
        let mut t = Table {
            name: "lines".into(),
            columns: vec![qty, col("price", "numeric", false), total],
            checks: vec![Check { name: "lines_qty_check".into(), expression: "(qty > 0)".into() }],
            comment: Some("Lignes d'une commande".into()),
            ..Default::default()
        };
        let out = script(DbDriver::Postgresql, &snap("public", vec![t.clone()]), &snap("public", vec![]), false);
        assert_order(
            &out,
            &[
                "\"total\" numeric GENERATED ALWAYS AS (qty * price) STORED,\n  CONSTRAINT \"lines_qty_check\" CHECK (qty > 0)\n);",
                "COMMENT ON TABLE \"public\".\"lines\" IS 'Lignes d''une commande';",
                "COMMENT ON COLUMN \"public\".\"lines\".\"qty\" IS 'Quantité';",
            ],
        );
        let out = script(DbDriver::Mysql, &snap("a", vec![t.clone()]), &snap("b", vec![]), false);
        assert!(out.contains("`qty` integer NOT NULL COMMENT 'Quantité'"), "{out}");
        assert!(out.contains("`total` numeric GENERATED ALWAYS AS (qty * price) STORED NULL"), "{out}");
        assert!(out.contains(") COMMENT = 'Lignes d''une commande';"), "{out}");
        let out = script(DbDriver::Mssql, &snap("dbo", vec![t.clone()]), &snap("dbo", vec![]), false);
        assert!(out.contains("[total] AS (qty * price) PERSISTED,"), "{out}");

        // Changed expression and check: recreate the column, swap the check.
        let src = t.clone();
        t.columns[2].generated = Some(Generated { expression: "qty".into(), stored: true });
        t.checks[0].expression = "qty >= 0".into();
        t.comment = None;
        let m = migration(DbDriver::Postgresql, &snap("public", vec![src]), &snap("public", vec![t]), ScriptOptions::default());
        assert_order(
            &m.script,
            &[
                "ALTER TABLE \"public\".\"lines\" DROP CONSTRAINT \"lines_qty_check\";",
                "ALTER TABLE \"public\".\"lines\" DROP COLUMN \"total\";",
                "ALTER TABLE \"public\".\"lines\" ADD COLUMN \"total\" numeric GENERATED ALWAYS AS (qty * price) STORED;",
                "COMMENT ON TABLE \"public\".\"lines\" IS 'Lignes d''une commande';",
                "ALTER TABLE \"public\".\"lines\" ADD CONSTRAINT \"lines_qty_check\" CHECK (qty > 0);",
            ],
        );
        let drop = find(&m, "DROP COLUMN \"total\"");
        assert!(!drop.commented);
        assert_eq!(drop.risk.as_ref().map(|r| r.level), Some(RiskLevel::Warning));
        assert_eq!(find(&m, "ADD CONSTRAINT \"lines_qty_check\"").risk.as_ref().map(|r| r.level), Some(RiskLevel::Warning));
    }

    #[test]
    fn index_and_column_risks() {
        let src = users(DbDriver::Postgresql);
        let mut tgt = src.clone();
        tgt.indexes.clear();
        let mut s2 = src.clone();
        s2.indexes.push(Index { name: "users_status".into(), columns: vec!["status".into()], ..Default::default() });
        s2.columns.push(col("code", "text", false));
        let m = migration(DbDriver::Postgresql, &snap("public", vec![s2]), &snap("public", vec![tgt]), ScriptOptions::default());
        assert_eq!(find(&m, "CREATE UNIQUE INDEX \"users_email\"").risk.as_ref().map(|r| r.level), Some(RiskLevel::Warning));
        let plain = find(&m, "CREATE INDEX \"users_status\"");
        assert_eq!(plain.risk.as_ref().map(|r| r.level), Some(RiskLevel::Info));
        assert!(plain.risk.as_ref().is_some_and(|r| r.message.contains("CONCURRENTLY")));
        assert_eq!(find(&m, "ADD COLUMN \"code\"").risk.as_ref().map(|r| r.level), Some(RiskLevel::Warning));
    }

    #[test]
    fn mssql_drops_indexes_on_altered_columns() {
        let src = users(DbDriver::Mssql);
        let mut tgt = src.clone();
        tgt.columns[1].data_type = "nvarchar(50)".into();
        let out = script(DbDriver::Mssql, &snap("dbo", vec![src]), &snap("dbo", vec![tgt]), false);
        assert_order(
            &out,
            &[
                "DROP INDEX [users_email] ON [dbo].[users];",
                "ALTER TABLE [dbo].[users] ALTER COLUMN [email] nvarchar(100) NOT NULL;",
                "CREATE UNIQUE INDEX [users_email] ON [dbo].[users] ([email]);",
            ],
        );
    }

    #[test]
    fn sqlite_check_change_rebuilds_with_a_danger() {
        let mut src = users(DbDriver::Sqlite);
        let tgt = src.clone();
        src.checks = vec![Check { name: "CHECK (length(email) > 3)".into(), expression: "length(email) > 3".into() }];
        let mut v = View { name: "v".into(), definition: "CREATE VIEW v AS SELECT email FROM users".into(), full_statement: true, ..Default::default() };
        let mut s = snap("main", vec![src]);
        let mut t = snap("main", vec![tgt]);
        s.views = vec![v.clone()];
        v.definition = "CREATE VIEW v AS SELECT email FROM users".into();
        t.views = vec![v];
        let m = migration(DbDriver::Sqlite, &s, &t, ScriptOptions::default());
        assert_order(
            &m.script,
            &[
                "PRAGMA foreign_keys = OFF;",
                "DROP VIEW IF EXISTS \"v\";",
                "\"status\" TEXT NOT NULL DEFAULT 'active',\n  CHECK (length(email) > 3)\n);",
                "DROP TABLE \"users\";",
                "CREATE VIEW v AS SELECT email FROM users;",
                "PRAGMA foreign_keys = ON;",
            ],
        );
        let drop = find(&m, "DROP TABLE \"users\"");
        assert_eq!((drop.kind, drop.risk.as_ref().map(|r| r.level)), ("rebuild_table", Some(RiskLevel::Danger)));
        assert_eq!(find(&m, "PRAGMA foreign_keys = OFF").object, "");
    }
}

