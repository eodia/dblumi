//! What the comparison reads from a database: one schema (PostgreSQL / SQL
//! Server schema, MySQL database, Oracle owner, SQLite file), with what the
//! shared `DbSchema` of the schema browser lacks (defaults, auto-increment,
//! generated columns, named primary keys, unique and check constraints, index
//! methods, view definitions, comments, PostgreSQL enums and sequences), and
//! the statements of a migration.

use std::collections::HashSet;
use std::sync::LazyLock;

use dblumi_engine::dblumi_driver::{quote_ident, DbDriver};
use regex::Regex;
use serde::Serialize;

/// A computed column: `GENERATED ALWAYS AS (expression) STORED | VIRTUAL`.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Generated {
    pub expression: String,
    pub stored: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Column {
    pub name: String,
    /// The full native type (`varchar(50)`, `numeric(10,2)`, `NVARCHAR(MAX)`…).
    pub data_type: String,
    pub nullable: bool,
    /// The default as SQL text, ready to follow `DEFAULT`.
    pub default: Option<String>,
    /// How the column numbers itself (`serial`, `identity`, `always`,
    /// `auto_increment`, `autoincrement`), `None` when it does not.
    pub auto_increment: Option<String>,
    /// SQL Server: the name of the default constraint (dropped before the
    /// default or the column changes).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generated: Option<Generated>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    /// MySQL: `ON UPDATE CURRENT_TIMESTAMP…`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_update: Option<String>,
    /// MySQL: the collation when it is not the table's default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collation: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrimaryKey {
    pub name: Option<String>,
    pub columns: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Index {
    pub name: String,
    /// Column names, or SQL expressions already quoted when `raw`.
    pub columns: Vec<String>,
    pub unique: bool,
    /// A `UNIQUE` constraint rather than a plain index.
    pub constraint: bool,
    /// `columns` are SQL text to emit as is (PostgreSQL, MySQL prefixes, DESC keys).
    pub raw: bool,
    /// Access method / kind when not the default: `gin`, `FULLTEXT`, `CLUSTERED`…
    pub method: Option<String>,
    /// Partial index condition.
    pub predicate: Option<String>,
    /// SQLite: the `CREATE INDEX` statement itself.
    pub definition: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForeignKey {
    pub name: String,
    pub columns: Vec<String>,
    /// The schema of the referenced table when it is not the compared one.
    pub ref_schema: Option<String>,
    pub ref_table: String,
    pub ref_columns: Vec<String>,
    /// `CASCADE`, `SET NULL`, `SET DEFAULT`, `RESTRICT`; `None` = NO ACTION.
    pub on_delete: Option<String>,
    pub on_update: Option<String>,
}

/// A `CHECK` constraint; `expression` is the condition, without `CHECK`.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    pub name: String,
    pub expression: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Table {
    pub name: String,
    pub columns: Vec<Column>,
    pub primary_key: Option<PrimaryKey>,
    pub indexes: Vec<Index>,
    pub foreign_keys: Vec<ForeignKey>,
    pub checks: Vec<Check>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
}

impl Table {
    pub fn column(&self, name: &str) -> Option<&Column> {
        self.columns.iter().find(|c| c.name == name)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub name: String,
    /// The query (PostgreSQL, MySQL, Oracle) or the whole `CREATE VIEW`
    /// statement (SQL Server, SQLite: see [`View::full_statement`]).
    pub definition: String,
    pub materialized: bool,
    pub full_statement: bool,
}

/// A PostgreSQL enum type, its labels in order.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnumType {
    pub name: String,
    pub values: Vec<String>,
}

/// A PostgreSQL sequence not owned by a column (serial and identity
/// sequences come with their column).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sequence {
    pub name: String,
    pub data_type: Option<String>,
    pub start: Option<i64>,
    pub increment: Option<i64>,
    pub min_value: Option<i64>,
    pub max_value: Option<i64>,
    pub cycle: bool,
}

/// One side of a comparison.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    /// The schema / database / owner that was read (`main` for SQLite).
    pub schema: String,
    pub tables: Vec<Table>,
    pub views: Vec<View>,
    pub enums: Vec<EnumType>,
    pub sequences: Vec<Sequence>,
}

