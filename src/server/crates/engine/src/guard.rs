//! Enforcement of data permissions for users whose access to a connection is
//! not unrestricted: every SQL statement is parsed with the dialect of the
//! driver, checked against the level it needs (read, write, DDL) on each table
//! it names, and each restricted table is replaced by a derived table without
//! its hidden columns, with its masked ones and filtered by its row policies.
//! Anything the parser or these rules do not understand is refused.

use std::collections::HashMap;
use std::ops::ControlFlow;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use dblumi_base::decide::{Access, ColumnAccess, ConnectionAccess, RowPolicy, TableAccess};
use dblumi_driver::executor::build_count_sql;
use dblumi_driver::structure::TableStructure;
use dblumi_driver::value::js_to_number;
use dblumi_driver::{
    async_trait, detect_guardrail, quote_ident, BatchHooks, BatchOptions, DbDriver, DbSchema, DriverError, DriverPool,
    DriverResult, ExecutionResult, RunOptions, SchemaItem, Session, Statement,
};
use serde_json::Value;
use sqlparser::ast::{
    self as ast, BinaryOperator, Expr, FromTable, ObjectName, ObjectNamePart, ObjectType, Query, Select, SetExpr,
    TableFactor, TableObject, VisitMut, VisitorMut,
};
use sqlparser::dialect::{
    Dialect, GenericDialect, MsSqlDialect, MySqlDialect, OracleDialect, PostgreSqlDialect, SQLiteDialect, SnowflakeDialect,
};
use sqlparser::parser::Parser;

/// Why a statement is refused; `Unknown` is retried once on a fresh schema.
#[derive(Debug, Clone, PartialEq)]
pub enum GuardError {
    Denied(String),
    Unknown(String),
}

impl GuardError {
    fn message(&self) -> String {
        match self {
            GuardError::Denied(m) => m.clone(),
            GuardError::Unknown(t) => format!("Table inconnue ou non autorisée : {t}."),
        }
    }
}

impl From<GuardError> for DriverError {
    fn from(e: GuardError) -> Self {
        DriverError::new(e.message()).with_code("FORBIDDEN")
    }
}

fn denied(message: impl Into<String>) -> GuardError {
    GuardError::Denied(message.into())
}

pub fn forbidden(message: &str) -> DriverError {
    DriverError::new(message).with_code("FORBIDDEN")
}

fn dialect(driver: DbDriver) -> Box<dyn Dialect> {
    match driver {
        DbDriver::Postgresql => Box::new(PostgreSqlDialect {}),
        DbDriver::Mysql => Box::new(MySqlDialect {}),
        DbDriver::Mssql => Box::new(MsSqlDialect {}),
        DbDriver::Sqlite => Box::new(SQLiteDialect {}),
        DbDriver::Oracle => Box::new(OracleDialect {}),
        DbDriver::Snowflake => Box::new(SnowflakeDialect {}),
        _ => Box::new(GenericDialect {}),
    }
}

/// The database a permission is scoped to for a connection target: none for
/// SQLite and Oracle, the catalog for Trino, the database for Snowflake.
pub fn permission_database(driver: DbDriver, target: Option<&str>) -> Option<String> {
    let target = target.map(str::trim).filter(|t| !t.is_empty())?;
    match driver {
        DbDriver::Sqlite | DbDriver::Oracle => None,
        DbDriver::Trino | DbDriver::Snowflake => {
            target.split(['/', '.']).next().map(|s| s.trim_matches('"').to_string()).filter(|s| !s.is_empty())
        }
        _ => Some(target.to_string()),
    }
}

/// Built-in functions a restricted user may call: no user-defined function or
/// procedure, nothing reading files, other databases or running SQL text.
const FUNCTIONS: &[&str] = &[
    "abs", "acos", "array_agg", "array_length", "ascii", "asin", "atan", "atan2", "avg", "bit_length", "bool_and",
    "bool_or", "btrim", "cardinality", "cast", "cbrt", "ceil", "ceiling", "char", "char_length", "character_length",
    "charindex", "chr", "coalesce", "concat", "concat_ws", "convert", "corr", "cos", "count", "count_big",
    "covar_pop", "covar_samp", "cume_dist", "current_date", "current_time", "current_timestamp", "date",
    "date_add", "date_format", "date_part", "date_sub", "date_trunc", "dateadd", "datediff", "datename", "datepart",
    "datetime", "day", "dayofmonth", "dayofweek", "dayofyear", "decode", "degrees", "dense_rank", "div", "eomonth",
    "every", "exp", "extract", "first_value", "floor", "format", "getdate", "getutcdate", "greatest", "group_concat",
    "hour", "iif", "ifnull", "initcap", "instr", "isnull", "julianday", "lag", "last_day", "last_value", "lead",
    "least", "left", "len", "length", "listagg", "ln", "localtime", "localtimestamp", "locate", "log", "log10",
    "log2", "lower", "lpad", "ltrim", "max", "md5", "median", "min", "minute", "mod", "month", "months_between",
    "now", "nth_value", "ntile", "nullif", "nvl", "nvl2", "octet_length", "percent_rank", "percentile_cont",
    "percentile_disc", "pi", "position", "power", "pow", "quarter", "radians", "rank", "regexp_like",
    "regexp_replace", "regexp_substr", "repeat", "replace", "reverse", "right", "round", "row_number", "rpad",
    "rtrim", "second", "sign", "sin", "split_part", "sqrt", "stddev", "stddev_pop", "stddev_samp", "str",
    "strftime", "string_agg", "strpos", "substr", "substring", "sum", "sysdate", "systimestamp", "tan",
    "time", "timestamp", "to_char", "to_date", "to_number", "to_timestamp", "translate", "trim", "trunc",
    "try_cast", "try_convert", "typeof", "upper", "var_pop", "var_samp", "variance", "week", "year",
];

const SCHEMA_TTL: Duration = Duration::from_secs(30);

type SchemaCache = HashMap<String, (Instant, Arc<DbSchema>)>;

