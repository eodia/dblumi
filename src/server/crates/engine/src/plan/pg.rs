//! PostgreSQL: `EXPLAIN (FORMAT JSON)` / `EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON)`.

use serde_json::{Map, Value};

use super::{num, text, Flags, Plan, PlanNode};

/// Properties shown as details, in this order.
const DETAILS: [&str; 18] = [
    "Join Type",
    "Strategy",
    "Index Cond",
    "Recheck Cond",
    "Hash Cond",
    "Merge Cond",
    "Join Filter",
    "Filter",
    "Rows Removed by Filter",
    "Rows Removed by Join Filter",
    "Rows Removed by Index Recheck",
    "Sort Key",
    "Sort Method",
    "Group Key",
    "Hash Batches",
    "Subplan Name",
    "Workers Planned",
    "Workers Launched",
];

/// `output` is the single `QUERY PLAN` value: the JSON array itself or its text.
pub fn parse(output: &Value, analyzed: bool) -> Result<Plan, String> {
    let value = match output {
        Value::String(s) => serde_json::from_str::<Value>(s).map_err(|e| format!("Plan JSON illisible : {e}"))?,
        other => other.clone(),
    };
    let top = match &value {
        Value::Array(items) => items.first().cloned().unwrap_or(Value::Null),
        other => other.clone(),
    };
    let plan = top.get("Plan").and_then(Value::as_object).ok_or("Plan PostgreSQL sans nœud « Plan ».")?;
    let root = node(plan);
    let raw = serde_json::to_string_pretty(&value).unwrap_or_default();
    let mut out = Plan::new("postgresql-json", analyzed, root, raw, "json");
    out.planning_time_ms = num(top.get("Planning Time"));
    out.execution_time_ms = num(top.get("Execution Time")).or_else(|| num(top.get("Total Runtime")));
    Ok(out)
}