impl Snapshot {
    pub fn table(&self, name: &str) -> Option<&Table> {
        self.tables.iter().find(|t| t.name == name)
    }

    /// The source as if it lived in `target_schema`: the references to its own
    /// objects written `schema.object` (view definitions, defaults, types,
    /// generated columns, checks) name the target schema instead, so a
    /// comparison of two schemas does not see differences there and the script
    /// creates nothing in the source schema. Only qualified names of objects
    /// of the snapshot are rewritten (a table alias equal to the schema name is
    /// left alone).
    pub fn retargeted(&self, driver: DbDriver, target_schema: &str) -> Snapshot {
        let mut snap = self.clone();
        if self.schema.is_empty() || self.schema == target_schema || driver == DbDriver::Sqlite {
            return snap;
        }
        let names: HashSet<String> = self
            .tables
            .iter()
            .map(|t| t.name.clone())
            .chain(self.views.iter().map(|v| v.name.clone()))
            .chain(self.enums.iter().map(|e| e.name.clone()))
            .chain(self.sequences.iter().map(|s| s.name.clone()))
            .map(|n| fold(driver, &n))
            .collect();
        let s = regex::escape(&self.schema);
        let case = if driver == DbDriver::Postgresql { "" } else { "(?i)" };
        let Ok(re) = Regex::new(&format!(
            r#"{case}(?:"{s}"|\[{s}\]|`{s}`|\b{s})\.("(?:[^"]|"")+"|\[[^\]]+\]|`[^`]+`|[A-Za-z_][A-Za-z0-9_$#]*)"#
        )) else {
            return snap;
        };
        let target = quote_ident(driver, target_schema);
        let rewrite = |text: &str| -> String {
            re.replace_all(text, |c: &regex::Captures| {
                let ident = &c[1];
                let bare = ident.trim_matches(|ch| matches!(ch, '"' | '[' | ']' | '`'));
                if names.contains(&fold(driver, bare)) {
                    format!("{target}.{ident}")
                } else {
                    c[0].to_string()
                }
            })
            .into_owned()
        };
        for t in &mut snap.tables {
            for c in &mut t.columns {
                c.data_type = rewrite(&c.data_type);
                c.default = c.default.as_deref().map(&rewrite);
                if let Some(g) = &mut c.generated {
                    g.expression = rewrite(&g.expression);
                }
            }
            for ch in &mut t.checks {
                ch.expression = rewrite(&ch.expression);
            }
            for i in &mut t.indexes {
                if i.raw {
                    i.columns = i.columns.iter().map(|c| rewrite(c)).collect();
                }
                i.predicate = i.predicate.as_deref().map(&rewrite);
            }
        }
        for v in &mut snap.views {
            v.definition = rewrite(&v.definition);
        }
        snap.schema = target_schema.to_string();
        snap
    }
}

fn fold(driver: DbDriver, name: &str) -> String {
    if driver == DbDriver::Postgresql {
        name.to_string()
    } else {
        name.to_lowercase()
    }
}

/// `true` when `text` mentions the identifier `name` (bare or quoted).
pub fn mentions(text: &str, name: &str) -> bool {
    static CACHE: LazyLock<std::sync::Mutex<std::collections::HashMap<String, Regex>>> =
        LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let Ok(mut cache) = CACHE.lock() else { return text.to_lowercase().contains(&name.to_lowercase()) };
    if cache.len() > 4096 {
        cache.clear();
    }
    let re = cache.entry(name.to_string()).or_insert_with(|| {
        Regex::new(&format!(r#"(?i)(?:^|[^A-Za-z0-9_$#]){}(?:[^A-Za-z0-9_$#]|$)"#, regex::escape(name)))
            .unwrap_or_else(|_| Regex::new("$^").expect("valid regex"))
    });
    re.is_match(text)
}

// ── Migration statements ─────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RiskLevel {
    Info,
    Warning,
    Danger,
}

/// What may go wrong when a statement runs (French message for the UI).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Risk {
    pub level: RiskLevel,
    pub message: String,
}

