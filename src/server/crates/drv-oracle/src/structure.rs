//! Table structure for the structure editor (ALL_* dictionary views, Oracle
//! 12c+ for `IDENTITY_COLUMN`). Unquoted aliases would come back upper-case:
//! every alias is quoted. Each `:n` placeholder is used once (one bind per
//! occurrence).
#![cfg_attr(not(feature = "oracle"), allow(dead_code))]

use dblumi_driver::structure::text;
use dblumi_driver::Row;
use serde_json::{json, Value};

pub(crate) const COLUMNS: &str = r#"
SELECT c.COLUMN_NAME AS "column_name",
  CASE
    WHEN c.DATA_TYPE IN ('VARCHAR2', 'CHAR') THEN c.DATA_TYPE || '(' || c.CHAR_LENGTH || CASE WHEN c.CHAR_USED = 'C' THEN ' CHAR' END || ')'
    WHEN c.DATA_TYPE IN ('NVARCHAR2', 'NCHAR') THEN c.DATA_TYPE || '(' || c.CHAR_LENGTH || ')'
    WHEN c.DATA_TYPE = 'RAW' THEN 'RAW(' || c.DATA_LENGTH || ')'
    WHEN c.DATA_TYPE = 'NUMBER' AND c.DATA_PRECISION IS NOT NULL
      THEN 'NUMBER(' || c.DATA_PRECISION || CASE WHEN c.DATA_SCALE > 0 THEN ',' || c.DATA_SCALE END || ')'
    WHEN c.DATA_TYPE = 'NUMBER' AND c.DATA_SCALE = 0 THEN 'INTEGER'
    WHEN c.DATA_TYPE = 'FLOAT' AND c.DATA_PRECISION IS NOT NULL THEN 'FLOAT(' || c.DATA_PRECISION || ')'
    ELSE c.DATA_TYPE
  END AS "data_type",
  CASE WHEN c.NULLABLE = 'Y' THEN 1 ELSE 0 END AS "is_nullable",
  c.DATA_DEFAULT AS "column_default",
  CASE WHEN c.IDENTITY_COLUMN = 'YES' THEN 1 ELSE 0 END AS "is_identity",
  cm.COMMENTS AS "column_comment",
  NVL(pk.POSITION, 0) AS "pk_ordinal", pk.CONSTRAINT_NAME AS "pk_name"
FROM ALL_TAB_COLUMNS c
LEFT JOIN ALL_COL_COMMENTS cm ON cm.OWNER = c.OWNER AND cm.TABLE_NAME = c.TABLE_NAME AND cm.COLUMN_NAME = c.COLUMN_NAME
LEFT JOIN (
  SELECT cc.OWNER, cc.TABLE_NAME, cc.COLUMN_NAME, cc.POSITION, k.CONSTRAINT_NAME
  FROM ALL_CONSTRAINTS k
  JOIN ALL_CONS_COLUMNS cc ON cc.OWNER = k.OWNER AND cc.CONSTRAINT_NAME = k.CONSTRAINT_NAME
  WHERE k.CONSTRAINT_TYPE = 'P'
) pk ON pk.OWNER = c.OWNER AND pk.TABLE_NAME = c.TABLE_NAME AND pk.COLUMN_NAME = c.COLUMN_NAME
WHERE c.OWNER = :1 AND c.TABLE_NAME = :2
ORDER BY c.COLUMN_ID"#;

/// LOB segments have their own (system) indexes: skipped.
pub(crate) const INDEXES: &str = r#"
SELECT i.INDEX_NAME AS "index_name", ic.COLUMN_NAME AS "column_name", ie.COLUMN_EXPRESSION AS "column_expression",
  CASE WHEN i.UNIQUENESS = 'UNIQUE' THEN 1 ELSE 0 END AS "is_unique",
  CASE WHEN EXISTS (SELECT 1 FROM ALL_CONSTRAINTS k WHERE k.OWNER = i.TABLE_OWNER AND k.TABLE_NAME = i.TABLE_NAME
                    AND k.INDEX_NAME = i.INDEX_NAME AND k.CONSTRAINT_TYPE = 'P') THEN 1 ELSE 0 END AS "is_primary",
  CASE WHEN EXISTS (SELECT 1 FROM ALL_CONSTRAINTS k WHERE k.OWNER = i.TABLE_OWNER AND k.TABLE_NAME = i.TABLE_NAME
                    AND k.INDEX_NAME = i.INDEX_NAME AND k.CONSTRAINT_TYPE IN ('P', 'U')) THEN 1 ELSE 0 END AS "is_constraint",
  i.INDEX_TYPE AS "index_type"