static SCHEMAS: LazyLock<Mutex<SchemaCache>> = LazyLock::new(Default::default);

/// What the checks need about one resolved connection.
pub struct Guard {
    pub access: Arc<ConnectionAccess>,
    pub driver: DbDriver,
    /// The database permissions are scoped to (see [`permission_database`]).
    pub database: Option<String>,
    /// Oracle: the user whose schema unqualified names resolve in.
    pub oracle_user: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Read,
    Write,
    Ddl,
}

fn eq(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || a.to_lowercase() == b.to_lowercase()
}

fn parts(name: &ObjectName) -> Result<Vec<String>, GuardError> {
    name.0
        .iter()
        .map(|p| match p {
            ObjectNamePart::Identifier(i) if !i.value.is_empty() => Ok(i.value.clone()),
            _ => Err(denied(format!("Nom d'objet non autorisé : {name}."))),
        })
        .collect()
}

impl Guard {
    fn default_schema(&self) -> Option<String> {
        match self.driver {
            DbDriver::Postgresql => Some("public".into()),
            DbDriver::Mssql => Some("dbo".into()),
            _ => None,
        }
    }

    /// `(schema, table)` of a schema item, as permissions name them.
    pub fn item_scope(&self, item: &SchemaItem) -> (Option<String>, String) {
        if let Some(schema) = &item.schema {
            let bare = item.name.strip_prefix(&format!("{schema}.")).unwrap_or(&item.name);
            return (Some(schema.clone()), bare.to_string());
        }
        if matches!(self.driver, DbDriver::Postgresql | DbDriver::Mssql | DbDriver::Trino | DbDriver::Snowflake) {
            if let Some((schema, table)) = item.name.split_once('.') {
                return (Some(schema.to_string()), table.to_string());
            }
        }
        (self.default_schema(), item.name.clone())
    }

    pub fn item_access(&self, item: &SchemaItem) -> TableAccess {
        let (schema, table) = self.item_scope(item);
        self.access.table_access(self.database.as_deref(), schema.as_deref(), &table)
    }