impl Risk {
    pub fn info(message: impl Into<String>) -> Self {
        Self { level: RiskLevel::Info, message: message.into() }
    }

    pub fn warning(message: impl Into<String>) -> Self {
        Self { level: RiskLevel::Warning, message: message.into() }
    }

    pub fn danger(message: impl Into<String>) -> Self {
        Self { level: RiskLevel::Danger, message: message.into() }
    }

    /// The highest level of both, their messages joined.
    pub fn merge(a: Option<Risk>, b: Option<Risk>) -> Option<Risk> {
        match (a, b) {
            (None, x) | (x, None) => x,
            (Some(a), Some(b)) => Some(Risk { level: a.level.max(b.level), message: format!("{} {}", a.message, b.message) }),
        }
    }
}

/// One statement of a migration, in execution order.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Statement {
    pub id: String,
    /// Complete SQL, without the trailing `;`.
    pub sql: String,
    /// `create_table`, `add_column`, `drop_index`, `insert`…
    pub kind: &'static str,
    /// `schema.object` on the target (`""` for session settings).
    pub object: String,
    /// Written as a comment in the script, not meant to run (drops left out).
    pub commented: bool,
    pub risk: Option<Risk>,
}

/// A generated migration: its statements and the script text built from them.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Migration {
    pub script: String,
    pub statements: Vec<Statement>,
}

enum Line {
    Section(String),
    Note(String),
    Stmt(usize),
}

/// Builds the statements and the script text together.
pub struct ScriptBuilder {
    lines: Vec<Line>,
    pub statements: Vec<Statement>,
}

impl Default for ScriptBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl ScriptBuilder {
    pub fn new() -> Self {
        Self { lines: vec![], statements: vec![] }
    }

    pub fn section(&mut self, title: impl Into<String>) {
        self.lines.push(Line::Section(title.into()));
    }

    /// A comment line of the script (something to do by hand…).
    pub fn note(&mut self, text: impl Into<String>) {
        self.lines.push(Line::Note(text.into()));
    }

    pub fn push(&mut self, kind: &'static str, object: impl Into<String>, sql: impl Into<String>, commented: bool, risk: Option<Risk>) {
        let sql = sql.into().trim().trim_end_matches(';').trim_end().to_string();
        self.statements.push(Statement {
            id: format!("s{}", self.statements.len() + 1),
            sql,
            kind,
            object: object.into(),
            commented,
            risk,
        });
        self.lines.push(Line::Stmt(self.statements.len() - 1));
    }

    pub fn executable(&self) -> usize {
        self.statements.iter().filter(|s| !s.commented).count()
    }

    pub fn has_notes(&self) -> bool {
        self.lines.iter().any(|l| matches!(l, Line::Note(_)))
    }

    /// The script: `header` lines, then each section, note and statement
    /// (`;`-terminated, commented out when not meant to run, preceded by its risk).
    pub fn finish(self, header: Vec<String>, empty_message: &str) -> Migration {
        let mut out = header;
        if self.statements.is_empty() && !self.has_notes() {
            out.push(String::new());
            out.push(format!("-- {empty_message}"));
        }
        for line in &self.lines {
            match line {
                Line::Section(title) => {
                    out.push(String::new());
                    out.push(format!("-- {}", one_line(title)));
                }
                Line::Note(text) => out.push(format!("-- {}", one_line(text))),
                Line::Stmt(i) => {
                    let s = &self.statements[*i];
                    if let Some(risk) = &s.risk {
                        let tag = match risk.level {
                            RiskLevel::Danger => "DANGER",
                            RiskLevel::Warning => "ATTENTION",
                            RiskLevel::Info => "INFO",
                        };
                        out.push(format!("-- [{tag}] {}", one_line(&risk.message)));
                    }
                    let sql = format!("{};", s.sql);
                    if s.commented {
                        out.extend(sql.lines().map(|l| format!("-- {l}")));
                    } else {
                        out.push(sql);
                    }
                }
            }
        }
        let mut script = out.join("\n");
        script.push('\n');
        Migration { script, statements: self.statements }
    }
}