FROM ALL_INDEXES i
JOIN ALL_IND_COLUMNS ic ON ic.INDEX_OWNER = i.OWNER AND ic.INDEX_NAME = i.INDEX_NAME
LEFT JOIN ALL_IND_EXPRESSIONS ie
  ON ie.INDEX_OWNER = ic.INDEX_OWNER AND ie.INDEX_NAME = ic.INDEX_NAME AND ie.COLUMN_POSITION = ic.COLUMN_POSITION
WHERE i.TABLE_OWNER = :1 AND i.TABLE_NAME = :2 AND i.INDEX_TYPE <> 'LOB'
ORDER BY i.INDEX_NAME, ic.COLUMN_POSITION"#;

/// Oracle has no `ON UPDATE` action.
pub(crate) const FOREIGN_KEYS: &str = r#"
SELECT uc.CONSTRAINT_NAME AS "constraint_name", cc.COLUMN_NAME AS "column_name",
  rc.OWNER AS "referenced_schema", rc.TABLE_NAME AS "referenced_table", rcc.COLUMN_NAME AS "referenced_column",
  uc.DELETE_RULE AS "on_delete"
FROM ALL_CONSTRAINTS uc
JOIN ALL_CONS_COLUMNS cc ON cc.OWNER = uc.OWNER AND cc.CONSTRAINT_NAME = uc.CONSTRAINT_NAME
JOIN ALL_CONSTRAINTS rc ON rc.OWNER = uc.R_OWNER AND rc.CONSTRAINT_NAME = uc.R_CONSTRAINT_NAME
JOIN ALL_CONS_COLUMNS rcc ON rcc.OWNER = rc.OWNER AND rcc.CONSTRAINT_NAME = rc.CONSTRAINT_NAME AND rcc.POSITION = cc.POSITION
WHERE uc.CONSTRAINT_TYPE = 'R' AND uc.OWNER = :1 AND uc.TABLE_NAME = :2
ORDER BY uc.CONSTRAINT_NAME, cc.POSITION"#;

/// `TRIGGER_BODY` is the only LONG column of the query.
pub(crate) const TRIGGERS: &str = r#"
SELECT t.TRIGGER_NAME AS "trigger_name", t.TRIGGER_TYPE AS "trigger_type", t.TRIGGERING_EVENT AS "events",
  t.STATUS AS "status", t.DESCRIPTION AS "description", t.WHEN_CLAUSE AS "when_clause", t.TRIGGER_BODY AS "body"
FROM ALL_TRIGGERS t
WHERE t.TABLE_OWNER = :1 AND t.TABLE_NAME = :2
ORDER BY t.TRIGGER_NAME"#;

/// Identity columns show their sequence as default: hidden.
pub(crate) fn fix_columns(rows: &mut [Row]) {
    for r in rows {
        if dblumi_driver::structure::flag(r, "is_identity") {
            r.insert("column_default".into(), Value::Null);
        }
    }
}

/// An expression part is listed as a hidden `SYS_NC…$` column.
pub(crate) fn fix_indexes(rows: &mut [Row]) {
    for r in rows {
        if text(r, "column_expression").is_some_and(|e| !e.trim().is_empty()) {
            r.insert("column_name".into(), Value::Null);
        }
    }
}

/// Same owner: no qualification needed.
pub(crate) fn fix_foreign_keys(rows: &mut [Row], owner: &str) {
    for r in rows {
        if text(r, "referenced_schema").as_deref() == Some(owner) {
            r.insert("referenced_schema".into(), Value::Null);
        }
    }
}