    fn find<'a>(&self, schema: &'a DbSchema, want: Option<&str>, table: &str) -> Result<Option<&'a SchemaItem>, GuardError> {
        let candidates: Vec<(&SchemaItem, bool)> = schema
            .tables
            .iter()
            .filter_map(|item| {
                let (s, t) = self.item_scope(item);
                let schema_ok = match want {
                    None => s == self.default_schema() || (item.schema.is_none() && !item.name.contains('.')),
                    Some(w) => s.as_deref().is_some_and(|s| eq(s, w)),
                };
                (schema_ok && eq(&t, table)).then(|| (item, t == table && want.is_none_or(|w| s.as_deref() == Some(w))))
            })
            .collect();
        if let Some((item, _)) = candidates.iter().find(|(_, exact)| *exact) {
            return Ok(Some(item));
        }
        match candidates.len() {
            0 => Ok(None),
            1 => Ok(Some(candidates[0].0)),
            _ => Err(denied(format!("Nom de table ambigu : {table}."))),
        }
    }

    /// The schema (as permissions name it) and table a name designates, and
    /// its schema item when it exists.
    fn resolve<'a>(
        &self,
        schema: &'a DbSchema,
        name: &ObjectName,
    ) -> Result<(Option<String>, String, Option<&'a SchemaItem>), GuardError> {
        let mut p = parts(name)?;
        if p.len() == 3 {
            let db = p.remove(0);
            if matches!(self.driver, DbDriver::Mysql | DbDriver::Sqlite | DbDriver::Oracle)
                || !self.database.as_deref().is_some_and(|d| eq(d, &db))
            {
                return Err(denied(format!("Seule la base courante est accessible : {name}.")));
            }
        }
        let (want, table) = match p.as_slice() {
            [t] => (None, t.clone()),
            [s, t] => match self.driver {
                DbDriver::Mysql if self.database.as_deref().is_some_and(|d| eq(d, s)) => (None, t.clone()),
                DbDriver::Sqlite if eq(s, "main") => (None, t.clone()),
                DbDriver::Oracle if self.oracle_user.as_deref().is_some_and(|u| eq(u, s)) => (None, t.clone()),
                DbDriver::Mysql | DbDriver::Sqlite | DbDriver::Oracle => {
                    return Err(denied(format!("Seule la base courante est accessible : {name}.")))
                }
                _ => (Some(s.clone()), t.clone()),
            },
            _ => return Err(denied(format!("Nom d'objet non autorisé : {name}."))),
        };
        let item = self.find(schema, want.as_deref(), &table)?;
        Ok(match item {
            Some(item) => {
                let (s, t) = self.item_scope(item);
                (s, t, Some(item))
            }
            None => (want.or_else(|| self.default_schema()), table, None),
        })
    }

    fn level_of(&self, schema: Option<&str>, table: &str) -> TableAccess {
        self.access.table_access(self.database.as_deref(), schema, table)
    }

    fn require(&self, schema: &DbSchema, name: &ObjectName, needed: Access, must_exist: bool) -> Result<(), GuardError> {
        let (s, t, item) = self.resolve(schema, name)?;
        if must_exist && item.is_none() {
            return Err(GuardError::Unknown(name.to_string()));
        }
        let level = self.level_of(s.as_deref(), &t).level;
        if level < needed {
            let what = match needed {
                Access::Ddl => "modifier la structure de",
                Access::Write => "modifier les données de",
                _ => "lire",
            };
            return Err(denied(format!("Vous n'avez pas le droit de {what} la table {name}.")));
        }
        Ok(())
    }

    /// Checks one SQL text and returns what to run instead: the text itself
    /// when no table needed rewriting.
    pub fn rewrite(&self, sql: &str, schema: &DbSchema) -> Result<String, GuardError> {
        let d = dialect(self.driver);
        let mut statements = Parser::parse_sql(d.as_ref(), sql).map_err(|e| {
            denied(format!("Requête refusée : elle n'a pas pu être analysée pour vérifier vos droits ({e})."))
        })?;
        if statements.len() != 1 {
            return Err(denied("Requête refusée : une seule instruction à la fois avec des droits restreints."));
        }
        let mut statement = statements.pop().unwrap();
        let mut targets: Vec<*const TableFactor> = vec![];
        let kind = {
            let mut inner = &statement;
            while let ast::Statement::Explain { statement, .. } = inner {
                inner = statement;
            }
            match inner {
                ast::Statement::StartTransaction { .. } | ast::Statement::Commit { .. } | ast::Statement::Rollback { .. } => {
                    return Ok(sql.to_string())
                }
                ast::Statement::Query(_) => Kind::Read,
                ast::Statement::Insert(i) => {
                    if matches!(i.table, TableObject::TableFunction(_)) {
                        return Err(denied("Insertion dans une fonction refusée."));
                    }
                    Kind::Write
                }
                ast::Statement::Update(u) => {
                    if !u.table.joins.is_empty() {
                        return Err(denied("UPDATE sur plusieurs tables refusé avec des droits restreints."));
                    }
                    self.require_factor(schema, &u.table.relation)?;
                    targets.push(&u.table.relation);
                    Kind::Write
                }
                ast::Statement::Delete(del) => {
                    let from = match &del.from {
                        FromTable::WithFromKeyword(v) | FromTable::WithoutKeyword(v) => v,
                    };
                    if !del.tables.is_empty() || from.len() != 1 || !from[0].joins.is_empty() {
                        return Err(denied("DELETE sur plusieurs tables refusé avec des droits restreints."));
                    }
                    self.require_factor(schema, &from[0].relation)?;
                    targets.push(&from[0].relation);
                    Kind::Write
                }
                ast::Statement::Merge(m) => {
                    self.require_factor(schema, &m.table)?;
                    targets.push(&m.table);
                    Kind::Write
                }
                ast::Statement::CreateTable(c) => {
                    if c.clone.is_some() {
                        return Err(denied("CREATE TABLE … CLONE refusé avec des droits restreints."));
                    }
                    self.require(schema, &c.name, Access::Ddl, false)?;
                    Kind::Ddl
                }
                ast::Statement::CreateView(v) => {
                    self.require(schema, &v.name, Access::Ddl, false)?;
                    Kind::Ddl
                }
                ast::Statement::CreateIndex(i) => {
                    self.require(schema, &i.table_name, Access::Ddl, false)?;
                    Kind::Ddl
                }
                ast::Statement::AlterTable(a) => {
                    self.require(schema, &a.name, Access::Ddl, false)?;
                    Kind::Ddl
                }
                ast::Statement::Truncate(t) => {
                    for target in &t.table_names {
                        self.require(schema, &target.name, Access::Ddl, false)?;
                    }
                    Kind::Ddl
                }
                ast::Statement::Drop { object_type, names, .. } => {
                    if !matches!(object_type, ObjectType::Table | ObjectType::View | ObjectType::MaterializedView) {
                        return Err(denied("Seules les tables et vues peuvent être supprimées avec des droits restreints."));
                    }
                    for name in names {
                        self.require(schema, name, Access::Ddl, false)?;
                    }
                    Kind::Ddl
                }
                _ => return Err(denied("Instruction refusée avec des droits restreints.")),
            }
        };
        let mut v = Rewriter {
            guard: self,
            schema,
            dialect: d.as_ref(),
            kind,
            targets,
            ctes: vec![],
            in_factor: false,
            in_target: false,
            changed: false,
        };
        if let ControlFlow::Break(e) = statement.visit(&mut v) {
            return Err(e);
        }
        Ok(if v.changed { statement.to_string() } else { sql.to_string() })
    }

    fn require_factor(&self, schema: &DbSchema, factor: &TableFactor) -> Result<(), GuardError> {
        match factor {
            TableFactor::Table { name, args: None, .. } => self.require(schema, name, Access::Write, true),
            _ => Err(denied("Cible de modification non autorisée.")),
        }
    }

    fn literal(&self, s: &str) -> String {
        let escaped = s.replace('\'', "''");
        if self.driver == DbDriver::Mysql {
            format!("'{}'", escaped.replace('\\', "\\\\"))
        } else if self.driver == DbDriver::Mssql {
            format!("N'{escaped}'")
        } else {
            format!("'{escaped}'")
        }
    }

    fn truth(&self, v: bool) -> &'static str {
        if v {
            "1 = 1"
        } else {
            "1 = 0"
        }
    }

    /// One row policy as a condition; `1 = 0` when it cites an attribute the
    /// user lacks or cannot be compiled.
    fn policy_sql(&self, policy: &RowPolicy, item: &SchemaItem) -> String {
        let mut parts = vec![];
        for c in &policy.conditions {
            match self.condition_sql(c, item) {
                Ok(sql) => parts.push(sql),
                Err(()) => return self.truth(false).into(),
            }
        }
        if parts.is_empty() {
            return self.truth(true).into();
        }
        format!("({})", parts.join(if policy.any { " OR " } else { " AND " }))
    }

    fn condition_sql(&self, c: &dblumi_base::decide::RowCondition, item: &SchemaItem) -> Result<String, ()> {
        let column = item.columns.iter().find(|col| col.name == c.column).or_else(|| item.columns.iter().find(|col| eq(&col.name, &c.column))).ok_or(())?;
        let col = quote_ident(self.driver, &column.name);
        let kind = type_kind(&column.data_type);
        match c.op.as_str() {
            "empty" => return Ok(format!("{col} IS NULL")),
            "not_empty" => return Ok(format!("{col} IS NOT NULL")),
            _ => {}
        }
        let mut values = vec![];
        for raw in &c.values {
            let text = match raw {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                Value::Bool(b) => b.to_string(),
                _ => return Err(()),
            };
            let Some(substituted) = substitute(&text, &self.access.attributes) else {
                return Ok(self.truth(false).into());
            };
            let pieces: Vec<String> = if text.contains("{{") {
                substituted.split(',').map(|s| s.trim().to_string()).collect()
            } else {
                vec![substituted]
            };
            for p in pieces {
                values.push(self.typed_literal(kind, &p)?);
            }
        }
        let Some(first) = values.first().cloned() else { return Ok(self.truth(false).into()) };
        Ok(match c.op.as_str() {
            "eq" | "in" if values.len() == 1 => format!("{col} = {first}"),
            "eq" | "in" => format!("{col} IN ({})", values.join(", ")),
            "ne" | "not_in" if values.len() == 1 => format!("{col} <> {first}"),
            "ne" | "not_in" => format!("{col} NOT IN ({})", values.join(", ")),
            "gt" => format!("{col} > {first}"),
            "gte" => format!("{col} >= {first}"),
            "lt" => format!("{col} < {first}"),
            "lte" => format!("{col} <= {first}"),
            "contains" => {
                let needle = self.literal(&values_text(&c.values, &self.access.attributes).ok_or(())?);
                match self.driver {
                    DbDriver::Mysql => format!("LOCATE(LOWER({needle}), LOWER(CAST({col} AS CHAR))) > 0"),
                    DbDriver::Mssql => format!("CHARINDEX(LOWER({needle}), LOWER(CAST({col} AS NVARCHAR(MAX)))) > 0"),
                    DbDriver::Sqlite => format!("instr(lower(CAST({col} AS TEXT)), lower({needle})) > 0"),
                    DbDriver::Oracle => format!("INSTR(LOWER(TO_CHAR({col})), LOWER({needle})) > 0"),
                    DbDriver::Snowflake => format!("POSITION(LOWER({needle}), LOWER(CAST({col} AS VARCHAR))) > 0"),
                    DbDriver::Postgresql => format!("strpos(lower(CAST({col} AS text)), lower({needle})) > 0"),
                    _ => format!("strpos(lower(CAST({col} AS varchar)), lower({needle})) > 0"),
                }
            }
            _ => return Err(()),
        })
    }

    fn typed_literal(&self, kind: &str, value: &str) -> Result<String, ()> {
        let plain_dates = matches!(self.driver, DbDriver::Mssql | DbDriver::Sqlite);
        match kind {
            "number" => {
                let n: f64 = value.trim().replacen(',', ".", 1).parse().map_err(|_| ())?;
                if !n.is_finite() {
                    return Err(());
                }
                Ok(if n.fract() == 0.0 && n.abs() < 1e15 { format!("{}", n as i64) } else { format!("{n}") })
            }
            "boolean" => {
                let v = matches!(value.trim().to_lowercase().as_str(), "true" | "1" | "oui" | "yes");
                Ok(match self.driver {
                    DbDriver::Mssql | DbDriver::Oracle | DbDriver::Sqlite => (if v { "1" } else { "0" }).into(),
                    _ => (if v { "TRUE" } else { "FALSE" }).into(),
                })
            }
            "date" => {
                let day: String = value.trim().chars().take(10).collect();
                let ok = day.len() == 10
                    && day.chars().enumerate().all(|(i, c)| if i == 4 || i == 7 { c == '-' } else { c.is_ascii_digit() });
                if !ok {
                    return Err(());
                }
                Ok(if plain_dates { self.literal(&day) } else { format!("DATE {}", self.literal(&day)) })
            }
            "datetime" => {
                let v = value.trim().replacen('T', " ", 1);
                if v.len() < 10 || !v.chars().all(|c| c.is_ascii_digit() || " -:.".contains(c)) {
                    return Err(());
                }
                let v = if v.len() == 10 { format!("{v} 00:00:00") } else { v };
                Ok(if plain_dates { self.literal(&v) } else { format!("TIMESTAMP {}", self.literal(&v)) })
            }
            _ => Ok(self.literal(value)),
        }
    }

    /// `(SELECT <readable columns> FROM <name> WHERE <policies>) AS <alias>`.
    fn derived_sql(&self, name: &ObjectName, alias: &str, item: &SchemaItem, ta: &TableAccess) -> Result<String, GuardError> {
        if item.columns.is_empty() {
            return Err(denied(format!("Colonnes de {name} inconnues : lecture restreinte impossible.")));
        }
        let mut columns = vec![];
        for c in &item.columns {
            let quoted = quote_ident(self.driver, &c.name);
            match ta.columns.get(&c.name.to_lowercase()) {
                Some((ColumnAccess::Hidden, _)) => {}
                Some((ColumnAccess::Masked, mask)) => {
                    let mask = mask.as_deref().map(str::trim).filter(|m| !m.is_empty());
                    let expr = match mask {
                        Some(m) if !(m.contains(';') || m.contains("--") || m.contains("/*")) => format!("({m})"),
                        Some(_) => return Err(denied("Masque de colonne invalide.")),
                        None => self.literal("****"),
                    };
                    columns.push(format!("{expr} AS {quoted}"));
                }
                _ => columns.push(quoted),
            }
        }
        if columns.is_empty() {
            return Err(denied(format!("Aucune colonne lisible dans {name}.")));
        }
        let filter = match &ta.rows {
            None => String::new(),
            Some(policies) => {
                let parts: Vec<String> = policies.iter().map(|p| self.policy_sql(p, item)).collect();
                let cond = if parts.is_empty() { self.truth(false).to_string() } else { parts.join(" OR ") };
                format!(" WHERE {cond}")
            }
        };
        let as_kw = if self.driver == DbDriver::Oracle { "" } else { "AS " };
        Ok(format!("(SELECT {} FROM {name}{filter}) {as_kw}{alias}", columns.join(", ")))
    }
}

