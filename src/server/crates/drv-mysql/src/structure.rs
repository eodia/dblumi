//! Table structure for the structure editor (information_schema; MySQL 5.7+,
//! MariaDB 10.2+). Placeholders are substituted client-side: the queries hold
//! no other `?`.

use dblumi_driver::structure::{assemble, text, TableStructure};
use dblumi_driver::DriverResult;
use serde_json::{json, Value};

use crate::MysqlConn;

/// Defaults come back unquoted on MySQL (`abc`, `0`, `CURRENT_TIMESTAMP`,
/// expressions flagged `DEFAULT_GENERATED`) and already quoted on MariaDB
/// (`'abc'`, `NULL`): turned into SQL text either way.
const COLUMNS: &str = r#"SELECT c.COLUMN_NAME AS column_name, c.COLUMN_TYPE AS data_type,
  CASE WHEN c.IS_NULLABLE = 'YES' THEN 1 ELSE 0 END AS is_nullable,
  CASE
    WHEN c.COLUMN_DEFAULT IS NULL OR UPPER(c.COLUMN_DEFAULT) = 'NULL' THEN NULL
    WHEN UPPER(c.COLUMN_DEFAULT) LIKE 'CURRENT_TIMESTAMP%' THEN c.COLUMN_DEFAULT
    WHEN c.EXTRA LIKE '%DEFAULT_GENERATED%' THEN CONCAT('(', c.COLUMN_DEFAULT, ')')
    WHEN c.COLUMN_DEFAULT LIKE '''%' OR c.COLUMN_DEFAULT LIKE 'b''%' THEN c.COLUMN_DEFAULT
    WHEN c.COLUMN_DEFAULT REGEXP '^-{0,1}[0-9]+([.][0-9]+){0,1}$' THEN c.COLUMN_DEFAULT
    ELSE CONCAT('''', REPLACE(REPLACE(c.COLUMN_DEFAULT, '\\', '\\\\'), '''', ''''''), '''')
  END AS column_default,
  CASE WHEN c.EXTRA LIKE '%auto_increment%' THEN 1 ELSE 0 END AS is_identity,
  c.COLUMN_COMMENT AS column_comment,
  COALESCE(k.ORDINAL_POSITION, 0) AS pk_ordinal,
  k.CONSTRAINT_NAME AS pk_name
FROM information_schema.COLUMNS c
LEFT JOIN information_schema.KEY_COLUMN_USAGE k
  ON k.CONSTRAINT_NAME = 'PRIMARY' AND k.TABLE_SCHEMA = c.TABLE_SCHEMA
 AND k.TABLE_NAME = c.TABLE_NAME AND k.COLUMN_NAME = c.COLUMN_NAME
WHERE c.TABLE_SCHEMA = ? AND c.TABLE_NAME = ?
ORDER BY c.ORDINAL_POSITION"#;

/// A unique key is a plain index in MySQL (`DROP INDEX` works): only the
/// primary key is a constraint.
const INDEXES: &str = r#"SELECT s.INDEX_NAME AS index_name, s.COLUMN_NAME AS column_name,
  CASE WHEN s.NON_UNIQUE = 0 THEN 1 ELSE 0 END AS is_unique,
  CASE WHEN s.INDEX_NAME = 'PRIMARY' THEN 1 ELSE 0 END AS is_primary,
  CASE WHEN s.INDEX_NAME = 'PRIMARY' THEN 1 ELSE 0 END AS is_constraint,
  s.INDEX_TYPE AS index_type
FROM information_schema.STATISTICS s
WHERE s.TABLE_SCHEMA = ? AND s.TABLE_NAME = ?
ORDER BY CASE WHEN s.INDEX_NAME = 'PRIMARY' THEN 0 ELSE 1 END, s.INDEX_NAME, s.SEQ_IN_INDEX"#;

const FOREIGN_KEYS: &str = r#"SELECT k.CONSTRAINT_NAME AS constraint_name, k.COLUMN_NAME AS column_name,
  k.REFERENCED_TABLE_SCHEMA AS referenced_schema, k.REFERENCED_TABLE_NAME AS referenced_table,
  k.REFERENCED_COLUMN_NAME AS referenced_column, r.DELETE_RULE AS on_delete, r.UPDATE_RULE AS on_update
FROM information_schema.KEY_COLUMN_USAGE k
JOIN information_schema.REFERENTIAL_CONSTRAINTS r
  ON r.CONSTRAINT_SCHEMA = k.CONSTRAINT_SCHEMA AND r.CONSTRAINT_NAME = k.CONSTRAINT_NAME AND r.TABLE_NAME = k.TABLE_NAME
WHERE k.TABLE_SCHEMA = ? AND k.TABLE_NAME = ? AND k.REFERENCED_TABLE_NAME IS NOT NULL
ORDER BY k.CONSTRAINT_NAME, k.ORDINAL_POSITION"#;

/// MySQL triggers cannot be disabled: always enabled.
const TRIGGERS: &str = r#"SELECT TRIGGER_NAME AS trigger_name, ACTION_TIMING AS timing, EVENT_MANIPULATION AS events,
  ACTION_ORIENTATION AS level, 1 AS enabled,
  CONCAT('CREATE TRIGGER `', REPLACE(TRIGGER_NAME, '`', '``'), '` ', ACTION_TIMING, ' ', EVENT_MANIPULATION,
         ' ON `', REPLACE(EVENT_OBJECT_TABLE, '`', '``'), '` FOR EACH ROW ', ACTION_STATEMENT) AS definition
FROM information_schema.TRIGGERS
WHERE EVENT_OBJECT_SCHEMA = ? AND EVENT_OBJECT_TABLE = ?
ORDER BY TRIGGER_NAME"#;

pub(crate) async fn table_structure(c: &mut MysqlConn, schema: Option<&str>, table: &str) -> DriverResult<TableStructure> {
    let current = c.query_params("SELECT COALESCE(?, DATABASE()) AS s", &[json!(schema.filter(|s| !s.is_empty()))]).await?;
    let schema = current.rows.first().and_then(|r| text(r, "s"));
    let params = [schema.clone().map(Value::String).unwrap_or(Value::Null), json!(table)];
    let columns = c.query_params(COLUMNS, &params).await?.rows;
    let indexes = c.query_params(INDEXES, &params).await?.rows;
    let mut foreign_keys = c.query_params(FOREIGN_KEYS, &params).await?.rows;
    // Same database: no qualification needed.
    for r in &mut foreign_keys {
        if text(r, "referenced_schema") == schema {
            r.insert("referenced_schema".into(), Value::Null);
        }
    }
    let triggers = c.query_params(TRIGGERS, &params).await?.rows;
    assemble(schema, table, &columns, &indexes, &foreign_keys, &triggers)
}
