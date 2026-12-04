//! SQL Server: `SET SHOWPLAN_XML ON` output (estimated plan; the runtime
//! counters of an actual plan are read too when present).

use serde_json::{Map, Value};

use super::xml::{self, Element};
use super::{Flags, Plan, PlanNode, PlanWarning};

pub fn parse(showplan: &str) -> Result<Plan, String> {
    let doc = xml::parse(showplan)?;
    if doc.name != "ShowPlanXML" {
        return Err("Ce n'est pas un plan XML SQL Server.".into());
    }
    let mut stmts = Vec::new();
    doc.find_all("StmtSimple", &mut stmts);
    let mut nodes: Vec<PlanNode> = stmts.into_iter().filter_map(statement).collect();
    let root = match nodes.len() {
        0 => return Err("Le plan SQL Server ne contient aucune instruction avec un plan.".into()),
        1 => nodes.remove(0),
        _ => PlanNode { children: nodes, ..PlanNode::new("Batch") },
    };
    let analyzed = has_runtime(&root);
    Ok(Plan::new("mssql-showplan", analyzed, root, showplan.to_string(), "xml"))
}

fn has_runtime(n: &PlanNode) -> bool {
    n.actual_rows.is_some() || n.children.iter().any(has_runtime)
}

fn f(v: Option<&str>) -> Option<f64> {
    v.and_then(|s| s.trim().parse::<f64>().ok()).filter(|n| n.is_finite())
}

fn props(el: &Element) -> Map<String, Value> {
    el.attrs.iter().map(|(k, v)| (k.clone(), Value::String(v.clone()))).collect()
}

fn unbracket(s: &str) -> String {
    s.split('.').map(|p| p.trim_start_matches('[').trim_end_matches(']')).collect::<Vec<_>>().join(".")
}

fn statement(stmt: &Element) -> Option<PlanNode> {
    let plan = stmt.child("QueryPlan")?;
    let rel = plan.child("RelOp")?;
    let mut node = PlanNode::new(stmt.attr("StatementType").unwrap_or("Statement").trim().to_string());
    if let Some(sql) = stmt.attr("StatementText") {
        node.details.push(sql.trim().to_string());
    }
    let mut missing = Vec::new();
    plan.find_all("MissingIndexGroup", &mut missing);
    for group in missing {
        let impact = group.attr("Impact").unwrap_or("?");
        let target = group.first("MissingIndex").map(|m| {
            let table = [m.attr("Schema"), m.attr("Table")].iter().flatten().map(|s| unbracket(s)).collect::<Vec<_>>().join(".");
            let mut cols = Vec::new();
            m.find_all("Column", &mut cols);
            format!("{table} ({})", cols.iter().filter_map(|c| c.attr("Name")).map(unbracket).collect::<Vec<_>>().join(", "))
        });
        node.details.push(format!("Missing index (impact {impact}%): {}", target.unwrap_or_default()));
    }
    node.total_cost = f(stmt.attr("StatementSubTreeCost"));
    node.estimated_rows = f(stmt.attr("StatementEstRows"));
    node.props = props(stmt);
    for (k, v) in &plan.attrs {
        node.props.insert(format!("QueryPlan.{k}"), Value::String(v.clone()));
    }
    node.children.push(relop(rel));
    Some(node)
}

/// First descendant named `name` that belongs to this operator (not to a nested RelOp).
fn own<'a>(el: &'a Element, name: &str) -> Option<&'a Element> {
    for c in &el.children {
        if c.name == "RelOp" {
            continue;
        }
        if c.name == name {
            return Some(c);
        }
        if let Some(found) = own(c, name) {
            return Some(found);
        }
    }
    None
}

/// The RelOps directly below this one (inside its operator element).
fn child_relops<'a>(el: &'a Element, out: &mut Vec<&'a Element>) {
    for c in &el.children {
        if c.name == "RelOp" {
            out.push(c);
        } else {
            child_relops(c, out);
        }
    }
}

fn scalar(el: &Element) -> Option<String> {
    el.first("ScalarOperator").and_then(|s| s.attr("ScalarString")).map(str::to_string)
}

