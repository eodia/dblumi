//! MySQL / MariaDB: `EXPLAIN FORMAT=JSON` and the `EXPLAIN ANALYZE` text tree
//! (MySQL 8.0.18+).

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value};

use super::{num, text, Flags, Plan, PlanNode};

/// Keys holding nested plan structures (the other keys become properties).
const STRUCTURE: [&str; 17] = [
    "table",
    "nested_loop",
    "ordering_operation",
    "grouping_operation",
    "duplicates_removal",
    "windowing",
    "buffer_result",
    "union_result",
    "query_block",
    "query_specifications",
    "materialized_from_subquery",
    "attached_subqueries",
    "optimized_away_subqueries",
    "order_by_subqueries",
    "group_by_subqueries",
    "having_subqueries",
    "select_list_subqueries",
];

/// `output` is the single `EXPLAIN` value: the JSON document as text (or parsed).
pub fn parse_json(output: &Value) -> Result<Plan, String> {
    let value = match output {
        Value::String(s) => serde_json::from_str::<Value>(s).map_err(|e| format!("Plan JSON illisible : {e}"))?,
        other => other.clone(),
    };
    let block = value.get("query_block").and_then(Value::as_object).ok_or("Plan MySQL sans « query_block ».")?;
    let root = query_block(block);
    let raw = serde_json::to_string_pretty(&value).unwrap_or_default();
    Ok(Plan::new("mysql-json", false, root, raw, "json"))
}

