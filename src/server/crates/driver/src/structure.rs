//! Detailed structure of one table for the structure editor
//! (`GET /connections/:id/tables/:table/structure`): columns with defaults and
//! identity, primary key, indexes, foreign keys and triggers.
//!
//! Each driver runs its catalog queries with the column aliases documented on
//! [`assemble`] and hands the rows over; the grouping (one row per index /
//! foreign-key column) is shared here.

use serde::Serialize;
use serde_json::Value;

use crate::{DriverError, DriverResult, Row};

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TableStructure {
    pub schema: Option<String>,
    pub name: String,
    pub columns: Vec<StructureColumn>,
    pub primary_key: Option<StructurePrimaryKey>,
    pub indexes: Vec<StructureIndex>,
    pub foreign_keys: Vec<StructureForeignKey>,
    pub triggers: Vec<StructureTrigger>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StructureColumn {
    pub name: String,
    /// Full type as written in DDL (`varchar(255)`, `numeric(10,2)`).
    pub data_type: String,
    pub nullable: bool,
    /// Default expression as the server prints it (`'x'::text`, `0`, `getdate()`).
    pub default: Option<String>,
    /// SQL Server: name of the default constraint (dropped before a change).
    pub default_constraint: Option<String>,
    pub identity: bool,
    pub primary_key: bool,
    pub comment: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StructurePrimaryKey {
    pub name: Option<String>,
    pub columns: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StructureIndex {
    pub name: String,
    /// Key columns in order; an expression for expression parts.
    pub columns: Vec<String>,
    /// SQL Server `INCLUDE` columns.
    pub include: Vec<String>,
    pub unique: bool,
    /// Backs the primary key.
    pub primary: bool,
    /// Backs a constraint (primary key, unique): dropped with `DROP CONSTRAINT`.
    pub constraint: bool,
    /// Access method / index type (`btree`, `BTREE`, `NONCLUSTERED`…).
    pub method: Option<String>,
    /// Partial index predicate.
    #[serde(rename = "where")]
    pub where_clause: Option<String>,
    /// Full definition when the server provides it.
    pub definition: Option<String>,
    /// One of the parts is an expression, not a plain column.
    pub expression: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StructureForeignKey {
    pub name: String,
    pub columns: Vec<String>,
    pub referenced_schema: Option<String>,
    pub referenced_table: String,
    pub referenced_columns: Vec<String>,
    pub on_delete: Option<String>,
    pub on_update: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StructureTrigger {
    pub name: String,
    /// `BEFORE`, `AFTER` or `INSTEAD OF`.
    pub timing: String,
    /// `INSERT`, `UPDATE`, `DELETE`, `TRUNCATE`.
    pub events: Vec<String>,
    /// `ROW` or `STATEMENT`.
    pub level: Option<String>,
    pub enabled: bool,
    pub definition: Option<String>,
    /// PostgreSQL: the trigger function and its definition.
    pub function: Option<String>,
    pub function_definition: Option<String>,
}

/// Text of a cell: strings as is, numbers and bools printed, null/empty → `None`.
pub fn text(row: &Row, key: &str) -> Option<String> {
    match row.get(key)? {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        other => Some(other.to_string()),
    }
}

fn trimmed(row: &Row, key: &str) -> Option<String> {
    text(row, key).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Tolerant boolean: `true`, non-zero numbers, `1`/`YES`/`Y`/`t`/`true`.
pub fn flag(row: &Row, key: &str) -> bool {
    match row.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => {
            matches!(s.trim().to_ascii_lowercase().as_str(), "1" | "yes" | "y" | "t" | "true" | "enabled")
        }
        _ => false,
    }
}

fn number(row: &Row, key: &str) -> f64 {
    match row.get(key) {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0.0),
        Some(Value::Bool(true)) => 1.0,
        _ => 0.0,
    }
}

/// Removes the parentheses SQL Server wraps defaults in: `((0))` → `0`,
/// `(getdate())` → `getdate()`, but `(1)+(2)` stays.
pub fn strip_outer_parens(s: &str) -> String {
    let mut s = s.trim();
    while s.starts_with('(') && s.ends_with(')') {
        let inner = &s[1..s.len() - 1];
        let mut depth = 0i32;
        let mut balanced = true;
        let mut in_str = false;
        for c in inner.chars() {
            match c {
                '\'' => in_str = !in_str,
                '(' if !in_str => depth += 1,
                ')' if !in_str => {
                    depth -= 1;
                    if depth < 0 {
                        balanced = false;
                        break;
                    }
                }
                _ => {}
            }
        }
        if !balanced || depth != 0 {
            break;
        }
        s = inner.trim();
    }
    s.to_string()
}

/// Splits `INSERT, UPDATE` / `INSERT OR UPDATE` into upper-case events.
pub fn split_events(s: &str) -> Vec<String> {
    s.replace(" OR ", ",")
        .replace(" or ", ",")
        .split(',')
        .map(|e| e.trim().to_ascii_uppercase())
        .filter(|e| !e.is_empty())
        .collect()
}

/// Builds a [`TableStructure`] from catalog rows.
///
/// - `columns`, in table order: `column_name`, `data_type`, `is_nullable`,
///   `column_default`, `default_constraint`, `is_identity`, `column_comment`,
///   `pk_ordinal` (position in the primary key, 0/null when not part of it),
///   `pk_name`.
/// - `indexes`, one row per index part in key order: `index_name`,
///   `column_name` (null for an expression), `column_expression`, `is_unique`,
///   `is_primary`, `is_constraint`, `index_type`, `filter_condition`,
///   `index_definition`, `is_included`.
/// - `foreign_keys`, one row per column in order: `constraint_name`,
///   `column_name`, `referenced_schema`, `referenced_table`,
///   `referenced_column`, `on_delete`, `on_update`.
/// - `triggers`: `trigger_name`, `timing`, `events` (`,` or ` OR ` separated),
///   `level`, `enabled`, `definition`, `function_name`, `function_definition`.
///
/// No column means the table does not exist: a "not found" error.
pub fn assemble(
    schema: Option<String>,
    name: &str,
    columns: &[Row],
    indexes: &[Row],
    foreign_keys: &[Row],
    triggers: &[Row],
) -> DriverResult<TableStructure> {
    if columns.is_empty() {
        return Err(DriverError::new(format!("Table « {name} » introuvable.")).with_code("NOT_FOUND"));
    }

    let mut pk: Vec<(f64, String)> = Vec::new();
    let mut pk_name = None;
    let cols = columns
        .iter()
        .map(|r| {
            let col_name = text(r, "column_name").unwrap_or_default();
            let ordinal = number(r, "pk_ordinal");
            if ordinal > 0.0 {
                pk.push((ordinal, col_name.clone()));
                if pk_name.is_none() {
                    pk_name = trimmed(r, "pk_name");
                }
            }
            StructureColumn {
                data_type: text(r, "data_type").unwrap_or_default(),
                nullable: flag(r, "is_nullable"),
                default: trimmed(r, "column_default"),
                default_constraint: trimmed(r, "default_constraint"),
                identity: flag(r, "is_identity"),
                primary_key: ordinal > 0.0,
                comment: trimmed(r, "column_comment"),
                name: col_name,
            }
        })
        .collect();
    pk.sort_by(|a, b| a.0.total_cmp(&b.0));
    let primary_key = (!pk.is_empty())
        .then(|| StructurePrimaryKey { name: pk_name, columns: pk.into_iter().map(|(_, c)| c).collect() });

    let mut idx: Vec<StructureIndex> = Vec::new();
    for r in indexes {
        let index_name = text(r, "index_name").unwrap_or_default();
        let pos = match idx.iter().position(|i| i.name == index_name) {
            Some(p) => p,
            None => {
                idx.push(StructureIndex {
                    name: index_name,
                    unique: flag(r, "is_unique"),
                    primary: flag(r, "is_primary"),
                    constraint: flag(r, "is_constraint"),
                    method: trimmed(r, "index_type"),
                    where_clause: trimmed(r, "filter_condition"),
                    definition: trimmed(r, "index_definition"),
                    ..Default::default()
                });
                idx.len() - 1
            }
        };
        let entry = &mut idx[pos];
        match trimmed(r, "column_name") {
            Some(c) if flag(r, "is_included") => entry.include.push(c),
            Some(c) => entry.columns.push(c),
            None => {
                if let Some(e) = trimmed(r, "column_expression") {
                    entry.columns.push(e);
                }
                entry.expression = true;
            }
        }
    }

    let mut fks: Vec<StructureForeignKey> = Vec::new();
    for r in foreign_keys {
        let fk_name = text(r, "constraint_name").unwrap_or_default();
        let pos = match fks.iter().position(|f| f.name == fk_name) {
            Some(p) => p,
            None => {
                fks.push(StructureForeignKey {
                    name: fk_name,
                    referenced_schema: trimmed(r, "referenced_schema"),
                    referenced_table: text(r, "referenced_table").unwrap_or_default(),
                    on_delete: trimmed(r, "on_delete").map(|s| s.to_ascii_uppercase()),
                    on_update: trimmed(r, "on_update").map(|s| s.to_ascii_uppercase()),
                    ..Default::default()
                });
                fks.len() - 1
            }
        };
        if let Some(c) = trimmed(r, "column_name") {
            fks[pos].columns.push(c);
        }
        if let Some(c) = trimmed(r, "referenced_column") {
            fks[pos].referenced_columns.push(c);
        }
    }

    let trg = triggers
        .iter()
        .map(|r| StructureTrigger {
            name: text(r, "trigger_name").unwrap_or_default(),
            timing: trimmed(r, "timing").map(|s| s.to_ascii_uppercase()).unwrap_or_default(),
            events: split_events(&text(r, "events").unwrap_or_default()),
            level: trimmed(r, "level").map(|s| s.to_ascii_uppercase()),
            enabled: flag(r, "enabled"),
            definition: trimmed(r, "definition"),
            function: trimmed(r, "function_name"),
            function_definition: trimmed(r, "function_definition"),
        })
        .collect();

    Ok(TableStructure {
        schema,
        name: name.to_string(),
        columns: cols,
        primary_key,
        indexes: idx,
        foreign_keys: fks,
        triggers: trg,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(v: Value) -> Row {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn flags_are_tolerant() {
        let r = row(json!({"a": true, "b": 1, "c": "YES", "d": "t", "e": "N", "f": 0, "g": null, "h": "0"}));
        assert!(flag(&r, "a") && flag(&r, "b") && flag(&r, "c") && flag(&r, "d"));
        assert!(!flag(&r, "e") && !flag(&r, "f") && !flag(&r, "g") && !flag(&r, "h") && !flag(&r, "missing"));
    }

    #[test]
    fn strips_balanced_outer_parens_only() {
        assert_eq!(strip_outer_parens("((0))"), "0");
        assert_eq!(strip_outer_parens("(getdate())"), "getdate()");
        assert_eq!(strip_outer_parens("(N'a)b')"), "N'a)b'");
        assert_eq!(strip_outer_parens("(1)+(2)"), "(1)+(2)");
    }

    #[test]
    fn splits_events() {
        assert_eq!(split_events("INSERT OR UPDATE"), vec!["INSERT", "UPDATE"]);
        assert_eq!(split_events("insert,delete"), vec!["INSERT", "DELETE"]);
    }

    #[test]
    fn assembles_rows() {
        let cols = [
            row(json!({"column_name": "b", "data_type": "int", "is_nullable": "NO", "pk_ordinal": 2, "pk_name": "pk_t"})),
            row(json!({"column_name": "a", "data_type": "text", "is_nullable": "YES", "column_default": " 'x' ", "pk_ordinal": 1})),
            row(json!({"column_name": "c", "data_type": "int", "is_nullable": 1, "is_identity": true, "pk_ordinal": null})),
        ];
        let idx = [
            row(json!({"index_name": "i1", "column_name": "a", "is_unique": 1, "filter_condition": "a > 0"})),
            row(json!({"index_name": "i1", "column_name": "b"})),
            row(json!({"index_name": "i1", "column_name": "c", "is_included": 1})),
            row(json!({"index_name": "i2", "column_name": null, "column_expression": "lower(a)"})),
        ];
        let fks = [
            row(json!({"constraint_name": "fk", "column_name": "a", "referenced_table": "p", "referenced_column": "x", "on_delete": "cascade"})),
            row(json!({"constraint_name": "fk", "column_name": "b", "referenced_table": "p", "referenced_column": "y"})),
        ];
        let trg = [row(json!({"trigger_name": "t", "timing": "before", "events": "INSERT OR UPDATE", "enabled": "O"}))];
        let s = assemble(None, "t", &cols, &idx, &fks, &trg).unwrap();
        let pk = s.primary_key.unwrap();
        assert_eq!(pk.columns, vec!["a", "b"]);
        assert_eq!(pk.name.as_deref(), Some("pk_t"));
        assert_eq!(s.columns[1].default.as_deref(), Some("'x'"));
        assert!(!s.columns[0].nullable && s.columns[1].nullable && s.columns[2].identity);
        assert_eq!(s.indexes.len(), 2);
        assert_eq!(s.indexes[0].columns, vec!["a", "b"]);
        assert_eq!(s.indexes[0].include, vec!["c"]);
        assert_eq!(s.indexes[0].where_clause.as_deref(), Some("a > 0"));
        assert!(s.indexes[1].expression);
        assert_eq!(s.indexes[1].columns, vec!["lower(a)"]);
        assert_eq!(s.foreign_keys[0].referenced_columns, vec!["x", "y"]);
        assert_eq!(s.foreign_keys[0].on_delete.as_deref(), Some("CASCADE"));
        assert_eq!(s.triggers[0].events, vec!["INSERT", "UPDATE"]);
        assert_eq!(s.triggers[0].timing, "BEFORE");
    }

    #[test]
    fn missing_table_is_not_found() {
        let e = assemble(None, "t", &[], &[], &[], &[]).unwrap_err();
        assert_eq!(e.code.as_deref(), Some("NOT_FOUND"));
    }
}