fn relop(el: &Element) -> PlanNode {
    let physical = el.attr("PhysicalOp").unwrap_or("?").to_string();
    let logical = el.attr("LogicalOp").unwrap_or_default();
    let operation = if logical.is_empty() || logical == physical { physical.clone() } else { format!("{physical} ({logical})") };

    let object = own(el, "Object");
    let relation = object.and_then(|o| {
        let table = o.attr("Table")?;
        let name = [o.attr("Schema"), Some(table)].iter().flatten().map(|s| unbracket(s)).collect::<Vec<_>>().join(".");
        Some(match o.attr("Alias") {
            Some(alias) => format!("{name} {}", unbracket(alias)),
            None => name,
        })
    });
    let index = object.and_then(|o| o.attr("Index")).map(unbracket);

    let mut details = Vec::new();
    for (tag, label) in [
        ("SeekPredicates", "Seek"),
        ("Predicate", "Predicate"),
        ("ProbeResidual", "Residual"),
        ("Residual", "Residual"),
        ("OrderBy", "Order by"),
        ("GroupBy", "Group by"),
    ] {
        if let Some(text) = own(el, tag).and_then(scalar) {
            details.push(format!("{label}: {text}"));
        } else if let Some(cols) = own(el, tag).filter(|_| matches!(tag, "OrderBy" | "GroupBy")) {
            let mut refs = Vec::new();
            cols.find_all("ColumnReference", &mut refs);
            let names: Vec<String> = refs.iter().filter_map(|r| r.attr("Column")).map(unbracket).collect();
            if !names.is_empty() {
                details.push(format!("{label}: {}", names.join(", ")));
            }
        }
    }

    let mut warnings = Vec::new();
    let mut disk_sort = false;
    if let Some(w) = el.child("Warnings") {
        if matches!(w.attr("NoJoinPredicate"), Some("1" | "true")) {
            warnings.push(PlanWarning::NoJoinPredicate);
        }
        if w.child("ColumnsWithNoStatistics").is_some() {
            warnings.push(PlanWarning::MissingStats);
        }
        disk_sort = w.children.iter().any(|c| matches!(c.name.as_str(), "SpillToTempDb" | "SortSpillDetails" | "HashSpillDetails"));
    }

    // Actual plans (SET STATISTICS XML ON): one counter per thread.
    let mut counters = Vec::new();
    if let Some(rt) = el.child("RunTimeInformation") {
        rt.find_all("RunTimeCountersPerThread", &mut counters);
    }
    let sum = |attr: &str| -> Option<f64> {
        let values: Vec<f64> = counters.iter().filter_map(|c| f(c.attr(attr))).collect();
        (!values.is_empty()).then(|| values.iter().sum())
    };
    let executions = sum("ActualExecutions");
    let actual_rows = sum("ActualRows").map(|r| r / executions.filter(|e| *e > 0.0).unwrap_or(1.0));
    let actual_time_ms = counters.iter().filter_map(|c| f(c.attr("ActualElapsedms"))).reduce(f64::max);

    let mut children = Vec::new();
    child_relops(el, &mut children);

    let full_scan = matches!(physical.as_str(), "Table Scan" | "Clustered Index Scan");
    let scanned_rows = f(el.attr("EstimatedRowsRead")).or_else(|| f(el.attr("TableCardinality")));
    PlanNode {
        operation,
        relation,
        index,
        details,
        estimated_rows: f(el.attr("EstimateRows")),
        actual_rows,
        loops: executions,
        total_cost: f(el.attr("EstimatedTotalSubtreeCost")),
        actual_time_ms,
        warnings,
        props: props(el),
        children: children.into_iter().map(relop).collect(),
        flags: Flags { full_scan, disk_sort, nested_loop: physical == "Nested Loops", scanned_rows },
        ..PlanNode::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHOWPLAN: &str = r#"<?xml version="1.0" encoding="utf-16"?>
<ShowPlanXML xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xmlns:xsd="http://www.w3.org/2001/XMLSchema" Version="1.564" Build="16.0.1000.6" xmlns="http://schemas.microsoft.com/sqlserver/2004/07/showplan">
  <BatchSequence>
    <Batch>
      <Statements>
        <StmtSimple StatementText="SELECT o.id, c.name FROM orders o JOIN customers c ON c.id = o.customer_id WHERE o.status = 'paid' ORDER BY o.created_at" StatementId="1" StatementCompId="1" StatementType="SELECT" RetrievedFromCache="false" StatementSubTreeCost="1.2" StatementEstRows="5000" SecurityPolicyApplied="false" StatementOptmLevel="FULL" QueryHash="0x1" QueryPlanHash="0x2">
          <StatementSetOptions QUOTED_IDENTIFIER="true" ARITHABORT="true" CONCAT_NULL_YIELDS_NULL="true" ANSI_NULLS="true" ANSI_PADDING="true" ANSI_WARNINGS="true" NUMERIC_ROUNDABORT="false" />
          <QueryPlan CachedPlanSize="40" CompileTime="3" CompileCPU="3" CompileMemory="400">
            <MissingIndexes>
              <MissingIndexGroup Impact="71.5">
                <MissingIndex Database="[shop]" Schema="[dbo]" Table="[orders]">
                  <ColumnGroup Usage="EQUALITY"><Column Name="[status]" ColumnId="3" /></ColumnGroup>
                </MissingIndex>
              </MissingIndexGroup>
            </MissingIndexes>
            <RelOp NodeId="0" PhysicalOp="Sort" LogicalOp="Sort" EstimateRows="5000" EstimateIO="0.01" EstimateCPU="0.2" AvgRowSize="40" EstimatedTotalSubtreeCost="1.2" Parallel="0" EstimateRebinds="0" EstimateRewinds="0" EstimatedExecutionMode="Row">
              <OutputList />
              <Sort Distinct="0">
                <OrderBy>
                  <OrderByColumn Ascending="1"><ColumnReference Database="[shop]" Schema="[dbo]" Table="[orders]" Alias="[o]" Column="created_at" /></OrderByColumn>
                </OrderBy>
                <RelOp NodeId="1" PhysicalOp="Nested Loops" LogicalOp="Inner Join" EstimateRows="5000" EstimateIO="0" EstimateCPU="0.02" AvgRowSize="40" EstimatedTotalSubtreeCost="0.99" Parallel="0" EstimateRebinds="0" EstimateRewinds="0" EstimatedExecutionMode="Row">
                  <OutputList />
                  <NestedLoops Optimized="0">
                    <OuterReferences><ColumnReference Column="customer_id" /></OuterReferences>
                    <RelOp NodeId="2" PhysicalOp="Clustered Index Scan" LogicalOp="Clustered Index Scan" EstimateRows="5000" EstimatedRowsRead="200000" EstimateIO="0.5" EstimateCPU="0.2" AvgRowSize="30" EstimatedTotalSubtreeCost="0.7" TableCardinality="200000" Parallel="0" EstimateRebinds="0" EstimateRewinds="0" EstimatedExecutionMode="Row">
                      <OutputList />
                      <IndexScan Ordered="0" ForcedIndex="0" ForceScan="0" NoExpandHint="0" Storage="RowStore">
                        <DefinedValues />
                        <Object Database="[shop]" Schema="[dbo]" Table="[orders]" Index="[PK_orders]" Alias="[o]" IndexKind="Clustered" Storage="RowStore" />
                        <Predicate>
                          <ScalarOperator ScalarString="[shop].[dbo].[orders].[status] as [o].[status]=N'paid'"><Compare CompareOp="EQ" /></ScalarOperator>
                        </Predicate>
                      </IndexScan>
                    </RelOp>
                    <RelOp NodeId="3" PhysicalOp="Clustered Index Seek" LogicalOp="Clustered Index Seek" EstimateRows="1" EstimateIO="0.003" EstimateCPU="0.0001" AvgRowSize="20" EstimatedTotalSubtreeCost="0.27" Parallel="0" EstimateRebinds="4999" EstimateRewinds="0" EstimatedExecutionMode="Row">
                      <OutputList />
                      <IndexScan Ordered="1" ScanDirection="FORWARD" ForcedIndex="0" ForceSeek="0" ForceScan="0" NoExpandHint="0" Storage="RowStore">
                        <DefinedValues />
                        <Object Database="[shop]" Schema="[dbo]" Table="[customers]" Index="[PK_customers]" Alias="[c]" IndexKind="Clustered" Storage="RowStore" />
                        <SeekPredicates>
                          <SeekPredicateNew><SeekKeys><Prefix ScanType="EQ">
                            <RangeColumns><ColumnReference Column="id" /></RangeColumns>
                            <RangeExpressions><ScalarOperator ScalarString="[shop].[dbo].[orders].[customer_id] as [o].[customer_id]"><Identifier /></ScalarOperator></RangeExpressions>
                          </Prefix></SeekKeys></SeekPredicateNew>
                        </SeekPredicates>
                      </IndexScan>
                    </RelOp>
                  </NestedLoops>
                </RelOp>
              </Sort>
            </RelOp>
          </QueryPlan>
        </StmtSimple>
      </Statements>
    </Batch>
  </BatchSequence>
</ShowPlanXML>"#;

    #[test]
    fn showplan_relop_tree() {
        let plan = parse(SHOWPLAN).unwrap();
        assert_eq!(plan.format, "mssql-showplan");
        assert!(!plan.analyzed);
        assert_eq!(plan.node_count, 5);
        let stmt = &plan.root;
        assert_eq!(stmt.operation, "SELECT");
        assert!(stmt.details[0].starts_with("SELECT o.id"));
        assert_eq!(stmt.details[1], "Missing index (impact 71.5%): dbo.orders (status)");
        assert_eq!(stmt.self_cost, Some(0.0));
        let sort = &stmt.children[0];
        assert_eq!(sort.operation, "Sort");
        assert_eq!(sort.details, vec!["Order by: created_at"]);
        assert!((sort.self_cost.unwrap() - 0.21).abs() < 1e-9);
        let nl = &sort.children[0];
        assert_eq!(nl.operation, "Nested Loops (Inner Join)");
        assert_eq!(nl.children.len(), 2);
        assert!(nl.warnings.contains(&PlanWarning::ManyLoops { loops: 5000.0 }));
        let scan = &nl.children[0];
        assert_eq!(scan.relation.as_deref(), Some("dbo.orders o"));
        assert_eq!(scan.index.as_deref(), Some("PK_orders"));
        assert_eq!(scan.details, vec!["Predicate: [shop].[dbo].[orders].[status] as [o].[status]=N'paid'"]);
        assert_eq!(scan.warnings, vec![PlanWarning::FullScan { rows: Some(200_000.0) }]);
        assert_eq!(scan.props["TableCardinality"], "200000");
        let seek = &nl.children[1];
        assert_eq!(seek.operation, "Clustered Index Seek");
        assert_eq!(seek.details, vec!["Seek: [shop].[dbo].[orders].[customer_id] as [o].[customer_id]"]);
        assert!((plan.total_cost.unwrap() - 1.2).abs() < 1e-9);
    }

    #[test]
    fn runtime_counters_and_spills() {
        let xml = r#"<ShowPlanXML><BatchSequence><Batch><Statements>
          <StmtSimple StatementType="SELECT" StatementSubTreeCost="2"><QueryPlan>
            <RelOp NodeId="0" PhysicalOp="Sort" LogicalOp="Sort" EstimateRows="10" EstimatedTotalSubtreeCost="2">
              <Warnings NoJoinPredicate="true"><SpillToTempDb SpillLevel="1" /><ColumnsWithNoStatistics><ColumnReference Column="x" /></ColumnsWithNoStatistics></Warnings>
              <RunTimeInformation>
                <RunTimeCountersPerThread Thread="1" ActualRows="300" ActualExecutions="1" ActualElapsedms="40" />
                <RunTimeCountersPerThread Thread="2" ActualRows="200" ActualExecutions="1" ActualElapsedms="42" />
              </RunTimeInformation>
              <Sort><RelOp NodeId="1" PhysicalOp="Table Scan" LogicalOp="Table Scan" EstimateRows="500" EstimatedTotalSubtreeCost="1"><TableScan><Object Table="[t]" /></TableScan></RelOp></Sort>
            </RelOp>
          </QueryPlan></StmtSimple>
        </Statements></Batch></BatchSequence></ShowPlanXML>"#;
        let plan = parse(xml).unwrap();
        assert!(plan.analyzed);
        let sort = &plan.root.children[0];
        assert_eq!(sort.actual_rows, Some(250.0));
        assert_eq!(sort.loops, Some(2.0));
        assert_eq!(sort.actual_time_ms, Some(42.0));
        assert!(sort.warnings.contains(&PlanWarning::NoJoinPredicate));
        assert!(sort.warnings.contains(&PlanWarning::MissingStats));
        assert!(sort.warnings.contains(&PlanWarning::DiskSort));
        assert!(sort.warnings.iter().any(|w| matches!(w, PlanWarning::Misestimate { .. })));
        assert_eq!(sort.children[0].relation.as_deref(), Some("t"));
        assert!(parse("<Other/>").is_err());
        assert!(parse("<ShowPlanXML><BatchSequence/></ShowPlanXML>").is_err());
    }
}
