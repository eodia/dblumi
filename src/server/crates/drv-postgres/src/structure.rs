//! Table structure for the structure editor (pg_catalog, PostgreSQL 11+).

use dblumi_driver::structure::{assemble, TableStructure};
use dblumi_driver::DriverResult;
use serde_json::json;

use crate::PgClient;

const COLUMNS: &str = "SELECT a.attname AS column_name, format_type(a.atttypid, a.atttypmod) AS data_type, \
  NOT a.attnotnull AS is_nullable, pg_get_expr(d.adbin, d.adrelid) AS column_default, \
  a.attidentity <> '' AS is_identity, col_description(c.oid, a.attnum) AS column_comment, \
  COALESCE(array_position(pk.conkey, a.attnum), 0) AS pk_ordinal, pk.conname AS pk_name \
FROM pg_class c \
JOIN pg_namespace n ON n.oid = c.relnamespace \
JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped \
LEFT JOIN pg_attrdef d ON d.adrelid = c.oid AND d.adnum = a.attnum \
LEFT JOIN pg_constraint pk ON pk.conrelid = c.oid AND pk.contype = 'p' \
WHERE n.nspname = $1 AND c.relname = $2 AND c.relkind IN ('r', 'p', 'v', 'm', 'f') \
ORDER BY a.attnum";

/// One row per index part; `indkey` holds 0 for an expression part.
const INDEXES: &str = "SELECT i.relname AS index_name, a.attname AS column_name, \
  pg_get_indexdef(ix.indexrelid, k.ord, true) AS column_expression, k.ord > ix.indnkeyatts AS is_included, \
  ix.indisunique AS is_unique, ix.indisprimary AS is_primary, \
  EXISTS (SELECT 1 FROM pg_constraint co WHERE co.conindid = ix.indexrelid AND co.conrelid = ix.indrelid \
          AND co.contype IN ('p', 'u', 'x')) AS is_constraint, \
  am.amname AS index_type, pg_get_expr(ix.indpred, ix.indrelid, true) AS filter_condition, \
  pg_get_indexdef(ix.indexrelid) AS index_definition \
FROM pg_index ix \
JOIN pg_class c ON c.oid = ix.indrelid \
JOIN pg_namespace n ON n.oid = c.relnamespace \
JOIN pg_class i ON i.oid = ix.indexrelid \
JOIN pg_am am ON am.oid = i.relam \
CROSS JOIN LATERAL generate_series(1, ix.indnatts) AS k(ord) \
LEFT JOIN pg_attribute a ON a.attrelid = c.oid AND ix.indkey[k.ord - 1] <> 0 AND a.attnum = ix.indkey[k.ord - 1] \
WHERE n.nspname = $1 AND c.relname = $2 \
ORDER BY i.relname, k.ord";

const FOREIGN_KEYS: &str = "SELECT con.conname AS constraint_name, a.attname AS column_name, \
  rn.nspname AS referenced_schema, rc.relname AS referenced_table, ra.attname AS referenced_column, \
  CASE con.confdeltype WHEN 'r' THEN 'RESTRICT' WHEN 'c' THEN 'CASCADE' WHEN 'n' THEN 'SET NULL' \
       WHEN 'd' THEN 'SET DEFAULT' ELSE 'NO ACTION' END AS on_delete, \
  CASE con.confupdtype WHEN 'r' THEN 'RESTRICT' WHEN 'c' THEN 'CASCADE' WHEN 'n' THEN 'SET NULL' \
       WHEN 'd' THEN 'SET DEFAULT' ELSE 'NO ACTION' END AS on_update \
FROM pg_constraint con \
JOIN pg_class c ON c.oid = con.conrelid \
JOIN pg_namespace n ON n.oid = c.relnamespace \
JOIN pg_class rc ON rc.oid = con.confrelid \
JOIN pg_namespace rn ON rn.oid = rc.relnamespace \
CROSS JOIN LATERAL unnest(con.conkey, con.confkey) WITH ORDINALITY AS k(col, refcol, ord) \
JOIN pg_attribute a ON a.attrelid = con.conrelid AND a.attnum = k.col \
JOIN pg_attribute ra ON ra.attrelid = con.confrelid AND ra.attnum = k.refcol \
WHERE con.contype = 'f' AND n.nspname = $1 AND c.relname = $2 \
ORDER BY con.conname, k.ord";

/// `tgtype` bits: ROW 1, BEFORE 2, INSERT 4, DELETE 8, UPDATE 16, TRUNCATE 32, INSTEAD 64.
const TRIGGERS: &str = "SELECT t.tgname AS trigger_name, \
  CASE WHEN t.tgtype::int & 2 <> 0 THEN 'BEFORE' WHEN t.tgtype::int & 64 <> 0 THEN 'INSTEAD OF' ELSE 'AFTER' END AS timing, \
  concat_ws(',', CASE WHEN t.tgtype::int & 4 <> 0 THEN 'INSERT' END, CASE WHEN t.tgtype::int & 16 <> 0 THEN 'UPDATE' END, \
            CASE WHEN t.tgtype::int & 8 <> 0 THEN 'DELETE' END, CASE WHEN t.tgtype::int & 32 <> 0 THEN 'TRUNCATE' END) AS events, \
  CASE WHEN t.tgtype::int & 1 <> 0 THEN 'ROW' ELSE 'STATEMENT' END AS level, \
  t.tgenabled <> 'D' AS enabled, pg_get_triggerdef(t.oid, true) AS definition, \
  format('%I.%I', pn.nspname, p.proname) AS function_name, pg_get_functiondef(p.oid) AS function_definition \
FROM pg_trigger t \
JOIN pg_class c ON c.oid = t.tgrelid \
JOIN pg_namespace n ON n.oid = c.relnamespace \
JOIN pg_proc p ON p.oid = t.tgfoid \
JOIN pg_namespace pn ON pn.oid = p.pronamespace \
WHERE NOT t.tgisinternal AND n.nspname = $1 AND c.relname = $2 \
ORDER BY t.tgname";

pub(crate) async fn table_structure(c: &PgClient, schema: Option<&str>, table: &str) -> DriverResult<TableStructure> {
    let schema = schema.filter(|s| !s.is_empty()).unwrap_or("public");
    let params = [json!(schema), json!(table)];
    let columns = c.query_params(COLUMNS, &params).await?.rows;
    let indexes = c.query_params(INDEXES, &params).await?.rows;
    let foreign_keys = c.query_params(FOREIGN_KEYS, &params).await?.rows;
    let triggers = c.query_params(TRIGGERS, &params).await?.rows;
    assemble(Some(schema.to_string()), table, &columns, &indexes, &foreign_keys, &triggers)
}
