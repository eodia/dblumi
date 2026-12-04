//! SQLite: `EXPLAIN QUERY PLAN` rows (`id`, `parent`, `notused`, `detail`).

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{json, Map, Value};

use super::{num, text, Flags, Plan, PlanNode};

static SCAN: LazyLock<Regex> = LazyLock::new(|| {
    // `SCAN t`, `SEARCH t USING INDEX i (a=?)`, older `SCAN TABLE t AS x USING COVERING INDEX i`.
    Regex::new(r"^(SCAN|SEARCH)\s+(?:TABLE\s+)?(\S+)(?:\s+AS\s+(\S+))?(?:\s+USING\s+(?:(COVERING\s+)?INDEX\s+(\S+)|(INTEGER PRIMARY KEY|ROWID[^(]*)))?\s*(.*)$")
        .unwrap()
});

/// One EQP row.
pub struct Row {
    pub id: i64,
    pub parent: i64,
    pub detail: String,
}

/// Reads the rows of the driver's result.
pub fn rows_of(rows: &[Map<String, Value>]) -> Vec<Row> {
    rows.iter()
        .map(|r| Row {
            id: num(r.get("id")).unwrap_or(0.0) as i64,
            parent: num(r.get("parent")).unwrap_or(0.0) as i64,
            detail: text(r.get("detail")).unwrap_or_default(),
        })
        .collect()
}

pub fn parse(rows: &[Row]) -> Result<Plan, String> {
    if rows.is_empty() {
        return Err("Plan SQLite vide.".into());
    }
    let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
    let mut root = PlanNode::new("Query plan");
    // Rows whose parent is not another row hang from the root.
    root.children = children_of(rows, None, &ids);
    let raw = serde_json::to_string_pretty(
        &rows.iter().map(|r| json!({ "id": r.id, "parent": r.parent, "detail": r.detail })).collect::<Vec<_>>(),
    )
    .unwrap_or_default();
    Ok(Plan::new("sqlite-eqp", false, root, raw, "json"))
}

fn children_of(rows: &[Row], parent: Option<i64>, ids: &[i64]) -> Vec<PlanNode> {
    rows.iter()
        .filter(|r| match parent {
            Some(p) => r.parent == p && r.id != p,
            None => !ids.contains(&r.parent) || r.parent == r.id,
        })
        .map(|r| {
            let mut n = node(r);
            n.children = children_of(rows, Some(r.id), ids);
            n
        })
        .collect()
}

fn node(row: &Row) -> PlanNode {
    let mut props = Map::new();
    props.insert("id".into(), json!(row.id));
    props.insert("parent".into(), json!(row.parent));
    props.insert("detail".into(), json!(row.detail));
    let Some(c) = SCAN.captures(&row.detail) else {
        return PlanNode { props, ..PlanNode::new(row.detail.clone()) };
    };
    let verb = &c[1];
    let table = c[2].to_string();
    let relation = match c.get(3) {
        Some(alias) => format!("{table} {}", alias.as_str()),
        None => table,
    };
    let covering = c.get(4).is_some();
    let index = c.get(5).map(|m| m.as_str().to_string()).or_else(|| c.get(6).map(|m| m.as_str().trim().to_string()));
    let operation = match (verb, covering, index.is_some()) {
        ("SCAN", true, _) => "Covering index scan",
        ("SCAN", false, true) => "Index scan",
        ("SCAN", _, _) => "Table scan",
        (_, true, _) => "Covering index search",
        _ => "Index search",
    };
    let rest = c.get(7).map_or("", |m| m.as_str()).trim();
    let details = if rest.is_empty() { vec![] } else { vec![rest.to_string()] };
    PlanNode {
        operation: operation.to_string(),
        relation: Some(relation),
        index,
        details,
        props,
        flags: Flags { full_scan: operation == "Table scan", ..Flags::default() },
        ..PlanNode::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::PlanWarning;

    fn r(id: i64, parent: i64, detail: &str) -> Row {
        Row { id, parent, detail: detail.into() }
    }

    #[test]
    fn rows_to_tree() {
        let rows = vec![
            r(3, 0, "SCAN o"),
            r(5, 0, "SEARCH c USING INTEGER PRIMARY KEY (rowid=?)"),
            r(9, 0, "CORRELATED SCALAR SUBQUERY 1"),
            r(14, 9, "SEARCH i USING COVERING INDEX idx_items_order (order_id=?)"),
            r(30, 0, "USE TEMP B-TREE FOR ORDER BY"),
        ];
        let plan = parse(&rows).unwrap();
        assert_eq!(plan.format, "sqlite-eqp");
        let root = &plan.root;
        assert_eq!(root.operation, "Query plan");
        assert_eq!(root.children.len(), 4);
        let scan = &root.children[0];
        assert_eq!((scan.operation.as_str(), scan.relation.as_deref()), ("Table scan", Some("o")));
        assert_eq!(scan.warnings, vec![PlanWarning::FullScan { rows: None }]);
        let search = &root.children[1];
        assert_eq!(search.operation, "Index search");
        assert_eq!(search.index.as_deref(), Some("INTEGER PRIMARY KEY"));
        assert_eq!(search.details, vec!["(rowid=?)"]);
        let sub = &root.children[2];
        assert_eq!(sub.operation, "CORRELATED SCALAR SUBQUERY 1");
        let covering = &sub.children[0];
        assert_eq!(covering.operation, "Covering index search");
        assert_eq!(covering.index.as_deref(), Some("idx_items_order"));
        assert!(covering.warnings.is_empty());
        assert_eq!(root.children[3].operation, "USE TEMP B-TREE FOR ORDER BY");
        assert_eq!(plan.total_cost, None);
        assert!(plan.raw.contains("SCAN o"));
    }

    #[test]
    fn old_sqlite_wording() {
        let plan = parse(&[r(0, 0, "SCAN TABLE items AS i USING COVERING INDEX idx_price")]).unwrap();
        let n = &plan.root.children[0];
        assert_eq!(n.operation, "Covering index scan");
        assert_eq!(n.relation.as_deref(), Some("items i"));
        assert_eq!(n.index.as_deref(), Some("idx_price"));
        assert!(parse(&[]).is_err());
    }
}