fn props_of(obj: &Map<String, Value>) -> Map<String, Value> {
    obj.iter().filter(|(k, _)| !STRUCTURE.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// `own` plus the children's totals, `None` when nothing is known.
fn set_total(node: &mut PlanNode, own: Option<f64>) {
    let children: Vec<f64> = node.children.iter().filter_map(|c| c.total_cost).collect();
    node.total_cost = match (own, children.is_empty()) {
        (None, true) => None,
        (own, _) => Some(own.unwrap_or(0.0) + children.iter().sum::<f64>()),
    };
}

fn query_block(obj: &Map<String, Value>) -> PlanNode {
    let mut node = PlanNode::new(match text(obj.get("select_id")) {
        Some(id) => format!("Query block #{id}"),
        None => "Query block".to_string(),
    });
    node.props = props_of(obj);
    fill(&mut node, obj);
    set_total(&mut node, None);
    if let Some(cost) = num(obj.get("cost_info").and_then(|c| c.get("query_cost"))) {
        node.details.push(format!("query_cost: {cost}"));
        if node.total_cost.is_none_or(|t| cost > t) {
            node.total_cost = Some(cost);
        }
    }
    node
}

/// Adds the nested structures of `obj` as children of `node`.
fn fill(node: &mut PlanNode, obj: &Map<String, Value>) {
    for (key, v) in obj {
        match (key.as_str(), v) {
            ("table", Value::Object(t)) => node.children.push(table(t)),
            ("query_block", Value::Object(b)) => node.children.push(query_block(b)),
            ("nested_loop", Value::Array(items)) => {
                let mut nl = PlanNode::new("Nested loop");
                for item in items.iter().filter_map(Value::as_object) {
                    fill(&mut nl, item);
                }
                // Each table after the first runs once per row produced so far.
                for i in 1..nl.children.len() {
                    if let Some(prev) = num(nl.children[i - 1].props.get("rows_produced_per_join")) {
                        nl.children[i].loops = Some(prev);
                    }
                }
                nl.flags.nested_loop = true;
                set_total(&mut nl, None);
                node.children.push(nl);
            }
            ("ordering_operation", Value::Object(o)) => {
                let op = if o.get("using_filesort").and_then(Value::as_bool) == Some(true) { "Sort (filesort)" } else { "Order" };
                node.children.push(wrapper(op, o, num(o.get("cost_info").and_then(|c| c.get("sort_cost")))));
            }
            ("grouping_operation", Value::Object(o)) => node.children.push(wrapper("Group", o, None)),
            ("duplicates_removal", Value::Object(o)) => node.children.push(wrapper("Distinct", o, None)),
            ("windowing", Value::Object(o)) => node.children.push(wrapper("Window", o, None)),
            ("buffer_result", Value::Object(o)) => node.children.push(wrapper("Buffer result", o, None)),
            ("materialized_from_subquery", Value::Object(o)) => node.children.push(wrapper("Materialize", o, None)),
            ("union_result", Value::Object(o)) => {
                let mut union = wrapper("Union", o, None);
                if let Some(Value::Array(specs)) = o.get("query_specifications") {
                    for spec in specs.iter().filter_map(Value::as_object) {
                        fill(&mut union, spec);
                    }
                    set_total(&mut union, None);
                }
                node.children.push(union);
            }
            (k, Value::Array(items)) if k.ends_with("_subqueries") => {
                for item in items.iter().filter_map(Value::as_object) {
                    let mut op = "Subquery".to_string();
                    if item.get("dependent").and_then(Value::as_bool) == Some(true) {
                        op = "Dependent subquery".into();
                    }
                    let mut sub = wrapper(&op, item, None);
                    sub.details.insert(0, k.replace('_', " "));
                    node.children.push(sub);
                }
            }
            ("message", Value::String(m)) => node.details.push(m.clone()),
            _ => {}
        }
    }
}

fn wrapper(operation: &str, obj: &Map<String, Value>, own: Option<f64>) -> PlanNode {
    let mut node = PlanNode::new(operation);
    for key in ["using_temporary_table", "using_filesort", "cacheable"] {
        if let Some(v) = obj.get(key).and_then(Value::as_bool) {
            node.details.push(format!("{key}: {v}"));
        }
    }
    if let Some(name) = text(obj.get("table_name")) {
        node.relation = Some(name);
    }
    node.props = props_of(obj);
    fill(&mut node, obj);
    set_total(&mut node, own);
    node
}

fn table(obj: &Map<String, Value>) -> PlanNode {
    let access = text(obj.get("access_type")).unwrap_or_default();
    let operation = match access.as_str() {
        "ALL" => "Full table scan".to_string(),
        "index" => "Full index scan".to_string(),
        "range" => "Index range scan".to_string(),
        "ref" => "Index lookup".to_string(),
        "eq_ref" => "Unique index lookup".to_string(),
        "ref_or_null" => "Index lookup (or null)".to_string(),
        "const" | "system" => "Constant row".to_string(),
        "fulltext" => "Full-text search".to_string(),
        "index_merge" => "Index merge".to_string(),
        "unique_subquery" | "index_subquery" => "Subquery index lookup".to_string(),
        "" => "Table".to_string(),
        other => format!("Access {other}"),
    };
    let mut details = Vec::new();
    for key in ["attached_condition", "ref", "used_key_parts", "possible_keys", "filtered", "rows_produced_per_join"] {
        if let Some(v) = text(obj.get(key)) {
            details.push(format!("{key}: {v}"));
        }
    }
    for key in ["using_index", "using_join_buffer", "using_temporary_table", "using_MRR", "using_where"] {
        match obj.get(key) {
            Some(Value::Bool(true)) => details.push(key.replace('_', " ")),
            Some(Value::String(s)) => details.push(format!("{}: {s}", key.replace('_', " "))),
            _ => {}
        }
    }
    let cost = obj.get("cost_info");
    let own = match (num(cost.and_then(|c| c.get("read_cost"))), num(cost.and_then(|c| c.get("eval_cost")))) {
        (None, None) => None,
        (r, e) => Some(r.unwrap_or(0.0) + e.unwrap_or(0.0)),
    };
    // MariaDB writes `rows`, MySQL `rows_examined_per_scan`.
    let estimated_rows = num(obj.get("rows_examined_per_scan")).or_else(|| num(obj.get("rows")));
    let mut node = PlanNode {
        operation,
        relation: text(obj.get("table_name")),
        index: text(obj.get("key")),
        details,
        estimated_rows,
        // MariaDB `ANALYZE FORMAT=JSON`.
        actual_rows: num(obj.get("r_rows")),
        props: props_of(obj),
        flags: Flags { full_scan: access == "ALL", scanned_rows: estimated_rows, ..Flags::default() },
        ..PlanNode::default()
    };
    fill(&mut node, obj);
    set_total(&mut node, own);
    node
}

static COST: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\(cost=([0-9.eE+-]+)(?:\.\.([0-9.eE+-]+))?\s+rows=([0-9.eE+-]+)\)").unwrap());
static ACTUAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\(actual time=([0-9.eE+-]+)\.\.([0-9.eE+-]+)\s+rows=([0-9.eE+-]+)\s+loops=([0-9.eE+-]+)\)").unwrap()
});
static NEVER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\(never executed\)").unwrap());
static ON: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(.*?) on (\S+)(?: using (\S+))?(.*)$").unwrap());

