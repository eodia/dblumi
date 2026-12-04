//! Schema-browser helpers shared by the SQL drivers (`groupByTable`,
//! `mergeIndexes`, `mergeForeignKeys` of `services/schema.service.ts`).
//!
//! They take rows as the Node code saw them (objects keyed by the SQL aliases
//! `table_name`, `column_name`, `data_type`, `is_nullable`, `is_primary_key`,
//! `table_type` (`BASE TABLE`, `VIEW`, `MATERIALIZED VIEW`), `table_comment`,
//! optional `table_schema` / `index_name`, `is_unique` /
//! `constraint_name`, `referenced_schema`, `referenced_table`,
//! `referenced_column`, `on_delete`, `on_update`), so a driver only has to run
//! its catalog queries and hand the rows over.

use std::collections::HashMap;

use serde_json::Value;

use crate::types::{Row, SchemaColumn, SchemaForeignKey, SchemaIndex, SchemaItem, SchemaItemType};
use crate::value::js_string;

fn s(row: &Row, key: &str) -> String {
    row.get(key).map(|v| if let Value::String(s) = v { s.clone() } else { js_string(v) }).unwrap_or_default()
}

fn raw(row: &Row, key: &str) -> Value {
    row.get(key).cloned().unwrap_or(Value::Null)
}

/// Tables in first-seen order, with a name → position index.
#[derive(Default, Debug, Clone)]
pub struct TableMap {
    pub tables: Vec<SchemaItem>,
    index: HashMap<String, usize>,
}

impl TableMap {
    pub fn get_mut(&mut self, name: &str) -> Option<&mut SchemaItem> {
        let i = *self.index.get(name)?;
        self.tables.get_mut(i)
    }

    pub fn into_tables(self) -> Vec<SchemaItem> {
        self.tables
    }
}

/// `groupByTable`: one item per `table_name`, columns in row order.
pub fn group_by_table(rows: &[Row]) -> TableMap {
    let mut map = TableMap::default();
    for row in rows {
        let name = s(row, "table_name");
        let i = match map.index.get(&name) {
            Some(i) => *i,
            None => {
                let kind = match row.get("table_type").and_then(Value::as_str) {
                    Some("VIEW") => SchemaItemType::View,
                    Some("MATERIALIZED VIEW") => SchemaItemType::MaterializedView,
                    _ => SchemaItemType::Table,
                };
                let comment = match row.get("table_comment") {
                    None | Some(Value::Null) => String::new(),
                    Some(v) => js_string(v),
                };
                map.tables.push(SchemaItem {
                    name: name.clone(),
                    kind,
                    comment,
                    columns: vec![],
                    indexes: vec![],
                    foreign_keys: vec![],
                    schema: match row.get("table_schema") {
                        Some(Value::String(s)) => Some(s.clone()),
                        _ => None,
                    },
                });
                map.index.insert(name, map.tables.len() - 1);
                map.tables.len() - 1
            }
        };
        let pk = row.get("is_primary_key");
        map.tables[i].columns.push(SchemaColumn {
            name: s(row, "column_name"),
            data_type: s(row, "data_type"),
            nullable: row.get("is_nullable").and_then(Value::as_str) == Some("YES"),
            primary_key: pk == Some(&Value::Bool(true)) || pk.and_then(Value::as_f64) == Some(1.0),
        });
    }
    map
}

/// `mergeIndexes`: rows of unknown tables are ignored.
pub fn merge_indexes(map: &mut TableMap, rows: &[Row]) {
    for row in rows {
        let Some(table) = map.get_mut(&s(row, "table_name")) else { continue };
        let name = s(row, "index_name");
        let idx = match table.indexes.iter().position(|i| i.name == name) {
            Some(i) => i,
            None => {
                table.indexes.push(SchemaIndex { name, columns: vec![], unique: raw(row, "is_unique") });
                table.indexes.len() - 1
            }
        };
        table.indexes[idx].columns.push(s(row, "column_name"));
    }
}

/// `mergeForeignKeys`: rows of unknown tables are ignored.
pub fn merge_foreign_keys(map: &mut TableMap, rows: &[Row]) {
    for row in rows {
        let Some(table) = map.get_mut(&s(row, "table_name")) else { continue };
        let name = s(row, "constraint_name");
        let fk = match table.foreign_keys.iter().position(|f| f.name == name) {
            Some(i) => i,
            None => {
                table.foreign_keys.push(SchemaForeignKey {
                    name,
                    fields: vec![],
                    referenced_database: raw(row, "referenced_schema"),
                    referenced_table: s(row, "referenced_table"),
                    referenced_fields: vec![],
                    on_delete: raw(row, "on_delete"),
                    on_update: raw(row, "on_update"),
                });
                table.foreign_keys.len() - 1
            }
        };
        table.foreign_keys[fk].fields.push(s(row, "column_name"));
        table.foreign_keys[fk].referenced_fields.push(s(row, "referenced_column"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(v: Value) -> Row {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn groups_and_merges() {
        let rows = vec![
            row(json!({"table_name":"b","column_name":"id","data_type":"integer","is_nullable":"NO","is_primary_key":true,"table_type":"BASE TABLE","table_comment":null})),
            row(json!({"table_name":"a","column_name":"x","data_type":"text","is_nullable":"YES","is_primary_key":0,"table_type":"VIEW","table_comment":"c"})),
            row(json!({"table_name":"b","column_name":"n","data_type":"text","is_nullable":"YES","is_primary_key":false,"table_type":"BASE TABLE","table_comment":null})),
        ];
        let mut map = group_by_table(&rows);
        merge_indexes(&mut map, &[row(json!({"table_name":"b","index_name":"i","is_unique":1,"column_name":"n"}))]);
        merge_foreign_keys(
            &mut map,
            &[row(json!({"table_name":"b","constraint_name":"f","column_name":"n","referenced_schema":"public","referenced_table":"a","referenced_column":"x","on_delete":"CASCADE","on_update":"NO ACTION"}))],
        );
        let v = serde_json::to_value(map.into_tables()).unwrap();
        assert_eq!(v[0]["name"], "b");
        assert_eq!(v[0]["type"], "table");
        assert_eq!(v[0]["columns"][0], json!({"name":"id","dataType":"integer","nullable":false,"primaryKey":true}));
        assert_eq!(v[0]["indexes"][0], json!({"name":"i","columns":["n"],"unique":1}));
        assert_eq!(v[0]["foreignKeys"][0]["referencedDatabase"], "public");
        assert_eq!(v[1]["type"], "view");
        assert_eq!(v[1]["comment"], "c");
    }
}