fn node(obj: &Map<String, Value>) -> PlanNode {
    let node_type = text(obj.get("Node Type")).unwrap_or_else(|| "?".into());
    let mut operation = node_type.clone();
    if obj.get("Parallel Aware").and_then(Value::as_bool) == Some(true) && !operation.starts_with("Parallel") {
        operation = format!("Parallel {operation}");
    }
    if obj.get("Scan Direction").and_then(Value::as_str) == Some("Backward") {
        operation.push_str(" Backward");
    }

    let relation = text(obj.get("Relation Name"))
        .map(|r| match text(obj.get("Schema")) {
            Some(s) => format!("{s}.{r}"),
            None => r,
        })
        .or_else(|| text(obj.get("CTE Name")))
        .or_else(|| text(obj.get("Function Name")))
        .map(|r| match text(obj.get("Alias")) {
            Some(alias) if alias != r && !r.ends_with(&format!(".{alias}")) => format!("{r} {alias}"),
            _ => r,
        });

    let details = DETAILS
        .iter()
        .filter(|k| !(**k == "Join Type" && obj.get("Join Type").and_then(Value::as_str) == Some("Inner")))
        .filter_map(|k| {
            let v = text(obj.get(*k))?;
            Some(match *k {
                "Sort Method" => match (text(obj.get("Sort Space Used")), text(obj.get("Sort Space Type"))) {
                    (Some(used), Some(kind)) => format!("{k}: {v} ({kind} {used} kB)"),
                    _ => format!("{k}: {v}"),
                },
                _ => format!("{k}: {v}"),
            })
        })
        .collect();

    let loops = num(obj.get("Actual Loops"));
    let actual_rows = num(obj.get("Actual Rows"));
    let actual_time_ms = num(obj.get("Actual Total Time")).map(|t| t * loops.unwrap_or(1.0));
    let sort_method = text(obj.get("Sort Method")).unwrap_or_default().to_lowercase();
    let disk_sort = obj.get("Sort Space Type").and_then(Value::as_str) == Some("Disk")
        || sort_method.contains("external")
        || num(obj.get("Hash Batches")).is_some_and(|b| b > 1.0);
    let full_scan = node_type == "Seq Scan";
    let scanned_rows = actual_rows.map(|r| r + num(obj.get("Rows Removed by Filter")).unwrap_or(0.0));

    let mut props = obj.clone();
    let children = match props.remove("Plans") {
        Some(Value::Array(plans)) => plans.iter().filter_map(Value::as_object).map(node).collect(),
        _ => vec![],
    };

    PlanNode {
        operation,
        relation,
        index: text(obj.get("Index Name")),
        details,
        estimated_rows: num(obj.get("Plan Rows")),
        actual_rows,
        loops,
        startup_cost: num(obj.get("Startup Cost")),
        total_cost: num(obj.get("Total Cost")),
        actual_time_ms,
        props,
        children,
        flags: Flags { full_scan, disk_sort, nested_loop: node_type == "Nested Loop", scanned_rows },
        ..PlanNode::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::PlanWarning;
    use serde_json::json;

    const ESTIMATED: &str = r#"[
      {
        "Plan": {
          "Node Type": "Sort", "Parallel Aware": false, "Startup Cost": 1255.12, "Total Cost": 1257.62,
          "Plan Rows": 1000, "Plan Width": 44, "Sort Key": ["o.created_at DESC"],
          "Plans": [
            {
              "Node Type": "Hash Join", "Parent Relationship": "Outer", "Parallel Aware": false, "Join Type": "Inner",
              "Startup Cost": 30.5, "Total Cost": 1205.29, "Plan Rows": 1000, "Plan Width": 44, "Inner Unique": true,
              "Hash Cond": "(o.customer_id = c.id)",
              "Plans": [
                { "Node Type": "Seq Scan", "Parent Relationship": "Outer", "Parallel Aware": false,
                  "Relation Name": "orders", "Alias": "o", "Startup Cost": 0.0, "Total Cost": 1150.0,
                  "Plan Rows": 50000, "Plan Width": 20, "Filter": "(status = 'paid'::text)" },
                { "Node Type": "Hash", "Parent Relationship": "Inner", "Parallel Aware": false,
                  "Startup Cost": 18.0, "Total Cost": 18.0, "Plan Rows": 1000, "Plan Width": 28,
                  "Plans": [
                    { "Node Type": "Index Scan", "Parent Relationship": "Outer", "Parallel Aware": false,
                      "Scan Direction": "Forward", "Index Name": "customers_pkey", "Relation Name": "customers",
                      "Alias": "c", "Startup Cost": 0.29, "Total Cost": 18.0, "Plan Rows": 1000, "Plan Width": 28,
                      "Index Cond": "(id < 1000)" }
                  ]
                }
              ]
            }
          ]
        }
      }
    ]"#;

    #[test]
    fn nested_plans_from_json_text() {
        let plan = parse(&Value::String(ESTIMATED.into()), false).unwrap();
        assert_eq!(plan.format, "postgresql-json");
        assert_eq!(plan.node_count, 5);
        let root = &plan.root;
        assert_eq!(root.operation, "Sort");
        assert_eq!(root.details, vec!["Sort Key: o.created_at DESC"]);
        assert_eq!(root.total_cost, Some(1257.62));
        assert!((root.self_cost.unwrap() - 52.33).abs() < 1e-9);
        let join = &root.children[0];
        assert_eq!(join.operation, "Hash Join");
        assert_eq!(join.details, vec!["Hash Cond: (o.customer_id = c.id)"]);
        assert!(join.props.get("Plans").is_none());
        assert_eq!(join.props["Inner Unique"], json!(true));
        let seq = &join.children[0];
        assert_eq!(seq.relation.as_deref(), Some("orders o"));
        assert_eq!(seq.warnings, vec![PlanWarning::FullScan { rows: Some(50_000.0) }]);
        assert!((seq.cost_share.unwrap() - 1150.0 / 1257.62).abs() < 1e-9);
        let index = &join.children[1].children[0];
        assert_eq!(index.index.as_deref(), Some("customers_pkey"));
        assert_eq!(index.details, vec!["Index Cond: (id < 1000)"]);
        assert_eq!(plan.total_cost, Some(1257.62));
        assert!(plan.raw.contains("\"Node Type\": \"Sort\""));
    }

    #[test]
    fn analyze_times_loops_and_warnings() {
        let output = json!([{
            "Plan": {
                "Node Type": "Nested Loop", "Join Type": "Left", "Startup Cost": 0.29, "Total Cost": 900.0,
                "Plan Rows": 10, "Actual Startup Time": 0.02, "Actual Total Time": 40.0, "Actual Rows": 4000, "Actual Loops": 1,
                "Plans": [
                    { "Node Type": "Seq Scan", "Relation Name": "items", "Alias": "items", "Total Cost": 100.0,
                      "Plan Rows": 10, "Actual Total Time": 10.0, "Actual Rows": 4000, "Actual Loops": 1,
                      "Rows Removed by Filter": 20000, "Filter": "(qty > 0)" },
                    { "Node Type": "Index Scan", "Index Name": "stock_pkey", "Relation Name": "stock", "Alias": "s",
                      "Total Cost": 0.5, "Plan Rows": 1, "Actual Total Time": 0.005, "Actual Rows": 1, "Actual Loops": 4000 },
                    { "Node Type": "Sort", "Total Cost": 10.0, "Plan Rows": 1, "Actual Total Time": 2.0, "Actual Rows": 1,
                      "Actual Loops": 1, "Sort Method": "external merge", "Sort Space Used": 2048, "Sort Space Type": "Disk" }
                ]
            },
            "Planning Time": 0.3,
            "Execution Time": 41.2
        }]);
        let plan = parse(&output, true).unwrap();
        assert!(plan.analyzed);
        assert_eq!(plan.planning_time_ms, Some(0.3));
        assert_eq!(plan.execution_time_ms, Some(41.2));
        let root = &plan.root;
        assert_eq!(root.details, vec!["Join Type: Left"]);
        assert_eq!(root.relation, None);
        assert!(root.warnings.contains(&PlanWarning::ManyLoops { loops: 4000.0 }));
        assert!(root.warnings.iter().any(|w| matches!(w, PlanWarning::Misestimate { .. })));
        let scan = &root.children[0];
        assert_eq!(scan.relation.as_deref(), Some("items"));
        assert!(scan.warnings.contains(&PlanWarning::FullScan { rows: Some(24_000.0) }));
        let index = &root.children[1];
        assert_eq!(index.actual_time_ms, Some(20.0));
        assert!(index.warnings.is_empty());
        let sort = &root.children[2];
        assert_eq!(sort.details, vec!["Sort Method: external merge (Disk 2048 kB)"]);
        assert_eq!(sort.warnings, vec![PlanWarning::DiskSort]);
        // 40 ms in all, 10 + 20 + 2 in the children: 8 ms in the join itself.
        assert_eq!(root.self_time_ms, Some(8.0));
        assert_eq!(plan.total_time_ms, Some(40.0));
        assert_eq!(index.time_share, Some(0.5));
    }

    #[test]
    fn rejects_output_without_plan() {
        assert!(parse(&json!([{ "Foo": 1 }]), false).is_err());
        assert!(parse(&Value::String("not json".into()), false).is_err());
    }
}
