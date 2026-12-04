//! The difference between two [`Snapshot`]s, seen from the target: `added` =
//! only in the source (to create on the target), `removed` = only in the
//! target, `modified`, `identical`.

use std::sync::LazyLock;

use dblumi_engine::dblumi_driver::DbDriver;
use regex::Regex;
use serde::Serialize;

use crate::model::{Check, Column, EnumType, ForeignKey, Index, PrimaryKey, Sequence, Snapshot, Table, View};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Added,
    Removed,
    Modified,
    Identical,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnDiff {
    pub name: String,
    pub status: Status,
    /// What differs: `type`, `nullable`, `default`, `autoIncrement`,
    /// `generated`, `comment`, `collation`.
    pub changes: Vec<&'static str>,
    pub source: Option<Column>,
    pub target: Option<Column>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemDiff<T> {
    pub name: String,
    pub status: Status,
    pub source: Option<T>,
    pub target: Option<T>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TableDiff {
    pub name: String,
    pub status: Status,
    pub columns: Vec<ColumnDiff>,
    pub primary_key: Option<ItemDiff<PrimaryKey>>,
    pub indexes: Vec<ItemDiff<Index>>,
    pub foreign_keys: Vec<ItemDiff<ForeignKey>>,
    pub checks: Vec<ItemDiff<Check>>,
    /// The table comment, when a side has one.
    pub comment: Option<ItemDiff<String>>,
}

impl TableDiff {
    pub fn is_changed(&self) -> bool {
        self.status != Status::Identical
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewDiff {
    pub name: String,
    pub status: Status,
    pub materialized: bool,
    pub source: Option<String>,
    pub target: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Summary {
    pub added: usize,
    pub removed: usize,
    pub modified: usize,
    pub identical: usize,
}

impl Summary {
    fn count(&mut self, status: Status) {
        match status {
            Status::Added => self.added += 1,
            Status::Removed => self.removed += 1,
            Status::Modified => self.modified += 1,
            Status::Identical => self.identical += 1,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaDiff {
    pub tables: Vec<TableDiff>,
    pub views: Vec<ViewDiff>,
    /// PostgreSQL enum types.
    pub enums: Vec<ItemDiff<EnumType>>,
    /// PostgreSQL sequences not owned by a column.
    pub sequences: Vec<ItemDiff<Sequence>>,
    pub summary: Summary,
}

// ── Normalisation ────────────────────────────

static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());
static PAREN_SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*([(,])\s*|\s+(\))").unwrap());
static MYSQL_INT_WIDTH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b(tinyint|smallint|mediumint|int|integer|bigint)\(\d+\)").unwrap());

fn collapse(s: &str) -> String {
    SPACES.replace_all(s.trim(), " ").into_owned()
}

/// Types compare case-insensitively, spaces aside; MySQL integer display
/// widths (`int(11)`, gone in MySQL 8) are ignored.
pub fn normalize_type(driver: DbDriver, t: &str) -> String {
    let t = PAREN_SPACES.replace_all(&collapse(t).to_lowercase(), "$1$2").into_owned();
    if driver == DbDriver::Mysql {
        return MYSQL_INT_WIDTH.replace_all(&t, "$1").into_owned();
    }
    t
}

/// `(expr)` → `expr` while the outer parentheses wrap the whole expression.
pub fn strip_parens(mut s: &str) -> &str {
    loop {
        let t = s.trim();
        if !(t.starts_with('(') && t.ends_with(')')) {
            return t;
        }
        let mut depth = 0i32;
        let mut quoted = false;
        for (i, ch) in t.char_indices() {
            match ch {
                '\'' => quoted = !quoted,
                '(' if !quoted => depth += 1,
                ')' if !quoted => {
                    depth -= 1;
                    if depth == 0 && i != t.len() - 1 {
                        return t;
                    }
                }
                _ => {}
            }
        }
        s = &t[1..t.len() - 1];
    }
}

/// Defaults compare without wrapping parentheses (`((0))` on SQL Server),
/// spaces aside, keywords case-insensitively (literals keep their case).
pub fn normalize_default(d: &str) -> String {
    let s = collapse(strip_parens(d));
    let s = if s.contains('\'') { s } else { s.to_lowercase() };
    match s.as_str() {
        "current_timestamp()" | "now()" => "current_timestamp".into(),
        _ => s,
    }
}

fn normalize_sql(s: &str) -> String {
    collapse(s.trim().trim_end_matches(';'))
}

/// Check and generation expressions: outer parentheses, spaces and the case
/// of keywords aside.
pub fn normalize_expr(s: &str) -> String {
    let mut out = String::new();
    let mut quoted = false;
    for ch in strip_parens(s).chars() {
        if ch == '\'' {
            quoted = !quoted;
        }
        if quoted || ch == '\'' {
            out.push(ch);
        } else if !ch.is_whitespace() {
            out.extend(ch.to_lowercase());
        }
    }
    out
}

fn check_eq(a: &Check, b: &Check) -> bool {
    normalize_expr(&a.expression) == normalize_expr(&b.expression)
}

fn enum_eq(a: &EnumType, b: &EnumType) -> bool {
    a.values == b.values
}

/// Sequences compare their settings, not their current value nor their start.
fn sequence_eq(a: &Sequence, b: &Sequence) -> bool {
    a.data_type == b.data_type && a.increment == b.increment && a.min_value == b.min_value && a.max_value == b.max_value && a.cycle == b.cycle
}

fn same_columns(a: &[String], b: &[String], raw: bool) -> bool {
    if raw {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| collapse(x).eq_ignore_ascii_case(&collapse(y)))
    } else {
        a == b
    }
}

fn index_eq(a: &Index, b: &Index) -> bool {
    if let (Some(x), Some(y)) = (&a.definition, &b.definition) {
        return normalize_sql(x).eq_ignore_ascii_case(&normalize_sql(y));
    }
    same_columns(&a.columns, &b.columns, a.raw || b.raw)
        && a.unique == b.unique
        && a.method.as_deref().map(str::to_lowercase) == b.method.as_deref().map(str::to_lowercase)
        && a.predicate.as_deref().map(normalize_sql) == b.predicate.as_deref().map(normalize_sql)
}

fn fk_eq(a: &ForeignKey, b: &ForeignKey) -> bool {
    a.columns == b.columns
        && a.ref_schema == b.ref_schema
        && a.ref_table == b.ref_table
        && a.ref_columns == b.ref_columns
        && a.on_delete == b.on_delete
        && a.on_update == b.on_update
}

fn column_changes(driver: DbDriver, s: &Column, t: &Column) -> Vec<&'static str> {
    let mut changes = Vec::new();
    if normalize_type(driver, &s.data_type) != normalize_type(driver, &t.data_type) {
        changes.push("type");
    }
    if s.nullable != t.nullable {
        changes.push("nullable");
    }
    if s.default.as_deref().map(normalize_default) != t.default.as_deref().map(normalize_default)
        || s.on_update.as_deref().map(normalize_default) != t.on_update.as_deref().map(normalize_default)
    {
        changes.push("default");
    }
    if s.auto_increment.is_some() != t.auto_increment.is_some() {
        changes.push("autoIncrement");
    }
    let generated = |c: &Column| c.generated.as_ref().map(|g| (normalize_expr(&g.expression), g.stored));
    if generated(s) != generated(t) {
        changes.push("generated");
    }
    if s.comment.as_deref().unwrap_or("") != t.comment.as_deref().unwrap_or("") {
        changes.push("comment");
    }
    if s.collation.as_deref().map(str::to_lowercase) != t.collation.as_deref().map(str::to_lowercase) {
        changes.push("collation");
    }
    changes
}

/// Pairs named items: by name first, then the leftovers that are equal under
/// another name (generated constraint names differ between databases).
fn pair_items<T: Clone>(source: &[T], target: &[T], name: impl Fn(&T) -> &str, eq: impl Fn(&T, &T) -> bool) -> Vec<ItemDiff<T>> {
    let mut out = Vec::new();
    let mut used = vec![false; target.len()];
    let mut unmatched = Vec::new();
    for s in source {
        match target.iter().position(|t| name(t) == name(s)) {
            Some(i) => {
                used[i] = true;
                let status = if eq(s, &target[i]) { Status::Identical } else { Status::Modified };
                out.push(ItemDiff { name: name(s).to_string(), status, source: Some(s.clone()), target: Some(target[i].clone()) });
            }
            None => unmatched.push(s),
        }
    }
    for s in unmatched {
        let twin = target.iter().enumerate().position(|(i, t)| !used[i] && eq(s, t));
        match twin {
            Some(i) => {
                used[i] = true;
                out.push(ItemDiff {
                    name: name(s).to_string(),
                    status: Status::Identical,
                    source: Some(s.clone()),
                    target: Some(target[i].clone()),
                });
            }
            None => out.push(ItemDiff { name: name(s).to_string(), status: Status::Added, source: Some(s.clone()), target: None }),
        }
    }
    for (i, t) in target.iter().enumerate() {
        if !used[i] {
            out.push(ItemDiff { name: name(t).to_string(), status: Status::Removed, source: None, target: Some(t.clone()) });
        }
    }
    out
}

/// Pairs named objects by name only (their names are chosen, not generated).
fn pair_by_name<T: Clone>(source: &[T], target: &[T], name: impl Fn(&T) -> &str, eq: impl Fn(&T, &T) -> bool) -> Vec<ItemDiff<T>> {
    let mut out: Vec<ItemDiff<T>> = source
        .iter()
        .map(|s| {
            let t = target.iter().find(|t| name(t) == name(s));
            let status = match t {
                None => Status::Added,
                Some(t) if eq(s, t) => Status::Identical,
                Some(_) => Status::Modified,
            };
            ItemDiff { name: name(s).to_string(), status, source: Some(s.clone()), target: t.cloned() }
        })
        .collect();
    for t in target.iter().filter(|t| !source.iter().any(|s| name(s) == name(t))) {
        out.push(ItemDiff { name: name(t).to_string(), status: Status::Removed, source: None, target: Some(t.clone()) });
    }
    out
}

fn diff_table(driver: DbDriver, s: Option<&Table>, t: Option<&Table>) -> TableDiff {
    let empty = Table::default();
    let (src, tgt) = (s.unwrap_or(&empty), t.unwrap_or(&empty));
    let name = s.or(t).map(|x| x.name.clone()).unwrap_or_default();

    let mut columns = Vec::new();
    for sc in &src.columns {
        match tgt.column(&sc.name) {
            Some(tc) => {
                let changes = column_changes(driver, sc, tc);
                let status = if changes.is_empty() { Status::Identical } else { Status::Modified };
                columns.push(ColumnDiff { name: sc.name.clone(), status, changes, source: Some(sc.clone()), target: Some(tc.clone()) });
            }
            None => columns.push(ColumnDiff {
                name: sc.name.clone(),
                status: Status::Added,
                changes: vec![],
                source: Some(sc.clone()),
                target: None,
            }),
        }
    }
    for tc in &tgt.columns {
        if src.column(&tc.name).is_none() {
            columns.push(ColumnDiff {
                name: tc.name.clone(),
                status: Status::Removed,
                changes: vec![],
                source: None,
                target: Some(tc.clone()),
            });
        }
    }

    let primary_key = match (&src.primary_key, &tgt.primary_key) {
        (None, None) => None,
        (sp, tp) => {
            let status = match (sp, tp) {
                (Some(a), Some(b)) if a.columns == b.columns => Status::Identical,
                (Some(_), Some(_)) => Status::Modified,
                (Some(_), None) => Status::Added,
                _ => Status::Removed,
            };
            let pk_name = sp.as_ref().or(tp.as_ref()).and_then(|p| p.name.clone()).unwrap_or_else(|| "PRIMARY KEY".into());
            Some(ItemDiff { name: pk_name, status, source: sp.clone(), target: tp.clone() })
        }
    };
    let indexes = pair_items(&src.indexes, &tgt.indexes, |i| &i.name, index_eq);
    let foreign_keys = pair_items(&src.foreign_keys, &tgt.foreign_keys, |f| &f.name, fk_eq);
    let checks = pair_items(&src.checks, &tgt.checks, |c| &c.name, check_eq);
    let comment = match (s.and(src.comment.as_ref()), t.and(tgt.comment.as_ref())) {
        (None, None) => None,
        (sc, tc) => {
            let status = match (sc, tc) {
                (Some(a), Some(b)) if a == b => Status::Identical,
                (Some(_), Some(_)) => Status::Modified,
                (Some(_), None) => Status::Added,
                _ => Status::Removed,
            };
            Some(ItemDiff { name: "COMMENT".into(), status, source: sc.cloned(), target: tc.cloned() })
        }
    };

    let status = match (s, t) {
        (Some(_), None) => Status::Added,
        (None, _) => Status::Removed,
        _ => {
            let changed = columns.iter().any(|c| c.status != Status::Identical)
                || primary_key.as_ref().is_some_and(|p| p.status != Status::Identical)
                || indexes.iter().any(|i| i.status != Status::Identical)
                || foreign_keys.iter().any(|f| f.status != Status::Identical)
                || checks.iter().any(|c| c.status != Status::Identical)
                || comment.as_ref().is_some_and(|c| c.status != Status::Identical);
            if changed {
                Status::Modified
            } else {
                Status::Identical
            }
        }
    };
    TableDiff { name, status, columns, primary_key, indexes, foreign_keys, checks, comment }
}

fn diff_view(s: Option<&View>, t: Option<&View>) -> ViewDiff {
    let status = match (s, t) {
        (Some(_), None) => Status::Added,
        (None, _) => Status::Removed,
        (Some(a), Some(b)) => {
            if normalize_sql(&a.definition) == normalize_sql(&b.definition) && a.materialized == b.materialized {
                Status::Identical
            } else {
                Status::Modified
            }
        }
    };
    let any = s.or(t);
    ViewDiff {
        name: any.map(|v| v.name.clone()).unwrap_or_default(),
        status,
        materialized: any.is_some_and(|v| v.materialized),
        source: s.map(|v| v.definition.clone()),
        target: t.map(|v| v.definition.clone()),
    }
}

/// Compares two snapshots of the same driver. Tables and views are listed in
/// source order, then the target-only ones.
pub fn diff(driver: DbDriver, source: &Snapshot, target: &Snapshot, include_views: bool) -> SchemaDiff {
    let mut summary = Summary::default();
    let mut tables = Vec::new();
    for s in &source.tables {
        tables.push(diff_table(driver, Some(s), target.table(&s.name)));
    }
    for t in &target.tables {
        if source.table(&t.name).is_none() {
            tables.push(diff_table(driver, None, Some(t)));
        }
    }
    let mut views = Vec::new();
    if include_views {
        for s in &source.views {
            views.push(diff_view(Some(s), target.views.iter().find(|v| v.name == s.name)));
        }
        for t in &target.views {
            if !source.views.iter().any(|v| v.name == t.name) {
                views.push(diff_view(None, Some(t)));
            }
        }
    }
    let enums = pair_by_name(&source.enums, &target.enums, |e| &e.name, enum_eq);
    let sequences = pair_by_name(&source.sequences, &target.sequences, |s| &s.name, sequence_eq);
    for status in tables
        .iter()
        .map(|t| t.status)
        .chain(views.iter().map(|v| v.status))
        .chain(enums.iter().map(|e| e.status))
        .chain(sequences.iter().map(|s| s.status))
    {
        summary.count(status);
    }
    SchemaDiff { tables, views, enums, sequences, summary }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn col(name: &str, ty: &str, nullable: bool) -> Column {
        Column { name: name.into(), data_type: ty.into(), nullable, ..Default::default() }
    }

    fn table(name: &str, columns: Vec<Column>) -> Table {
        Table {
            name: name.into(),
            primary_key: Some(PrimaryKey { name: Some(format!("{name}_pkey")), columns: vec![columns[0].name.clone()] }),
            columns,
            ..Default::default()
        }
    }

    fn snap(tables: Vec<Table>) -> Snapshot {
        Snapshot { schema: "public".into(), tables, ..Default::default() }
    }

    #[test]
    fn identical_schemas() {
        let s = snap(vec![table("a", vec![col("id", "integer", false), col("n", "text", true)])]);
        let d = diff(DbDriver::Postgresql, &s, &s.clone(), true);
        assert_eq!(d.summary, Summary { added: 0, removed: 0, modified: 0, identical: 1 });
        assert_eq!(d.tables[0].status, Status::Identical);
        assert!(d.tables[0].columns.iter().all(|c| c.status == Status::Identical));
    }

    #[test]
    fn tables_only_on_one_side() {
        let s = snap(vec![table("a", vec![col("id", "integer", false)]), table("b", vec![col("id", "integer", false)])]);
        let t = snap(vec![table("b", vec![col("id", "integer", false)]), table("c", vec![col("id", "integer", false)])]);
        let d = diff(DbDriver::Postgresql, &s, &t, true);
        let statuses: Vec<(&str, Status)> = d.tables.iter().map(|t| (t.name.as_str(), t.status)).collect();
        assert_eq!(statuses, [("a", Status::Added), ("b", Status::Identical), ("c", Status::Removed)]);
        assert_eq!(d.summary, Summary { added: 1, removed: 1, modified: 0, identical: 1 });
    }

    #[test]
    fn column_changes_are_listed() {
        let mut changed = col("n", "varchar(20)", false);
        changed.default = Some("'x'".into());
        let s = snap(vec![table("a", vec![col("id", "integer", false), changed, col("added", "text", true)])]);
        let t = snap(vec![table("a", vec![col("id", "integer", false), col("n", "text", true), col("gone", "text", true)])]);
        let d = diff(DbDriver::Postgresql, &s, &t, true);
        let a = &d.tables[0];
        assert_eq!(a.status, Status::Modified);
        let cols: Vec<(&str, Status, Vec<&str>)> = a.columns.iter().map(|c| (c.name.as_str(), c.status, c.changes.clone())).collect();
        assert_eq!(
            cols,
            [
                ("id", Status::Identical, vec![]),
                ("n", Status::Modified, vec!["type", "nullable", "default"]),
                ("added", Status::Added, vec![]),
                ("gone", Status::Removed, vec![]),
            ]
        );
    }

    #[test]
    fn types_and_defaults_are_normalised() {
        assert_eq!(normalize_type(DbDriver::Mysql, "INT(11) unsigned"), "int unsigned");
        assert_eq!(normalize_type(DbDriver::Postgresql, "numeric( 10 , 2 )"), "numeric(10,2)");
        assert_eq!(normalize_type(DbDriver::Postgresql, "int(11)"), "int(11)");
        assert_eq!(normalize_default("((0))"), "0");
        assert_eq!(normalize_default("(getdate())"), "getdate()");
        assert_eq!(normalize_default("('a') + ('b')"), "('a') + ('b')");
        assert_eq!(normalize_default("CURRENT_TIMESTAMP()"), "current_timestamp");
        assert_eq!(normalize_default("'Abc'"), "'Abc'");
        let mut a = col("c", "int(11)", true);
        let mut b = col("c", "int", true);
        a.default = Some("((1))".into());
        b.default = Some("1".into());
        assert!(column_changes(DbDriver::Mysql, &a, &b).is_empty());
        b.auto_increment = Some("auto_increment".into());
        assert_eq!(column_changes(DbDriver::Mysql, &a, &b), ["autoIncrement"]);
    }

    #[test]
    fn primary_key_changes() {
        let mut s = table("a", vec![col("id", "integer", false), col("k", "integer", false)]);
        let mut t = s.clone();
        t.primary_key = None;
        let d = diff_table(DbDriver::Postgresql, Some(&s), Some(&t));
        assert_eq!(d.primary_key.as_ref().map(|p| p.status), Some(Status::Added));
        assert_eq!(d.status, Status::Modified);
        s.primary_key = Some(PrimaryKey { name: Some("pk".into()), columns: vec!["id".into(), "k".into()] });
        t.primary_key = Some(PrimaryKey { name: Some("other_name".into()), columns: vec!["id".into()] });
        let d = diff_table(DbDriver::Postgresql, Some(&s), Some(&t));
        assert_eq!(d.primary_key.as_ref().map(|p| p.status), Some(Status::Modified));
        // Only the columns matter: generated names differ between servers.
        t.primary_key = Some(PrimaryKey { name: Some("PK__a__123".into()), columns: vec!["id".into(), "k".into()] });
        let d = diff_table(DbDriver::Postgresql, Some(&s), Some(&t));
        assert_eq!(d.status, Status::Identical);
    }

    #[test]
    fn indexes_pair_by_name_then_by_definition() {
        let idx = |name: &str, cols: &[&str], unique: bool| Index {
            name: name.into(),
            columns: cols.iter().map(|c| c.to_string()).collect(),
            unique,
            ..Default::default()
        };
        let mut s = table("a", vec![col("id", "integer", false)]);
        let mut t = s.clone();
        s.indexes = vec![idx("i_same", &["x"], false), idx("i_changed", &["x"], true), idx("i_new", &["y"], false), idx("UQ_1", &["z"], true)];
        t.indexes = vec![idx("i_same", &["x"], false), idx("i_changed", &["x"], false), idx("i_old", &["w"], false), idx("UQ_2", &["z"], true)];
        let d = diff_table(DbDriver::Mssql, Some(&s), Some(&t));
        let got: Vec<(&str, Status)> = d.indexes.iter().map(|i| (i.name.as_str(), i.status)).collect();
        assert_eq!(
            got,
            [
                ("i_same", Status::Identical),
                ("i_changed", Status::Modified),
                ("i_new", Status::Added),
                ("UQ_1", Status::Identical),
                ("i_old", Status::Removed),
            ]
        );
    }

    #[test]
    fn foreign_keys_compare_actions() {
        let fk = |on_delete: Option<&str>| ForeignKey {
            name: "fk".into(),
            columns: vec!["b_id".into()],
            ref_table: "b".into(),
            ref_columns: vec!["id".into()],
            on_delete: on_delete.map(str::to_string),
            ..Default::default()
        };
        let mut s = table("a", vec![col("id", "integer", false)]);
        let mut t = s.clone();
        s.foreign_keys = vec![fk(Some("CASCADE"))];
        t.foreign_keys = vec![fk(None)];
        let d = diff_table(DbDriver::Postgresql, Some(&s), Some(&t));
        assert_eq!(d.foreign_keys[0].status, Status::Modified);
        t.foreign_keys = vec![fk(Some("CASCADE"))];
        assert_eq!(diff_table(DbDriver::Postgresql, Some(&s), Some(&t)).status, Status::Identical);
    }

    #[test]
    fn views_compare_definitions() {
        let v = |name: &str, def: &str| View { name: name.into(), definition: def.into(), ..Default::default() };
        let mut s = snap(vec![]);
        let mut t = snap(vec![]);
        s.views = vec![v("same", "SELECT 1;"), v("changed", "SELECT 1"), v("new", "SELECT 2")];
        t.views = vec![v("same", " SELECT   1 "), v("changed", "SELECT 2"), v("old", "SELECT 3")];
        let d = diff(DbDriver::Postgresql, &s, &t, true);
        let got: Vec<(&str, Status)> = d.views.iter().map(|v| (v.name.as_str(), v.status)).collect();
        assert_eq!(
            got,
            [("same", Status::Identical), ("changed", Status::Modified), ("new", Status::Added), ("old", Status::Removed)]
        );
        assert!(diff(DbDriver::Postgresql, &s, &t, false).views.is_empty());
    }

    #[test]
    fn checks_generated_and_comments() {
        let mut s = table("a", vec![col("id", "integer", false), col("price", "numeric", true)]);
        let mut t = s.clone();
        s.checks = vec![Check { name: "a_price_check".into(), expression: "(price > 0)".into() }];
        t.checks = vec![Check { name: "CK__a__price__1234".into(), expression: "price>0".into() }];
        assert_eq!(diff_table(DbDriver::Postgresql, Some(&s), Some(&t)).status, Status::Identical);
        t.checks[0].expression = "price >= 0".into();
        let d = diff_table(DbDriver::Postgresql, Some(&s), Some(&t));
        let got: Vec<(&str, Status)> = d.checks.iter().map(|c| (c.name.as_str(), c.status)).collect();
        assert_eq!(got, [("a_price_check", Status::Added), ("CK__a__price__1234", Status::Removed)]);

        let mut a = col("total", "integer", true);
        let mut b = a.clone();
        a.generated = Some(crate::model::Generated { expression: "(qty * price)".into(), stored: true });
        b.generated = Some(crate::model::Generated { expression: "qty*price".into(), stored: true });
        assert!(column_changes(DbDriver::Postgresql, &a, &b).is_empty());
        b.generated = None;
        b.comment = Some("x".into());
        assert_eq!(column_changes(DbDriver::Postgresql, &a, &b), ["generated", "comment"]);

        s.comment = Some("Tarifs".into());
        let d = diff_table(DbDriver::Postgresql, Some(&s), Some(&s.clone()));
        assert_eq!(d.comment.as_ref().map(|c| c.status), Some(Status::Identical));
        let mut t = s.clone();
        t.comment = None;
        let d = diff_table(DbDriver::Postgresql, Some(&s), Some(&t));
        assert_eq!((d.status, d.comment.map(|c| c.status)), (Status::Modified, Some(Status::Added)));
    }

    #[test]
    fn enums_and_sequences_pair_by_name() {
        let mut s = snap(vec![]);
        let mut t = snap(vec![]);
        s.enums = vec![EnumType { name: "mood".into(), values: vec!["a".into(), "b".into()] }, EnumType { name: "new".into(), values: vec![] }];
        t.enums = vec![EnumType { name: "mood".into(), values: vec!["a".into()] }];
        s.sequences = vec![Sequence { name: "ids".into(), increment: Some(1), start: Some(1), ..Default::default() }];
        t.sequences = vec![Sequence { name: "ids".into(), increment: Some(1), start: Some(500), ..Default::default() }, Sequence { name: "old".into(), ..Default::default() }];
        let d = diff(DbDriver::Postgresql, &s, &t, true);
        let e: Vec<(&str, Status)> = d.enums.iter().map(|x| (x.name.as_str(), x.status)).collect();
        assert_eq!(e, [("mood", Status::Modified), ("new", Status::Added)]);
        let q: Vec<(&str, Status)> = d.sequences.iter().map(|x| (x.name.as_str(), x.status)).collect();
        assert_eq!(q, [("ids", Status::Identical), ("old", Status::Removed)]);
        assert_eq!(d.summary, Summary { added: 1, removed: 1, modified: 1, identical: 1 });
    }
}
