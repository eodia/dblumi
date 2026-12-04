//! Visual execution plans: each driver's own plan output (PostgreSQL and MySQL
//! JSON, MySQL `EXPLAIN ANALYZE` trees, SQLite `EXPLAIN QUERY PLAN` rows, SQL
//! Server showplan XML, Oracle `PLAN_TABLE` rows) normalised into one tree of
//! [`PlanNode`]s with exclusive costs/times, their share of the whole plan and
//! warnings. The raw output is kept next to it. Served by `POST /api/v1/query/explain`.

pub mod mssql;
pub mod mysql;
pub mod oracle;
pub mod pg;
pub mod route;
pub mod sqlite;
pub mod xml;

use serde::Serialize;
use serde_json::{Map, Value};

/// A full scan reading at least this many rows is worth a warning.
pub const FULL_SCAN_ROWS: f64 = 10_000.0;
/// Estimated vs actual rows off by more than this factor is a misestimate.
pub const MISESTIMATE_FACTOR: f64 = 10.0;
/// A nested loop whose inner side runs this many times is worth a warning.
pub const MANY_LOOPS: f64 = 1_000.0;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PlanWarning {
    /// Sequential/full scan of a large (or unknown-sized) relation.
    FullScan { rows: Option<f64> },
    /// Estimated and actual rows differ by `factor` (> [`MISESTIMATE_FACTOR`]).
    Misestimate { estimated: f64, actual: f64, factor: f64 },
    /// A sort or hash that spilled to disk / tempdb.
    DiskSort,
    /// Nested loop whose inner side runs `loops` times (actual, or the outer
    /// side's estimated rows).
    ManyLoops { loops: f64 },
    /// SQL Server: join without predicate.
    NoJoinPredicate,
    /// SQL Server: columns without statistics.
    MissingStats,
}

/// Facts set by the parsers, turned into warnings by [`finalize`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Flags {
    pub full_scan: bool,
    pub disk_sort: bool,
    pub nested_loop: bool,
    /// Rows a full scan reads (before filtering), when known.
    pub scanned_rows: Option<f64>,
}

/// One operator of a plan. Costs are in the database's own units; times in ms.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanNode {
    /// Pre-order index, assigned by [`finalize`].
    pub id: usize,
    pub operation: String,
    pub relation: Option<String>,
    pub index: Option<String>,
    pub details: Vec<String>,
    /// Estimated rows (per loop where the database reports per-loop figures).
    pub estimated_rows: Option<f64>,
    /// Actual rows (per loop, like `estimated_rows`), ANALYZE only.
    pub actual_rows: Option<f64>,
    pub loops: Option<f64>,
    pub startup_cost: Option<f64>,
    /// Cost of this node INCLUDING its children.
    pub total_cost: Option<f64>,
    /// Cost of this node alone: `total_cost` minus the children's.
    pub self_cost: Option<f64>,
    /// `self_cost` / sum of every node's `self_cost` (0..1).
    pub cost_share: Option<f64>,
    /// Time spent in this node INCLUDING its children, all loops, ANALYZE only.
    pub actual_time_ms: Option<f64>,
    pub self_time_ms: Option<f64>,
    pub time_share: Option<f64>,
    pub warnings: Vec<PlanWarning>,
    /// Every property the database reported for this node.
    pub props: Map<String, Value>,
    pub children: Vec<PlanNode>,
    #[serde(skip)]
    pub flags: Flags,
}

impl PlanNode {
    pub fn new(operation: impl Into<String>) -> Self {
        Self { operation: operation.into(), ..Default::default() }
    }

    fn count(&self) -> usize {
        1 + self.children.iter().map(PlanNode::count).sum::<usize>()
    }
}

/// A normalised plan.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    /// Source format: `postgresql-json`, `mysql-json`, `mysql-analyze`,
    /// `sqlite-eqp`, `mssql-showplan`, `oracle-plan-table`.
    pub format: &'static str,
    pub analyzed: bool,
    pub root: PlanNode,
    pub total_cost: Option<f64>,
    pub total_time_ms: Option<f64>,
    pub planning_time_ms: Option<f64>,
    pub execution_time_ms: Option<f64>,
    pub node_count: usize,
    /// The database's output, as text (pretty JSON, tree text, XML or rows as JSON).
    pub raw: String,
    /// `json`, `text` or `xml`.
    pub raw_format: &'static str,
}