/// `TRIGGER_TYPE` (`BEFORE EACH ROW`, `AFTER STATEMENT`, `INSTEAD OF`,
/// `COMPOUND`), `STATUS` and a `CREATE OR REPLACE TRIGGER` rebuilt from
/// `DESCRIPTION`, `WHEN_CLAUSE` and `TRIGGER_BODY`.
pub(crate) fn fix_triggers(rows: &mut [Row]) {
    for r in rows {
        let kind = text(r, "trigger_type").unwrap_or_default().to_ascii_uppercase();
        let timing = ["BEFORE", "AFTER", "INSTEAD OF", "COMPOUND"]
            .into_iter()
            .find(|t| kind.starts_with(t))
            .unwrap_or("AFTER");
        let level = if kind.contains("ROW") || timing == "INSTEAD OF" { "ROW" } else { "STATEMENT" };
        let enabled = text(r, "status").is_some_and(|s| s.eq_ignore_ascii_case("ENABLED"));
        let mut definition = format!("CREATE OR REPLACE TRIGGER {}", text(r, "description").unwrap_or_default().trim_end());
        if let Some(when) = text(r, "when_clause").filter(|w| !w.trim().is_empty()) {
            definition.push_str(&format!("\nWHEN ({})", when.trim()));
        }
        definition.push('\n');
        definition.push_str(text(r, "body").unwrap_or_default().trim_end());
        r.insert("timing".into(), json!(timing));
        r.insert("level".into(), json!(level));
        r.insert("enabled".into(), json!(enabled));
        r.insert("definition".into(), json!(definition));
    }
}

#[cfg(feature = "oracle")]
pub(crate) async fn table_structure(
    c: &crate::OracleConn,
    schema: Option<&str>,
    table: &str,
) -> dblumi_driver::DriverResult<dblumi_driver::structure::TableStructure> {
    let owner = match schema.filter(|s| !s.is_empty()) {
        Some(s) => s.to_string(),
        None => dblumi_driver::value::js_string(&c.query("SELECT USER FROM DUAL", &[], false).await?.first(0)),
    };
    let binds = [json!(owner), json!(table)];
    let mut columns = c.query(COLUMNS, &binds, false).await?.rows;
    fix_columns(&mut columns);
    let mut indexes = c.query(INDEXES, &binds, false).await?.rows;
    fix_indexes(&mut indexes);
    let mut foreign_keys = c.query(FOREIGN_KEYS, &binds, false).await?.rows;
    fix_foreign_keys(&mut foreign_keys, &owner);
    let mut triggers = c.query(TRIGGERS, &binds, false).await?.rows;
    fix_triggers(&mut triggers);
    dblumi_driver::structure::assemble(Some(owner), table, &columns, &indexes, &foreign_keys, &triggers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rebuilds_triggers() {
        let mut rows = vec![json!({
            "trigger_name": "TRG", "trigger_type": "BEFORE EACH ROW", "events": "INSERT OR UPDATE",
            "status": "DISABLED", "description": "trg\nBEFORE INSERT OR UPDATE ON t\nFOR EACH ROW\n",
            "when_clause": "new.a > 0", "body": "BEGIN\n  NULL;\nEND;"
        })
        .as_object()
        .unwrap()
        .clone()];
        fix_triggers(&mut rows);
        let s = dblumi_driver::structure::assemble(None, "T", &[json!({"column_name": "A"}).as_object().unwrap().clone()], &[], &[], &rows)
            .unwrap();
        let t = &s.triggers[0];
        assert_eq!((t.timing.as_str(), t.level.as_deref(), t.enabled), ("BEFORE", Some("ROW"), false));
        assert_eq!(t.events, ["INSERT", "UPDATE"]);
        assert_eq!(
            t.definition.as_deref(),
            Some("CREATE OR REPLACE TRIGGER trg\nBEFORE INSERT OR UPDATE ON t\nFOR EACH ROW\nWHEN (new.a > 0)\nBEGIN\n  NULL;\nEND;")
        );
    }
}
