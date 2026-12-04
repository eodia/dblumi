//! Table structure for the structure editor (pragmas and `sqlite_master`).

use dblumi_driver::structure::{assemble, text, TableStructure};
use dblumi_driver::{DriverResult, Row};
use serde_json::{json, Value};

use crate::exec;

const COLUMNS: &str = "SELECT name AS column_name, type AS data_type, \
     CASE WHEN \"notnull\" = 0 THEN 1 ELSE 0 END AS is_nullable, dflt_value AS column_default, \
     CASE WHEN pk = 1 AND upper(type) = 'INTEGER' \
          AND (SELECT count(*) FROM pragma_table_info(?1) WHERE pk > 0) = 1 THEN 1 ELSE 0 END AS is_identity, \
     pk AS pk_ordinal \
     FROM pragma_table_info(?1) ORDER BY cid";

const INDEXES: &str = "SELECT il.name AS index_name, ii.name AS column_name, il.\"unique\" AS is_unique, \
     CASE WHEN il.origin = 'pk' THEN 1 ELSE 0 END AS is_primary, \
     CASE WHEN il.origin IN ('pk', 'u') THEN 1 ELSE 0 END AS is_constraint, \
     m.sql AS index_definition \
     FROM pragma_index_list(?1) il \
     JOIN pragma_index_xinfo(il.name) ii ON ii.\"key\" = 1 \
     LEFT JOIN sqlite_master m ON m.type = 'index' AND m.name = il.name \
     ORDER BY il.name, ii.seqno";

const FOREIGN_KEYS: &str = "SELECT 'fk_' || ?1 || '_' || id AS constraint_name, \"from\" AS column_name, \
     \"table\" AS referenced_table, \"to\" AS referenced_column, on_delete, on_update \
     FROM pragma_foreign_key_list(?1) ORDER BY id, seq";

const TRIGGERS: &str = "SELECT name AS trigger_name, sql AS definition FROM sqlite_master \
     WHERE type = 'trigger' AND tbl_name = ?1 ORDER BY name";

fn rows(c: &sqlite::Connection, sql: &str, table: &str) -> DriverResult<Vec<Row>> {
    Ok(exec::exec(c, sql, &[json!(table)])?.into_execution(0).rows)
}

/// Upper-cased top-level words of a statement (outside quotes and
/// parentheses) with their byte offsets.
fn words(sql: &str) -> Vec<(String, usize)> {
    let bytes = sql.as_bytes();
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        match c {
            b'\'' | b'"' | b'`' | b'[' => {
                let close = if c == b'[' { b']' } else { c };
                i += 1;
                while i < bytes.len() && bytes[i] != close {
                    i += 1;
                }
                i += 1;
            }
            b'(' => {
                depth += 1;
                i += 1;
            }
            b')' => {
                depth -= 1;
                i += 1;
            }
            c if c.is_ascii_alphanumeric() || c == b'_' => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                if depth == 0 {
                    out.push((sql[start..i].to_ascii_uppercase(), start));
                }
            }
            _ => i += 1,
        }
    }
    out
}

/// Predicate of a partial index (`… WHERE x > 0`).
fn partial_filter(sql: &str) -> Option<String> {
    words(sql)
        .into_iter()
        .find(|(w, _)| w == "WHERE")
        .map(|(_, at)| sql[at + 5..].trim().trim_end_matches(';').trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Timing and events from the header of a `CREATE TRIGGER` (before `ON`).
fn trigger_header(sql: &str) -> (String, Vec<String>) {
    let header: Vec<String> = words(sql).into_iter().map(|(w, _)| w).take_while(|w| w != "ON").collect();
    let timing = if header.iter().any(|w| w == "INSTEAD") {
        "INSTEAD OF"
    } else if header.iter().any(|w| w == "AFTER") {
        "AFTER"
    } else {
        "BEFORE"
    };
    let events = header
        .iter()
        .filter(|w| matches!(w.as_str(), "INSERT" | "UPDATE" | "DELETE"))
        .cloned()
        .collect();
    (timing.to_string(), events)
}

pub(crate) fn table_structure(c: &sqlite::Connection, table: &str) -> DriverResult<TableStructure> {
    let columns = rows(c, COLUMNS, table)?;
    let mut indexes = rows(c, INDEXES, table)?;
    for r in &mut indexes {
        if let Some(filter) = text(r, "index_definition").as_deref().and_then(partial_filter) {
            r.insert("filter_condition".into(), Value::String(filter));
        }
    }
    let foreign_keys = rows(c, FOREIGN_KEYS, table)?;
    let mut triggers = rows(c, TRIGGERS, table)?;
    for r in &mut triggers {
        let (timing, events) = trigger_header(&text(r, "definition").unwrap_or_default());
        r.insert("timing".into(), Value::String(timing));
        r.insert("events".into(), Value::String(events.join(",")));
        r.insert("level".into(), json!("ROW"));
        r.insert("enabled".into(), json!(true));
    }
    assemble(None, table, &columns, &indexes, &foreign_keys, &triggers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_partial_filters_and_trigger_headers() {
        assert_eq!(partial_filter("CREATE INDEX i ON t (a) WHERE a > 0").as_deref(), Some("a > 0"));
        assert_eq!(partial_filter("CREATE INDEX \"where\" ON t (\"where\")"), None);
        let (timing, events) =
            trigger_header("CREATE TRIGGER \"on insert\" AFTER UPDATE OF a ON t BEGIN DELETE FROM x; END");
        assert_eq!(timing, "AFTER");
        assert_eq!(events, vec!["UPDATE"]);
        assert_eq!(trigger_header("CREATE TRIGGER tr INSTEAD OF DELETE ON v BEGIN SELECT 1; END").0, "INSTEAD OF");
    }
}