impl Plan {
    /// Builds and [`finalize`]s a plan.
    pub fn new(format: &'static str, analyzed: bool, mut root: PlanNode, raw: String, raw_format: &'static str) -> Self {
        let (total_cost, total_time_ms) = finalize(&mut root);
        Plan {
            format,
            analyzed,
            node_count: root.count(),
            root,
            total_cost,
            total_time_ms,
            planning_time_ms: None,
            execution_time_ms: None,
            raw,
            raw_format,
        }
    }
}

/// Assigns ids, derives exclusive costs/times and their shares, and adds the
/// warnings. Returns the sums of the exclusive costs and times.
pub fn finalize(root: &mut PlanNode) -> (Option<f64>, Option<f64>) {
    exclusive(root);
    let total_cost = sum_self(root, |n| n.self_cost);
    let total_time = sum_self(root, |n| n.self_time_ms);
    let mut next = 0;
    annotate(root, total_cost, total_time, &mut next);
    (total_cost, total_time)
}

fn exclusive(node: &mut PlanNode) {
    for c in &mut node.children {
        exclusive(c);
    }
    let child_cost: f64 = node.children.iter().filter_map(|c| c.total_cost).sum();
    node.self_cost = node.total_cost.map(|t| (t - child_cost).max(0.0));
    let child_time: f64 = node.children.iter().filter_map(|c| c.actual_time_ms).sum();
    node.self_time_ms = node.actual_time_ms.map(|t| (t - child_time).max(0.0));
}

fn sum_self(node: &PlanNode, f: fn(&PlanNode) -> Option<f64>) -> Option<f64> {
    let own = f(node);
    let children: Vec<f64> = node.children.iter().filter_map(|c| sum_self(c, f)).collect();
    if own.is_none() && children.is_empty() {
        return None;
    }
    Some(own.unwrap_or(0.0) + children.iter().sum::<f64>())
}

fn share(part: Option<f64>, total: Option<f64>) -> Option<f64> {
    match (part, total) {
        (Some(p), Some(t)) if t > 0.0 => Some((p / t).clamp(0.0, 1.0)),
        (Some(_), Some(_)) => Some(0.0),
        _ => None,
    }
}

fn annotate(node: &mut PlanNode, total_cost: Option<f64>, total_time: Option<f64>, next: &mut usize) {
    node.id = *next;
    *next += 1;
    node.cost_share = share(node.self_cost, total_cost);
    node.time_share = share(node.self_time_ms, total_time);
    add_warnings(node);
    for c in &mut node.children {
        annotate(c, total_cost, total_time, next);
    }
}

fn add_warnings(node: &mut PlanNode) {
    let mut found = Vec::new();
    if node.flags.full_scan {
        let rows = node.flags.scanned_rows.or(node.actual_rows).or(node.estimated_rows);
        if rows.is_none_or(|r| r >= FULL_SCAN_ROWS) {
            found.push(PlanWarning::FullScan { rows });
        }
    }
    if let (Some(est), Some(act)) = (node.estimated_rows, node.actual_rows) {
        if node.loops.is_none_or(|l| l > 0.0) {
            let (e, a) = (est.max(1.0), act.max(1.0));
            let factor = (e / a).max(a / e);
            if factor > MISESTIMATE_FACTOR {
                found.push(PlanWarning::Misestimate { estimated: est, actual: act, factor });
            }
        }
    }
    if node.flags.disk_sort {
        found.push(PlanWarning::DiskSort);
    }
    if node.flags.nested_loop && node.children.len() >= 2 {
        let inner_loops = node.children[1..].iter().filter_map(|c| c.loops).reduce(f64::max);
        let loops = inner_loops.or_else(|| node.children[0].estimated_rows);
        if let Some(loops) = loops.filter(|l| *l >= MANY_LOOPS) {
            found.push(PlanWarning::ManyLoops { loops });
        }
    }
    for w in found {
        if !node.warnings.contains(&w) {
            node.warnings.push(w);
        }
    }
}

