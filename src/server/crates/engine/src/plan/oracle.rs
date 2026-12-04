//! Oracle: `EXPLAIN PLAN SET STATEMENT_ID = … FOR …` then the rows of `PLAN_TABLE`.

use serde_json::{Map, Value};

use super::{num, text, Flags, Plan, PlanNode};

/// The `PLAN_TABLE` query (lower-case aliases), bound to the statement id as `:1`.
pub const PLAN_TABLE_SQL: &str = "SELECT id AS \"id\", parent_id AS \"parent_id\", operation AS \"operation\", options AS \"options\", \
object_owner AS \"object_owner\", object_name AS \"object_name\", object_alias AS \"object_alias\", object_type AS \"object_type\", \
optimizer AS \"optimizer\", cost AS \"cost\", cardinality AS \"cardinality\", bytes AS \"bytes\", cpu_cost AS \"cpu_cost\", \
io_cost AS \"io_cost\", time AS \"time\", temp_space AS \"temp_space\", access_predicates AS \"access_predicates\", \
filter_predicates AS \"filter_predicates\", partition_start AS \"partition_start\", partition_stop AS \"partition_stop\" \
FROM plan_table WHERE statement_id = :1 ORDER BY id";

/// Case-insensitive column lookup (drivers may upper-case aliases).
fn get<'a>(row: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    row.get(key).or_else(|| row.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v))
}

pub fn parse(rows: &[Map<String, Value>]) -> Result<Plan, String> {
    if rows.is_empty() {
        return Err("PLAN_TABLE ne contient aucune ligne pour cette instruction.".into());
    }
    let ids: Vec<Option<i64>> = rows.iter().map(|r| num(get(r, "id")).map(|n| n as i64)).collect();
    let parents: Vec<Option<i64>> = rows.iter().map(|r| num(get(r, "parent_id")).map(|n| n as i64)).collect();
    let mut roots: Vec<PlanNode> = (0..rows.len())
        .filter(|&i| parents[i].is_none_or(|p| !ids.contains(&Some(p))))
        .map(|i| build(rows, &ids, &parents, i, 0))
        .collect();
    let root = if roots.len() == 1 { roots.remove(0) } else { PlanNode { children: roots, ..PlanNode::new("Plan") } };
    let raw = serde_json::to_string_pretty(rows).unwrap_or_default();
    Ok(Plan::new("oracle-plan-table", false, root, raw, "json"))
}

fn build(rows: &[Map<String, Value>], ids: &[Option<i64>], parents: &[Option<i64>], i: usize, depth: usize) -> PlanNode {
    let mut node = node(&rows[i]);
    if depth < 256 {
        if let Some(id) = ids[i] {
            node.children = (0..rows.len())
                .filter(|&j| j != i && parents[j] == Some(id))
                .map(|j| build(rows, ids, parents, j, depth + 1))
                .collect();
        }
    }
    node
}