fn one_line(s: &str) -> String {
    s.replace(['\r', '\n'], " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retargets_qualified_names_of_own_objects() {
        let snap = Snapshot {
            schema: "app".into(),
            tables: vec![Table {
                name: "users".into(),
                columns: vec![Column {
                    name: "mood".into(),
                    data_type: "app.mood".into(),
                    default: Some("nextval('app.ids'::regclass)".into()),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            views: vec![View {
                name: "v".into(),
                definition: "SELECT app.id FROM app.users app JOIN \"app\".\"users\" u ON true".into(),
                ..Default::default()
            }],
            enums: vec![EnumType { name: "mood".into(), values: vec![] }],
            sequences: vec![Sequence { name: "ids".into(), ..Default::default() }],
        };
        let r = snap.retargeted(DbDriver::Postgresql, "staging");
        assert_eq!(r.schema, "staging");
        assert_eq!(r.tables[0].columns[0].data_type, "\"staging\".mood");
        assert_eq!(r.tables[0].columns[0].default.as_deref(), Some("nextval('\"staging\".ids'::regclass)"));
        // `app.id` is an alias reference: kept.
        assert_eq!(r.views[0].definition, "SELECT app.id FROM \"staging\".users app JOIN \"staging\".\"users\" u ON true");
        assert_eq!(snap.retargeted(DbDriver::Postgresql, "app"), snap);
    }

    #[test]
    fn mssql_retarget_is_case_insensitive() {
        let snap = Snapshot {
            schema: "dbo".into(),
            views: vec![View { name: "v".into(), definition: "CREATE VIEW [dbo].[v] AS SELECT * FROM DBO.Users".into(), full_statement: true, ..Default::default() }],
            tables: vec![Table { name: "users".into(), ..Default::default() }],
            ..Default::default()
        };
        let r = snap.retargeted(DbDriver::Mssql, "sales");
        assert_eq!(r.views[0].definition, "CREATE VIEW [sales].[v] AS SELECT * FROM [sales].Users");
    }

    #[test]
    fn mentions_identifiers() {
        assert!(mentions("SELECT * FROM users u", "users"));
        assert!(mentions("SELECT * FROM \"users\"", "users"));
        assert!(mentions("([price]>(0))", "price"));
        assert!(!mentions("SELECT * FROM users_old", "users"));
    }

    #[test]
    fn builder_renders_risks_and_comments() {
        let mut b = ScriptBuilder::new();
        b.section("Tables");
        b.push("drop_table", "public.t", "DROP TABLE \"t\";", true, Some(Risk::danger("Supprime la table t.")));
        b.note("à faire à la main");
        b.push("add_column", "public.u", "ALTER TABLE u ADD COLUMN c int", false, None);
        let m = b.finish(vec!["-- head".into()], "Rien.");
        assert_eq!(m.statements[0].id, "s1");
        assert_eq!(m.statements[0].sql, "DROP TABLE \"t\"");
        assert_eq!(
            m.script,
            "-- head\n\n-- Tables\n-- [DANGER] Supprime la table t.\n-- DROP TABLE \"t\";\n-- à faire à la main\nALTER TABLE u ADD COLUMN c int;\n"
        );
        assert!(ScriptBuilder::new().finish(vec![], "Rien.").script.contains("-- Rien."));
        assert_eq!(Risk::merge(Some(Risk::info("a")), Some(Risk::warning("b"))).map(|r| r.level), Some(RiskLevel::Warning));
    }
}