fn f(s: Option<regex::Match<'_>>) -> Option<f64> {
    s.and_then(|m| m.as_str().parse::<f64>().ok()).filter(|n| n.is_finite())
}

/// `EXPLAIN ANALYZE` (or `FORMAT=TREE`) output: `-> ` lines indented by 4 spaces per level.
pub fn parse_tree(output: &str, analyzed: bool) -> Result<Plan, String> {
    let mut items: Vec<(usize, PlanNode)> = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim_start();
        let Some(body) = trimmed.strip_prefix("->") else {
            // A wrapped line belongs to the previous node.
            if let (Some((_, last)), false) = (items.last_mut(), trimmed.is_empty()) {
                last.details.push(trimmed.to_string());
            }
            continue;
        };
        let level = (line.len() - trimmed.len()) / 4;
        items.push((level, tree_node(body.trim())));
    }
    if items.is_empty() {
        return Err("Plan MySQL vide.".into());
    }
    let base = items.iter().map(|(l, _)| *l).min().unwrap_or(0);
    let mut iter = items.into_iter().map(|(l, n)| (l - base, n)).peekable();
    let mut roots = build(&mut iter, 0);
    let root = if roots.len() == 1 {
        roots.remove(0)
    } else {
        PlanNode { children: roots, ..PlanNode::new("Query") }
    };
    Ok(Plan::new(if analyzed { "mysql-analyze" } else { "mysql-tree" }, analyzed, root, output.to_string(), "text"))
}

fn build<I: Iterator<Item = (usize, PlanNode)>>(iter: &mut std::iter::Peekable<I>, level: usize) -> Vec<PlanNode> {
    let mut out: Vec<PlanNode> = Vec::new();
    while let Some((l, _)) = iter.peek() {
        let l = *l;
        if l < level {
            break;
        }
        if l > level {
            // Deeper than expected: children of the last node (or of a missing one).
            let children = build(iter, l);
            match out.last_mut() {
                Some(parent) => parent.children.extend(children),
                None => out.extend(children),
            }
            continue;
        }
        if let Some((_, node)) = iter.next() {
            out.push(node);
        }
    }
    out
}