fn node(row: &Map<String, Value>) -> PlanNode {
    let operation = text(get(row, "operation")).unwrap_or_else(|| "?".into());
    let options = text(get(row, "options")).unwrap_or_default();
    let label = if options.is_empty() { operation.clone() } else { format!("{operation} {options}") };
    let object = text(get(row, "object_name")).map(|name| match text(get(row, "object_owner")) {
        Some(owner) => format!("{owner}.{name}"),
        None => name,
    });
    let object_type = text(get(row, "object_type")).unwrap_or_default().to_uppercase();
    let is_index = operation.starts_with("INDEX") || object_type.starts_with("INDEX");
    let alias = text(get(row, "object_alias")).map(|a| a.split('@').next().unwrap_or(&a).trim_matches('"').to_string());
    let (relation, index) = if is_index {
        (None, object)
    } else {
        (
            object.map(|o| match &alias {
                Some(a) if !o.ends_with(&format!(".{a}")) => format!("{o} {a}"),
                _ => o,
            }),
            None,
        )
    };
    let mut details = Vec::new();
    for (key, label) in [("access_predicates", "Access"), ("filter_predicates", "Filter"), ("partition_start", "Partition start"), ("partition_stop", "Partition stop")] {
        if let Some(v) = text(get(row, key)) {
            details.push(format!("{label}: {v}"));
        }
    }
    let temp_space = num(get(row, "temp_space")).filter(|t| *t > 0.0);
    if let Some(t) = temp_space {
        details.push(format!("Temp space: {t} bytes"));
    }
    PlanNode {
        operation: label,
        relation,
        index,
        details,
        estimated_rows: num(get(row, "cardinality")),
        total_cost: num(get(row, "cost")),
        props: row.iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| (k.clone(), v.clone())).collect(),
        flags: Flags {
            full_scan: operation == "TABLE ACCESS" && options.contains("FULL"),
            nested_loop: operation == "NESTED LOOPS",
            disk_sort: temp_space.is_some(),
            scanned_rows: None,
        },
        ..PlanNode::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::PlanWarning;
    use serde_json::json;

    fn rows(v: Value) -> Vec<Map<String, Value>> {
        v.as_array().unwrap().iter().map(|r| r.as_object().unwrap().clone()).collect()
    }

    #[test]
    fn plan_table_rows_to_tree() {
        let rows = rows(json!([
            { "ID": 0, "PARENT_ID": null, "OPERATION": "SELECT STATEMENT", "OPTIONS": null, "COST": 912, "CARDINALITY": 5000, "OPTIMIZER": "ALL_ROWS" },
            { "ID": 1, "PARENT_ID": 0, "OPERATION": "SORT", "OPTIONS": "ORDER BY", "COST": 912, "CARDINALITY": 5000, "TEMP_SPACE": "1048576" },
            { "ID": 2, "PARENT_ID": 1, "OPERATION": "HASH JOIN", "COST": "700", "CARDINALITY": "5000",
              "ACCESS_PREDICATES": "\"C\".\"ID\"=\"O\".\"CUSTOMER_ID\"" },
            { "ID": 3, "PARENT_ID": 2, "OPERATION": "TABLE ACCESS", "OPTIONS": "FULL", "OBJECT_OWNER": "SHOP", "OBJECT_NAME": "ORDERS",
              "OBJECT_ALIAS": "\"O\"@\"SEL$1\"", "OBJECT_TYPE": "TABLE", "COST": 600, "CARDINALITY": 50000,
              "FILTER_PREDICATES": "\"O\".\"STATUS\"='paid'" },
            { "ID": 4, "PARENT_ID": 2, "OPERATION": "INDEX", "OPTIONS": "FAST FULL SCAN", "OBJECT_OWNER": "SHOP",
              "OBJECT_NAME": "CUSTOMERS_PK", "OBJECT_TYPE": "INDEX (UNIQUE)", "COST": 20, "CARDINALITY": 1000 }
        ]));
        let plan = parse(&rows).unwrap();
        assert_eq!(plan.format, "oracle-plan-table");
        let root = &plan.root;
        assert_eq!(root.operation, "SELECT STATEMENT");
        let sort = &root.children[0];
        assert_eq!(sort.operation, "SORT ORDER BY");
        assert_eq!(sort.warnings, vec![PlanWarning::DiskSort]);
        let join = &sort.children[0];
        assert_eq!(join.details, vec!["Access: \"C\".\"ID\"=\"O\".\"CUSTOMER_ID\""]);
        assert_eq!(join.self_cost, Some(80.0));
        let scan = &join.children[0];
        assert_eq!(scan.operation, "TABLE ACCESS FULL");
        assert_eq!(scan.relation.as_deref(), Some("SHOP.ORDERS O"));
        assert_eq!(scan.warnings, vec![PlanWarning::FullScan { rows: Some(50_000.0) }]);
        let idx = &join.children[1];
        assert_eq!((idx.relation.as_deref(), idx.index.as_deref()), (None, Some("SHOP.CUSTOMERS_PK")));
        assert_eq!(plan.total_cost, Some(912.0));
        assert!(parse(&[]).is_err());
    }
}
