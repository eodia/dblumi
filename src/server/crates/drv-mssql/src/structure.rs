//! Table structure for the structure editor (sys catalog views).

use dblumi_driver::structure::{assemble, strip_outer_parens, text, TableStructure};
use dblumi_driver::{DriverResult, Row};
use serde_json::Value;

use crate::introspect::{all, Param};
use crate::pool::Pool;

const COLUMNS: &str = r#"
SELECT c.name AS column_name,
       TYPE_NAME(c.user_type_id) +
         CASE
           WHEN TYPE_NAME(c.user_type_id) IN ('varchar', 'char', 'varbinary', 'binary') THEN '(' + IIF(c.max_length = -1, 'max', CAST(c.max_length AS varchar(10))) + ')'
           WHEN TYPE_NAME(c.user_type_id) IN ('nvarchar', 'nchar') THEN '(' + IIF(c.max_length = -1, 'max', CAST(c.max_length / 2 AS varchar(10))) + ')'
           WHEN TYPE_NAME(c.user_type_id) IN ('decimal', 'numeric') THEN '(' + CAST(c.precision AS varchar(3)) + ',' + CAST(c.scale AS varchar(3)) + ')'
           WHEN TYPE_NAME(c.user_type_id) IN ('datetime2', 'time', 'datetimeoffset') AND c.scale <> 7 THEN '(' + CAST(c.scale AS varchar(3)) + ')'
           ELSE ''
         END AS data_type,
       c.is_nullable, dc.definition AS column_default, dc.name AS default_constraint, c.is_identity,
       CAST(ep.value AS nvarchar(4000)) AS column_comment,
       COALESCE(pk.key_ordinal, 0) AS pk_ordinal, pk.name AS pk_name
FROM sys.objects o
JOIN sys.schemas s ON s.schema_id = o.schema_id
JOIN sys.columns c ON c.object_id = o.object_id
LEFT JOIN sys.default_constraints dc ON dc.object_id = c.default_object_id
LEFT JOIN (
  SELECT ic.object_id, ic.column_id, ic.key_ordinal, kc.name
  FROM sys.key_constraints kc
  JOIN sys.index_columns ic ON ic.object_id = kc.parent_object_id AND ic.index_id = kc.unique_index_id
  WHERE kc.type = 'PK'
) pk ON pk.object_id = o.object_id AND pk.column_id = c.column_id
LEFT JOIN sys.extended_properties ep
  ON ep.major_id = o.object_id AND ep.minor_id = c.column_id AND ep.class = 1 AND ep.name = 'MS_Description'
WHERE s.name = @P1 AND o.name = @P2 AND o.type IN ('U', 'V')
ORDER BY c.column_id"#;

/// Key columns in order, then the `INCLUDE` ones (key_ordinal 0).
const INDEXES: &str = r#"
SELECT i.name AS index_name, c.name AS column_name, ic.is_included_column AS is_included,
       i.is_unique, i.is_primary_key AS is_primary,
       CAST(IIF(i.is_primary_key = 1 OR i.is_unique_constraint = 1, 1, 0) AS bit) AS is_constraint,
       i.type_desc AS index_type, i.filter_definition AS filter_condition
FROM sys.indexes i
JOIN sys.objects o ON o.object_id = i.object_id
JOIN sys.schemas s ON s.schema_id = o.schema_id
JOIN sys.index_columns ic ON ic.object_id = i.object_id AND ic.index_id = i.index_id
JOIN sys.columns c ON c.object_id = ic.object_id AND c.column_id = ic.column_id
WHERE s.name = @P1 AND o.name = @P2 AND i.type > 0 AND i.name IS NOT NULL
ORDER BY i.index_id, ic.is_included_column, ic.key_ordinal, ic.index_column_id"#;

const FOREIGN_KEYS: &str = r#"
SELECT fk.name AS constraint_name, pc.name AS column_name,
       rs.name AS referenced_schema, rt.name AS referenced_table, rc.name AS referenced_column,
       REPLACE(fk.delete_referential_action_desc, '_', ' ') AS on_delete,
       REPLACE(fk.update_referential_action_desc, '_', ' ') AS on_update
FROM sys.foreign_keys fk
JOIN sys.foreign_key_columns fkc ON fkc.constraint_object_id = fk.object_id
JOIN sys.objects t ON t.object_id = fk.parent_object_id
JOIN sys.schemas s ON s.schema_id = t.schema_id
JOIN sys.columns pc ON pc.object_id = fkc.parent_object_id AND pc.column_id = fkc.parent_column_id
JOIN sys.objects rt ON rt.object_id = fk.referenced_object_id
JOIN sys.schemas rs ON rs.schema_id = rt.schema_id
JOIN sys.columns rc ON rc.object_id = fkc.referenced_object_id AND rc.column_id = fkc.referenced_column_id
WHERE s.name = @P1 AND t.name = @P2
ORDER BY fk.name, fkc.constraint_column_id"#;

/// DML triggers fire once per statement; `events` joins sys.trigger_events.
const TRIGGERS: &str = r#"
SELECT tr.name AS trigger_name,
       IIF(tr.is_instead_of_trigger = 1, 'INSTEAD OF', 'AFTER') AS timing,
       STUFF((SELECT ',' + te.type_desc FROM sys.trigger_events te
              WHERE te.object_id = tr.object_id ORDER BY te.type FOR XML PATH('')), 1, 1, '') AS events,
       'STATEMENT' AS level,
       CAST(IIF(tr.is_disabled = 1, 0, 1) AS bit) AS enabled,
       OBJECT_DEFINITION(tr.object_id) AS definition
FROM sys.triggers tr
JOIN sys.objects o ON o.object_id = tr.parent_id
JOIN sys.schemas s ON s.schema_id = o.schema_id
WHERE s.name = @P1 AND o.name = @P2
ORDER BY tr.name"#;

/// SQL Server stores defaults and filters wrapped in parentheses: `((0))`.
fn unwrap(rows: &mut [Row], key: &str) {
    for r in rows {
        if let Some(v) = text(r, key) {
            r.insert(key.into(), Value::String(strip_outer_parens(&v)));
        }
    }
}

pub(crate) async fn table_structure(pool: &Pool, schema: Option<&str>, table: &str) -> DriverResult<TableStructure> {
    let schema = schema.filter(|s| !s.is_empty()).unwrap_or("dbo").to_string();
    let params = [Param::NVarChar(schema.clone()), Param::NVarChar(table.to_string())];
    let mut columns = all(pool, COLUMNS, &params).await?;
    unwrap(&mut columns, "column_default");
    let mut indexes = all(pool, INDEXES, &params).await?;
    unwrap(&mut indexes, "filter_condition");
    let foreign_keys = all(pool, FOREIGN_KEYS, &params).await?;
    let triggers = all(pool, TRIGGERS, &params).await?;
    assemble(Some(schema), table, &columns, &indexes, &foreign_keys, &triggers)
}