fn tree_node(body: &str) -> PlanNode {
    let mut node = PlanNode::default();
    let mut props = Map::new();
    if let Some(c) = COST.captures(body) {
        let (a, b) = (f(c.get(1)), f(c.get(2)));
        node.startup_cost = b.and(a);
        node.total_cost = b.or(a);
        node.estimated_rows = f(c.get(3));
        props.insert("cost".into(), Value::String(c[0].trim_matches(|ch| ch == '(' || ch == ')').to_string()));
    }
    if let Some(c) = ACTUAL.captures(body) {
        node.loops = f(c.get(4));
        node.actual_rows = f(c.get(3));
        node.actual_time_ms = f(c.get(2)).map(|t| t * node.loops.unwrap_or(1.0));
        props.insert("actual".into(), Value::String(c[0].trim_matches(|ch| ch == '(' || ch == ')').to_string()));
    } else if NEVER.is_match(body) {
        node.loops = Some(0.0);
        node.actual_rows = Some(0.0);
        node.actual_time_ms = Some(0.0);
        props.insert("actual".into(), Value::String("never executed".into()));
    }
    let desc = NEVER.replace_all(&ACTUAL.replace_all(&COST.replace_all(body, ""), ""), "").trim().to_string();
    props.insert("description".into(), Value::String(desc.clone()));

    if let Some(c) = ON.captures(&desc).filter(|c| !c[1].contains(':')) {
        node.operation = c[1].trim().to_string();
        node.relation = Some(c[2].to_string());
        node.index = c.get(3).map(|m| m.as_str().to_string());
        let rest = c.get(4).map_or("", |m| m.as_str()).trim();
        if !rest.is_empty() {
            node.details.push(rest.to_string());
        }
    } else if let Some((op, rest)) = desc.split_once(": ") {
        node.operation = op.trim().to_string();
        node.details.push(rest.trim().to_string());
    } else {
        node.operation = desc.clone();
    }
    let op = node.operation.to_lowercase();
    let on_temp = node.relation.as_deref().is_some_and(|r| r.starts_with('<'));
    node.flags = Flags {
        full_scan: op == "table scan" && !on_temp,
        nested_loop: op.starts_with("nested loop"),
        disk_sort: false,
        scanned_rows: None,
    };
    node.props = props;
    node
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::PlanWarning;

    const JSON: &str = r#"{
      "query_block": {
        "select_id": 1,
        "cost_info": { "query_cost": "1356.35" },
        "ordering_operation": {
          "using_filesort": true,
          "nested_loop": [
            { "table": { "table_name": "c", "access_type": "ALL", "possible_keys": ["PRIMARY"],
                "rows_examined_per_scan": 20000, "rows_produced_per_join": 20000, "filtered": "100.00",
                "cost_info": { "read_cost": "6.25", "eval_cost": "200.00", "prefix_cost": "206.25", "data_read_per_join": "1M" },
                "used_columns": ["id", "name"] } },
            { "table": { "table_name": "o", "access_type": "ref", "possible_keys": ["idx_customer"], "key": "idx_customer",
                "used_key_parts": ["customer_id"], "key_length": "4", "ref": ["shop.c.id"],
                "rows_examined_per_scan": 5, "rows_produced_per_join": 10000, "filtered": "10.00",
                "cost_info": { "read_cost": "1000.10", "eval_cost": "150.00", "prefix_cost": "1356.35" },
                "attached_condition": "(`shop`.`o`.`status` = 'paid')",
                "attached_subqueries": [
                  { "dependent": true, "cacheable": false,
                    "query_block": { "select_id": 2, "cost_info": { "query_cost": "0.35" },
                      "table": { "table_name": "p", "access_type": "eq_ref", "key": "PRIMARY", "rows_examined_per_scan": 1,
                        "cost_info": { "read_cost": "0.25", "eval_cost": "0.10" } } } }
                ] } }
          ]
        }
      }
    }"#;

    #[test]
    fn json_nested_loop_and_tables() {
        let plan = parse_json(&Value::String(JSON.into())).unwrap();
        assert_eq!(plan.format, "mysql-json");
        let root = &plan.root;
        assert_eq!(root.operation, "Query block #1");
        assert!((root.total_cost.unwrap() - (1356.35 + 0.35)).abs() < 1e-9);
        let sort = &root.children[0];
        assert_eq!(sort.operation, "Sort (filesort)");
        let nl = &sort.children[0];
        assert_eq!(nl.operation, "Nested loop");
        let (c, o) = (&nl.children[0], &nl.children[1]);
        assert_eq!(c.operation, "Full table scan");
        assert_eq!(c.relation.as_deref(), Some("c"));
        assert_eq!(c.self_cost, Some(206.25));
        assert_eq!(c.warnings, vec![PlanWarning::FullScan { rows: Some(20_000.0) }]);
        assert_eq!(o.operation, "Index lookup");
        assert_eq!(o.index.as_deref(), Some("idx_customer"));
        assert_eq!(o.loops, Some(20_000.0));
        assert!(o.details.iter().any(|d| d.starts_with("attached_condition: ")));
        assert_eq!(o.props["key_length"], "4");
        assert!(o.props.get("attached_subqueries").is_none());
        let sub = &o.children[0];
        assert_eq!(sub.operation, "Dependent subquery");
        assert_eq!(sub.children[0].operation, "Query block #2");
        assert_eq!(sub.children[0].children[0].operation, "Unique index lookup");
        assert!(nl.warnings.contains(&PlanWarning::ManyLoops { loops: 20_000.0 }));
        // Shares add up to 1.
        let mut sum = 0.0;
        fn walk(n: &PlanNode, sum: &mut f64) {
            *sum += n.cost_share.unwrap_or(0.0);
            n.children.iter().for_each(|c| walk(c, sum));
        }
        walk(root, &mut sum);
        assert!((sum - 1.0).abs() < 1e-9);
    }

    #[test]
    fn json_union_and_message() {
        let doc = serde_json::json!({ "query_block": { "union_result": { "using_temporary_table": true, "table_name": "<union1,2>",
            "query_specifications": [
                { "dependent": false, "query_block": { "select_id": 1, "message": "No tables used" } },
                { "dependent": false, "query_block": { "select_id": 2, "message": "No tables used" } }
            ] } } });
        let plan = parse_json(&doc).unwrap();
        let union = &plan.root.children[0];
        assert_eq!(union.operation, "Union");
        assert_eq!(union.children.len(), 2);
        assert_eq!(union.children[1].details, vec!["No tables used"]);
        assert_eq!(plan.total_cost, None);
    }

    const TREE: &str = "-> Sort: o.created_at DESC  (actual time=12.1..12.3 rows=500 loops=1)
    -> Nested loop inner join  (cost=1356.35 rows=10000) (actual time=0.2..11.0 rows=500 loops=1)
        -> Table scan on c  (cost=206.25 rows=20000) (actual time=0.1..4.0 rows=20000 loops=1)
        -> Filter: (o.`status` = 'paid')  (cost=0.25 rows=0.5) (actual time=0.0002..0.0003 rows=0.025 loops=20000)
            -> Index lookup on o using idx_customer (customer_id=c.id)  (cost=0.25 rows=5) (actual time=0.0001..0.0002 rows=5 loops=20000)
        -> Table scan on <temporary>  (never executed)