/// A number from a JSON number or a numeric string (MySQL writes `"1.20"`).
pub fn num(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|n| n.is_finite()),
        _ => None,
    }
}

/// A scalar property (or array of scalars) as display text; `None` for null,
/// empty strings, objects and arrays of objects.
pub fn text(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Array(items) if !items.is_empty() && items.iter().all(|i| !i.is_object() && !i.is_array()) => Some(
            items
                .iter()
                .map(|i| match i {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .collect::<Vec<_>>()
                .join(", "),
        ),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(op: &str, total: Option<f64>, children: Vec<PlanNode>) -> PlanNode {
        PlanNode { total_cost: total, children, ..PlanNode::new(op) }
    }

    #[test]
    fn exclusive_costs_and_shares_add_up() {
        let mut root = node(
            "Hash Join",
            Some(100.0),
            vec![node("Seq Scan", Some(60.0), vec![]), node("Hash", Some(30.0), vec![node("Seq Scan", Some(20.0), vec![])])],
        );
        let (total, time) = finalize(&mut root);
        assert_eq!(total, Some(100.0));
        assert_eq!(time, None);
        assert_eq!(root.self_cost, Some(10.0));
        assert_eq!(root.children[0].self_cost, Some(60.0));
        assert_eq!(root.children[1].self_cost, Some(10.0));
        assert_eq!(root.children[1].children[0].self_cost, Some(20.0));
        assert_eq!(root.children[0].cost_share, Some(0.6));
        assert_eq!(root.children[0].time_share, None);
        let ids = [root.id, root.children[0].id, root.children[1].id, root.children[1].children[0].id];
        assert_eq!(ids, [0, 1, 2, 3]);
    }

    #[test]
    fn exclusive_values_never_go_negative() {
        // Parallel plans can report children costlier/longer than their parent.
        let child = PlanNode { actual_time_ms: Some(8.0), ..node("Parallel Seq Scan", Some(12.0), vec![]) };
        let mut root = PlanNode { actual_time_ms: Some(5.0), ..node("Gather", Some(10.0), vec![child]) };
        let (total, time) = finalize(&mut root);
        assert_eq!(root.self_cost, Some(0.0));
        assert_eq!(root.self_time_ms, Some(0.0));
        assert_eq!(total, Some(12.0));
        assert_eq!(time, Some(8.0));
        assert_eq!(root.children[0].time_share, Some(1.0));
    }

    #[test]
    fn warnings() {
        let scan = PlanNode {
            estimated_rows: Some(50_000.0),
            actual_rows: Some(3.0),
            loops: Some(1.0),
            flags: Flags { full_scan: true, scanned_rows: Some(50_000.0), ..Flags::default() },
            ..PlanNode::new("Seq Scan")
        };
        let small = PlanNode { estimated_rows: Some(10.0), flags: Flags { full_scan: true, ..Flags::default() }, ..PlanNode::new("Seq Scan") };
        let inner = PlanNode { loops: Some(5000.0), ..PlanNode::new("Index Scan") };
        let mut root = PlanNode {
            flags: Flags { nested_loop: true, disk_sort: true, ..Flags::default() },
            children: vec![scan, inner, small],
            ..PlanNode::new("Nested Loop")
        };
        finalize(&mut root);
        assert_eq!(root.warnings, vec![PlanWarning::DiskSort, PlanWarning::ManyLoops { loops: 5000.0 }]);
        assert_eq!(root.children[0].warnings.len(), 2);
        assert!(matches!(root.children[0].warnings[1], PlanWarning::Misestimate { factor, .. } if factor > 16_000.0));
        assert!(root.children[2].warnings.is_empty());
        let json = serde_json::to_value(&root.children[0].warnings[0]).unwrap();
        assert_eq!(json, serde_json::json!({ "kind": "fullScan", "rows": 50000.0 }));
    }
}