fn type_kind(data_type: &str) -> &'static str {
    let t = data_type.trim().to_lowercase();
    let starts = |prefixes: &[&str]| prefixes.iter().any(|p| t.starts_with(p));
    if starts(&["timestamp", "datetime", "smalldatetime"]) {
        "datetime"
    } else if t == "date" {
        "date"
    } else if starts(&["bool", "bit"]) {
        "boolean"
    } else if starts(&[
        "int", "integer", "bigint", "smallint", "tinyint", "mediumint", "numeric", "decimal", "number", "real", "double",
        "float", "money", "smallmoney", "serial", "bigserial", "int2", "int4", "int8", "float4", "float8",
    ]) && !t.starts_with("interval")
    {
        "number"
    } else {
        "text"
    }
}

static ATTRIBUTE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"\{\{\s*user\.([A-Za-z_][A-Za-z0-9_]*)\s*\}\}").unwrap());

/// `{{user.x}}` replaced by the user's attribute; `None` when one is missing.
pub fn substitute(value: &str, attributes: &HashMap<String, String>) -> Option<String> {
    let mut missing = false;
    let out = ATTRIBUTE.replace_all(value, |c: &regex::Captures| match attributes.get(&c[1]) {
        Some(v) => v.clone(),
        None => {
            missing = true;
            String::new()
        }
    });
    (!missing).then(|| out.into_owned())
}