";

    #[test]
    fn analyze_tree() {
        let plan = parse_tree(TREE, true).unwrap();
        assert_eq!(plan.format, "mysql-analyze");
        assert_eq!(plan.node_count, 6);
        let root = &plan.root;
        assert_eq!(root.operation, "Sort");
        assert_eq!(root.details, vec!["o.created_at DESC"]);
        assert_eq!(root.actual_time_ms, Some(12.3));
        let nl = &root.children[0];
        assert_eq!(nl.operation, "Nested loop inner join");
        assert_eq!(nl.total_cost, Some(1356.35));
        assert_eq!(nl.children.len(), 3);
        assert!(nl.warnings.contains(&PlanWarning::ManyLoops { loops: 20_000.0 }));
        let scan = &nl.children[0];
        assert_eq!((scan.operation.as_str(), scan.relation.as_deref()), ("Table scan", Some("c")));
        assert_eq!(scan.warnings, vec![PlanWarning::FullScan { rows: Some(20_000.0) }]);
        let lookup = &nl.children[1].children[0];
        assert_eq!(lookup.operation, "Index lookup");
        assert_eq!(lookup.index.as_deref(), Some("idx_customer"));
        assert_eq!(lookup.details, vec!["(customer_id=c.id)"]);
        assert_eq!(lookup.actual_time_ms, Some(4.0));
        let never = &nl.children[2];
        assert_eq!(never.loops, Some(0.0));
        assert!(never.warnings.is_empty());
        assert!(plan.total_time_ms.is_some_and(|t| (t - 12.3).abs() < 1e-9));
    }
}