fn values_text(values: &[Value], attributes: &HashMap<String, String>) -> Option<String> {
    let raw = match values.first()? {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    substitute(&raw, attributes)
}

struct Rewriter<'a> {
    guard: &'a Guard,
    schema: &'a DbSchema,
    dialect: &'a dyn Dialect,
    kind: Kind,
    targets: Vec<*const TableFactor>,
    /// The CTE names in scope, lower-cased.
    ctes: Vec<Vec<String>>,
    in_factor: bool,
    in_target: bool,
    changed: bool,
}

impl Rewriter<'_> {
    fn is_cte(&self, name: &ObjectName) -> bool {
        match name.0.as_slice() {
            [ObjectNamePart::Identifier(i)] => {
                let n = i.value.to_lowercase();
                self.ctes.iter().any(|scope| scope.contains(&n))
            }
            _ => false,
        }
    }

    fn check_set_expr(e: &SetExpr) -> Result<(), GuardError> {
        match e {
            SetExpr::Select(_) | SetExpr::Query(_) | SetExpr::Values(_) => Ok(()),
            SetExpr::SetOperation { left, right, .. } => {
                Self::check_set_expr(left)?;
                Self::check_set_expr(right)
            }
            _ => Err(denied("Construction de requête refusée avec des droits restreints.")),
        }
    }

    fn replace(&mut self, factor: &mut TableFactor) -> Result<(), GuardError> {
        let TableFactor::Table { name, alias, args, .. } = factor else { return Ok(()) };
        if args.is_some() {
            return Err(denied(format!("Fonction de table refusée : {name}.")));
        }
        if self.is_cte(name) {
            return Ok(());
        }
        let (s, t, item) = self.guard.resolve(self.schema, name)?;
        let Some(item) = item else { return Err(GuardError::Unknown(name.to_string())) };
        let ta = self.guard.level_of(s.as_deref(), &t);
        if !ta.level.reads() {
            return Err(denied(format!("Vous n'avez pas le droit de lire la table {name}.")));
        }
        if ta.is_plain() {
            return Ok(());
        }
        let alias = match alias {
            Some(a) if !a.columns.is_empty() => return Err(denied("Alias de colonnes refusé sur une table restreinte.")),
            Some(a) => a.name.to_string(),
            None => match name.0.last() {
                Some(ObjectNamePart::Identifier(i)) => i.to_string(),
                _ => return Err(denied("Nom de table non autorisé.")),
            },
        };
        let derived = self.guard.derived_sql(name, &alias, item, &ta)?;
        let sql = format!("SELECT * FROM {derived}");
        let parsed = Parser::parse_sql(self.dialect, &sql).map_err(|e| denied(format!("Règle de ligne ou masque invalide ({e}).")))?;
        let relation = match parsed.into_iter().next() {
            Some(ast::Statement::Query(q)) => match *q.body {
                SetExpr::Select(s) => s.from.into_iter().next().map(|f| f.relation),
                _ => None,
            },
            _ => None,
        };
        let Some(relation) = relation else { return Err(denied("Réécriture impossible.")) };
        *factor = relation;
        self.changed = true;
        Ok(())
    }
}

impl VisitorMut for Rewriter<'_> {
    type Break = GuardError;

    fn pre_visit_query(&mut self, query: &mut Query) -> ControlFlow<GuardError> {
        if let Err(e) = Self::check_set_expr(&query.body) {
            return ControlFlow::Break(e);
        }
        if let Some(with) = &query.with {
            let mut names = vec![];
            for cte in &with.cte_tables {
                let n = cte.alias.name.value.to_lowercase();
                let shadows = self.schema.tables.iter().any(|item| {
                    let (_, t) = self.guard.item_scope(item);
                    eq(&t, &n) || eq(&item.name, &n)
                });
                if shadows {
                    return ControlFlow::Break(denied(format!("Le nom de CTE {} masque une table : refusé.", cte.alias.name)));
                }
                names.push(n);
            }
            self.ctes.push(names);
        }
        ControlFlow::Continue(())
    }

    fn post_visit_query(&mut self, query: &mut Query) -> ControlFlow<GuardError> {
        if query.with.is_some() {
            self.ctes.pop();
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_select(&mut self, select: &mut Select) -> ControlFlow<GuardError> {
        if select.into.is_some() || !select.lateral_views.is_empty() {
            return ControlFlow::Break(denied("SELECT … INTO refusé avec des droits restreints."));
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_table_factor(&mut self, factor: &mut TableFactor) -> ControlFlow<GuardError> {
        match factor {
            TableFactor::Table { .. } => {
                if self.targets.contains(&(factor as *const TableFactor)) {
                    self.in_target = true;
                } else {
                    self.in_factor = true;
                }
                ControlFlow::Continue(())
            }
            TableFactor::Derived { .. } | TableFactor::NestedJoin { .. } => ControlFlow::Continue(()),
            _ => ControlFlow::Break(denied("Source de données refusée avec des droits restreints.")),
        }
    }

    fn pre_visit_relation(&mut self, relation: &mut ObjectName) -> ControlFlow<GuardError> {
        if std::mem::take(&mut self.in_target) || std::mem::take(&mut self.in_factor) {
            return ControlFlow::Continue(());
        }
        let needed = match self.kind {
            Kind::Read => return ControlFlow::Break(denied(format!("Référence refusée : {relation}."))),
            Kind::Write => Access::Write,
            Kind::Ddl => Access::Ddl,
        };
        match self.guard.require(self.schema, relation, needed, false) {
            Ok(()) => ControlFlow::Continue(()),
            Err(e) => ControlFlow::Break(e),
        }
    }

    fn post_visit_table_factor(&mut self, factor: &mut TableFactor) -> ControlFlow<GuardError> {
        if !matches!(factor, TableFactor::Table { .. }) || self.targets.contains(&(factor as *const TableFactor)) {
            return ControlFlow::Continue(());
        }
        match self.replace(factor) {
            Ok(()) => ControlFlow::Continue(()),
            Err(e) => ControlFlow::Break(e),
        }
    }

    fn pre_visit_expr(&mut self, expr: &mut Expr) -> ControlFlow<GuardError> {
        match expr {
            Expr::Function(f) => {
                let allowed = match f.name.0.as_slice() {
                    [ObjectNamePart::Identifier(i)] => FUNCTIONS.contains(&i.value.to_lowercase().as_str()),
                    _ => false,
                };
                if !allowed {
                    return ControlFlow::Break(denied(format!("Fonction refusée avec des droits restreints : {}.", f.name)));
                }
            }
            Expr::BinaryOp { op: BinaryOperator::Custom(_) | BinaryOperator::PGCustomBinaryOperator(_), .. } => {
                return ControlFlow::Break(denied("Opérateur refusé avec des droits restreints."));
            }
            _ => {}
        }
        ControlFlow::Continue(())
    }
}

/// The checks of a pool, shared with its sessions.
struct Core {
    inner: Arc<dyn DriverPool>,
    guard: Guard,
    cache_key: String,
    target: Option<String>,
}

impl Core {
    async fn schema(&self, target: Option<&str>, fresh: bool) -> DriverResult<Arc<DbSchema>> {
        let key = format!("{}\u{1f}{}", self.cache_key, target.unwrap_or_default());
        if !fresh {
            let cached = SCHEMAS.lock().unwrap().get(&key).filter(|(at, _)| at.elapsed() < SCHEMA_TTL).map(|(_, s)| s.clone());
            if let Some(s) = cached {
                return Ok(s);
            }
        }
        let schema = Arc::new(self.inner.schema(target).await?);
        SCHEMAS.lock().unwrap().insert(key, (Instant::now(), schema.clone()));
        Ok(schema)
    }

    async fn rewrite(&self, sql: &str, target: Option<&str>) -> DriverResult<String> {
        let schema = self.schema(target, false).await?;
        match self.guard.rewrite(sql, &schema) {
            Err(GuardError::Unknown(_)) => {
                let schema = self.schema(target, true).await?;
                Ok(self.guard.rewrite(sql, &schema)?)
            }
            other => Ok(other?),
        }
    }

    fn sql_only(&self) -> DriverResult<()> {
        if !self.guard.driver.is_sql() {
            return Err(forbidden("Droit insuffisant sur cette connexion."));
        }
        Ok(())
    }

    /// Non-SQL drivers know nothing finer than the connection.
    fn native_readable(&self) -> DriverResult<()> {
        if !self.guard.driver.is_sql() && (self.guard.access.has_finer_rules() || !self.guard.access.connection_level().reads()) {
            return Err(forbidden("Les droits par base, table, colonne ou ligne ne sont pas pris en charge pour ce type de connexion."));
        }
        Ok(())
    }
}

/// A pool whose statements go through the checks.
pub struct GuardedPool {
    core: Arc<Core>,
}

/// Wraps a pool for a user whose access is not unrestricted.
pub fn wrap(
    inner: Arc<dyn DriverPool>,
    access: Arc<ConnectionAccess>,
    cache_key: &str,
    target: Option<String>,
    oracle_user: Option<String>,
) -> Arc<dyn DriverPool> {
    let driver = inner.kind();
    let guard = Guard { database: permission_database(driver, target.as_deref()), access, driver, oracle_user };
    Arc::new(GuardedPool { core: Arc::new(Core { inner, guard, cache_key: cache_key.to_string(), target }) })
}

/// The highest guardrail level a native (MongoDB, Redis) statement may have
/// for this access; `None` when nothing may run.
pub fn native_limit(access: &ConnectionAccess) -> Option<u8> {
    if access.unrestricted() {
        return Some(u8::MAX);
    }
    if access.has_finer_rules() {
        return None;
    }
    match access.connection_level() {
        Access::Write => Some(2),
        Access::Read | Access::Restricted => Some(0),
        Access::Ddl => Some(u8::MAX),
        Access::None => None,
    }
}

impl GuardedPool {
    async fn check(&self, statement: &Statement, target: Option<&str>) -> DriverResult<Statement> {
        self.core.sql_only()?;
        match statement {
            Statement::Sql(sql) => Ok(Statement::Sql(self.core.rewrite(sql, target).await?)),
            Statement::Native(_) => Err(forbidden("Droit insuffisant sur cette connexion.")),
        }
    }

    fn table_scope(&self, table: &str) -> (Option<String>, String) {
        let item = SchemaItem {
            name: table.to_string(),
            kind: dblumi_driver::SchemaItemType::Table,
            comment: String::new(),
            columns: vec![],
            indexes: vec![],
            foreign_keys: vec![],
            schema: None,
        };
        self.core.guard.item_scope(&item)
    }
}

#[async_trait]
impl DriverPool for GuardedPool {
    fn kind(&self) -> DbDriver {
        self.core.inner.kind()
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    async fn ping(&self, target: Option<&str>) -> DriverResult<()> {
        self.core.inner.ping(target).await
    }

    async fn run_statement(&self, statement: &Statement, opts: &RunOptions) -> DriverResult<ExecutionResult> {
        let statement = self.check(statement, opts.target.as_deref()).await?;
        self.core.inner.run_statement(&statement, opts).await
    }

    async fn run_batch(&self, statements: &[Statement], opts: &BatchOptions, hooks: &mut dyn BatchHooks) -> DriverResult<()> {
        let mut checked = Vec::with_capacity(statements.len());
        for st in statements {
            checked.push(self.check(st, opts.target.as_deref()).await?);
        }
        self.core.inner.run_batch(&checked, opts, hooks).await
    }

    async fn count(&self, sql: &str, target: Option<&str>) -> DriverResult<Option<f64>> {
        let kind = self.kind();
        if !kind.is_sql() {
            self.core.native_readable()?;
            return self.core.inner.count(sql, target).await;
        }
        let Some(count_sql) = build_count_sql(kind, sql) else { return Ok(None) };
        if detect_guardrail(sql, Some(kind)).level > 0 {
            return Ok(None);
        }
        let opts = RunOptions { limit: 1, offset: 0, sort: vec![], target: target.map(str::to_string) };
        let result = self.run_statement(&Statement::Sql(count_sql), &opts).await?;
        Ok(match result.rows.first().and_then(|r| r.get("total")) {
            None | Some(Value::Null) => None,
            Some(v) => Some(js_to_number(v)).filter(|n| n.is_finite()),
        })
    }

    async fn schema(&self, target: Option<&str>) -> DriverResult<DbSchema> {
        self.core.native_readable()?;
        let mut schema = (*self.core.schema(target, true).await?).clone();
        let guard = &self.core.guard;
        schema.tables.retain_mut(|item| {
            let ta = guard.item_access(item);
            if !ta.level.reads() {
                return false;
            }
            if !ta.is_plain() {
                item.columns.retain(|c| ta.column(&c.name) != ColumnAccess::Hidden);
            }
            true
        });
        if guard.access.has_finer_rules() {
            schema.functions.clear();
        }
        Ok(schema)
    }

    async fn table_count(&self, table: &str, target: Option<&str>) -> DriverResult<f64> {
        self.core.native_readable()?;
        let (schema, name) = self.table_scope(table);
        let ta = self.core.guard.level_of(schema.as_deref(), &name);
        if !ta.level.reads() {
            return Err(forbidden("Vous n'avez pas le droit de lire cette table."));
        }
        if ta.is_plain() || !self.kind().is_sql() {
            return self.core.inner.table_count(table, target).await;
        }
        let kind = self.kind();
        let alias = if kind == DbDriver::Oracle { "\"total\"" } else { "total" };
        let count_fn = if kind == DbDriver::Mssql { "COUNT_BIG(*)" } else { "COUNT(*)" };
        let sql = format!("SELECT {count_fn} AS {alias} FROM {}", dblumi_driver::quote_table(kind, table));
        let opts = RunOptions { limit: 1, offset: 0, sort: vec![], target: target.map(str::to_string) };
        let result = self.run_statement(&Statement::Sql(sql), &opts).await?;
        Ok(match result.rows.first().and_then(|r| r.get("total")) {
            None | Some(Value::Null) => 0.0,
            Some(v) => js_to_number(v),
        })
    }

    async fn function_info(&self, name: &str) -> DriverResult<Option<Value>> {
        if self.core.guard.access.has_finer_rules() || !self.core.guard.access.connection_level().reads() {
            return Err(forbidden("Droit insuffisant sur cette connexion."));
        }
        self.core.inner.function_info(name).await
    }

    async fn table_structure(&self, schema: Option<&str>, table: &str, target: Option<&str>) -> DriverResult<TableStructure> {
        self.core.native_readable()?;
        let scope = schema.map(str::to_string).or_else(|| self.core.guard.default_schema());
        let ta = self.core.guard.level_of(scope.as_deref(), table);
        if !ta.level.reads() {
            return Err(forbidden("Vous n'avez pas le droit de lire cette table."));
        }
        let mut s = self.core.inner.table_structure(schema, table, target).await?;
        if !ta.is_plain() {
            s.columns.retain(|c| ta.column(&c.name) != ColumnAccess::Hidden);
        }
        Ok(s)
    }

    async fn list_databases(&self, target: Option<&str>) -> DriverResult<Vec<String>> {
        let driver = self.kind();
        let mut dbs = self.core.inner.list_databases(target).await?;
        let access = &self.core.guard.access;
        dbs.retain(|d| permission_database(driver, Some(d)).is_none_or(|p| access.database_visible(&p)));
        Ok(dbs)
    }

    async fn create_database(&self, _name: &str) -> DriverResult<()> {
        Err(forbidden("Droit insuffisant sur cette connexion."))
    }

    async fn drop_database(&self, _name: &str) -> DriverResult<()> {
        Err(forbidden("Droit insuffisant sur cette connexion."))
    }

    async fn rename_database(&self, _from: &str, _to: &str) -> DriverResult<()> {
        Err(forbidden("Droit insuffisant sur cette connexion."))
    }

    async fn stats(&self, target: Option<&str>) -> DriverResult<Value> {
        self.core.inner.stats(target).await
    }

    /// The server's sessions show every query: not for finer-grained access.
    async fn activity(&self) -> DriverResult<dblumi_driver::activity::Activity> {
        let access = &self.core.guard.access;
        if access.has_finer_rules() || !access.connection_level().reads() {
            return Err(forbidden("Droit insuffisant sur cette connexion."));
        }
        self.core.inner.activity().await
    }

    async fn end_session(&self, _id: &str, _action: dblumi_driver::activity::SessionAction) -> DriverResult<()> {
        Err(forbidden("Droit insuffisant sur cette connexion."))
    }

    async fn dump_table(&self, table: &str, include_data: bool, target: Option<&str>) -> DriverResult<String> {
        self.core.native_readable()?;
        let (schema, name) = self.table_scope(table);
        let ta = self.core.guard.level_of(schema.as_deref(), &name);
        if !ta.level.reads() || !ta.is_plain() {
            return Err(forbidden(&format!("Export refusé : accès restreint à la table {table}.")));
        }
        self.core.inner.dump_table(table, include_data, target).await
    }

    async fn session(&self) -> DriverResult<Box<dyn Session>> {
        self.core.sql_only()?;
        let inner = self.core.inner.session().await?;
        Ok(Box::new(GuardedSession { inner, core: self.core.clone() }))
    }

    async fn close(&self) {}
}

struct GuardedSession {
    inner: Box<dyn Session>,
    core: Arc<Core>,
}

#[async_trait]
impl Session for GuardedSession {
    async fn query(&mut self, sql: &str, params: &[Value]) -> DriverResult<ExecutionResult> {
        let sql = self.core.rewrite(sql, self.core.target.as_deref()).await?;
        self.inner.query(&sql, params).await
    }

    async fn close(self: Box<Self>, discard: bool) {
        self.inner.close(discard).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dblumi_base::decide::{ColumnRule, Grant, Principal, RowCondition};
    use dblumi_driver::{SchemaColumn, SchemaItemType};
    use serde_json::json;

    fn item(name: &str, columns: &[(&str, &str)]) -> SchemaItem {
        SchemaItem {
            name: name.into(),
            kind: SchemaItemType::Table,
            comment: String::new(),
            columns: columns
                .iter()
                .map(|(n, t)| SchemaColumn { name: n.to_string(), data_type: t.to_string(), nullable: true, primary_key: false })
                .collect(),
            indexes: vec![],
            foreign_keys: vec![],
            schema: None,
        }
    }

    fn schema() -> DbSchema {
        DbSchema {
            tables: vec![
                item("people", &[("id", "INTEGER"), ("name", "TEXT"), ("salary", "REAL"), ("region", "TEXT")]),
                item("secret", &[("id", "INTEGER"), ("code", "TEXT")]),
                item("orders", &[("id", "INTEGER"), ("person_id", "INTEGER")]),
            ],
            functions: vec![],
        }
    }

    fn grant(table: &str, access: Access) -> Grant {
        Grant { group_id: "g".into(), database: String::new(), schema: String::new(), table: table.into(), access }
    }

    fn guard(grants: Vec<Grant>) -> Guard {
        let mut a = ConnectionAccess {
            principal: Principal { groups: vec!["g".into()], ..Default::default() },
            grants,
            ..Default::default()
        };
        a.columns = vec![
            ColumnRule {
                group_id: "g".into(),
                database: String::new(),
                schema: String::new(),
                table: "people".into(),
                column: "salary".into(),
                access: ColumnAccess::Hidden,
                mask: None,
            },
            ColumnRule {
                group_id: "g".into(),
                database: String::new(),
                schema: String::new(),
                table: "people".into(),
                column: "name".into(),
                access: ColumnAccess::Masked,
                mask: None,
            },
        ];
        a.rows = vec![RowPolicy {
            id: "p".into(),
            group_id: "g".into(),
            database: String::new(),
            schema: String::new(),
            table: "people".into(),
            any: false,
            conditions: vec![RowCondition { column: "region".into(), op: "in".into(), values: vec![json!("{{user.region}}")] }],
        }];
        a.attributes.insert("region".into(), "north, east".into());
        Guard { access: Arc::new(a), driver: DbDriver::Sqlite, database: None, oracle_user: None }
    }

    fn g() -> Guard {
        guard(vec![grant("", Access::Read), grant("people", Access::Restricted), grant("secret", Access::None), grant("orders", Access::Write)])
    }

    #[test]
    fn rewrites_restricted_tables() {
        let out = g().rewrite("SELECT * FROM people p WHERE p.id > 1", &schema()).unwrap();
        assert!(out.contains("SELECT \"id\", '****' AS \"name\", \"region\" FROM people WHERE (\"region\" IN ('north', 'east'))"), "{out}");
        assert!(!out.contains("salary"));
        assert!(out.contains(") AS p"), "{out}");
        let plain = "select id from orders";
        assert_eq!(g().rewrite(plain, &schema()).unwrap(), plain);
    }

    #[test]
    fn refuses_what_it_cannot_check() {
        let s = schema();
        let refused = |sql: &str| g().rewrite(sql, &s).unwrap_err();
        assert!(matches!(refused("SELECT * FROM secret"), GuardError::Denied(_)));
        assert!(matches!(refused("SELECT * FROM unknown_t"), GuardError::Unknown(_)));
        refused("SELECT 1; SELECT 2");
        refused("SELEC nonsense");
        refused("WITH people AS (SELECT 1) SELECT * FROM people");
        refused("SELECT my_func(id) FROM orders");
        refused("UPDATE people SET name = 'x'");
        refused("DELETE FROM secret");
        refused("CREATE TABLE t2 (id int)");
        refused("SELECT * INTO copy FROM orders");
        refused("PRAGMA table_info(people)");
        refused("SELECT * FROM other.people");
        assert!(g().rewrite("UPDATE orders SET person_id = 1 WHERE id IN (SELECT id FROM people)", &s).unwrap().contains("'****'"));
        assert!(g().rewrite("INSERT INTO orders (id) VALUES (1)", &s).is_ok());
        assert!(g().rewrite("WITH x AS (SELECT id FROM orders) SELECT * FROM x", &s).is_ok());
        assert!(g().rewrite("SELECT count(*) FROM (SELECT * FROM people) AS _cnt", &s).unwrap().contains("WHERE"));
    }

    #[test]
    fn missing_attributes_close_the_rows() {
        let mut gd = g();
        Arc::get_mut(&mut gd.access).unwrap().attributes.clear();
        let out = gd.rewrite("SELECT id FROM people", &schema()).unwrap();
        assert!(out.contains("WHERE (1 = 0)"), "{out}");
    }
}
