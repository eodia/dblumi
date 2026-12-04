//! Data comparison of tables found on both sides: rows are matched by primary
//! key (read in chunks ordered by it, up to a row cap), then the sync
//! statements (DELETE / INSERT / UPDATE on the target, batched, in foreign key
//! order between the compared tables) are generated from the differences.

use std::collections::HashMap;

use dblumi_engine::dblumi_driver::{
    dump::escape_value, quote_ident, value::buffer_bytes, value::js_number_string, DbDriver, DriverPool, DriverResult, Row, Session,
};
use serde::Serialize;
use serde_json::{Map, Value};

use crate::model::{Migration, Risk, ScriptBuilder, Snapshot};

pub const DEFAULT_MAX_ROWS: usize = 100_000;
pub const MAX_ROWS_LIMIT: usize = 1_000_000;
pub const DEFAULT_SAMPLE_SIZE: usize = 20;
pub const DEFAULT_CHUNK_SIZE: usize = 5_000;
/// Statements kept per table for the sync script.
pub const MAX_SCRIPT_STATEMENTS: usize = 50_000;
/// Rows per multi-row INSERT / DELETE statement.
pub const BATCH_ROWS: usize = 500;

#[derive(Clone, Copy, Debug)]
pub struct DataOptions {
    pub max_rows: usize,
    pub sample_size: usize,
    pub chunk_size: usize,
}

impl Default for DataOptions {
    fn default() -> Self {
        Self { max_rows: DEFAULT_MAX_ROWS, sample_size: DEFAULT_SAMPLE_SIZE, chunk_size: DEFAULT_CHUNK_SIZE }
    }
}

/// What is compared for one table: its key and the columns both sides have.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TablePlan {
    pub name: String,
    pub key: Vec<String>,
    /// Columns present on both sides, key first.
    pub columns: Vec<String>,
    pub source_only_columns: Vec<String>,
    pub target_only_columns: Vec<String>,
}

/// The plan of `name`, or why it cannot be compared.
pub fn plan_table(source: &Snapshot, target: &Snapshot, name: &str) -> Result<TablePlan, String> {
    let Some(s) = source.table(name) else { return Err("Table absente de la source.".into()) };
    let Some(t) = target.table(name) else { return Err("Table absente de la cible.".into()) };
    let Some(pk) = s.primary_key.as_ref().filter(|p| !p.columns.is_empty()) else {
        return Err("Pas de clé primaire dans la source : comparaison impossible.".into());
    };
    let same_key = t.primary_key.as_ref().is_some_and(|tp| tp.columns == pk.columns);
    if !same_key {
        return Err("La clé primaire diffère entre la source et la cible.".into());
    }
    let mut columns = pk.columns.clone();
    // Computed columns are neither compared nor written.
    for c in s.columns.iter().filter(|c| c.generated.is_none()) {
        if t.column(&c.name).is_some_and(|tc| tc.generated.is_none()) && !columns.contains(&c.name) {
            columns.push(c.name.clone());
        }
    }
    let source_only_columns = s.columns.iter().filter(|c| t.column(&c.name).is_none()).map(|c| c.name.clone()).collect();
    let target_only_columns = t.columns.iter().filter(|c| s.column(&c.name).is_none()).map(|c| c.name.clone()).collect();
    Ok(TablePlan { name: name.into(), key: pk.columns.clone(), columns, source_only_columns, target_only_columns })
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnCount {
    pub name: String,
    pub count: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SampleColumn {
    pub name: String,
    pub source: Value,
    pub target: Value,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sample {
    /// `onlyInSource`, `onlyInTarget` or `different`.
    pub kind: &'static str,
    pub key: Map<String, Value>,
    /// The differing columns (`different`), every compared column otherwise.
    pub columns: Vec<SampleColumn>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TableData {
    pub name: String,
    /// `compared` or `error`.
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub key: Vec<String>,
    pub columns: Vec<String>,
    pub source_only_columns: Vec<String>,
    pub target_only_columns: Vec<String>,
    pub source_rows: u64,
    pub target_rows: u64,
    pub identical: u64,
    pub only_in_source: u64,
    pub only_in_target: u64,
    pub different: u64,
    pub column_differences: Vec<ColumnCount>,
    pub samples: Vec<Sample>,
    /// A side had more rows than the cap: only its first rows were compared.
    pub truncated: bool,
}

impl TableData {
    pub fn error(name: &str, message: impl Into<String>) -> Self {
        Self { name: name.into(), status: "error", error: Some(message.into()), ..Default::default() }
    }
}

/// Key values, then the `(column, source value)` pairs to set.
pub type Update = (Vec<Value>, Vec<(String, Value)>);

/// The row changes the sync script applies to the target.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Changes {
    pub deletes: Vec<Vec<Value>>,
    pub inserts: Vec<Vec<Value>>,
    pub updates: Vec<Update>,
    /// Statements left out past [`MAX_SCRIPT_STATEMENTS`].
    pub omitted: u64,
}

impl Changes {
    fn room(&mut self) -> bool {
        let used = self.deletes.len() + self.inserts.len() + self.updates.len();
        if used >= MAX_SCRIPT_STATEMENTS {
            self.omitted += 1;
            false
        } else {
            true
        }
    }
}

/// Equality of two values read by the same driver (numbers by value).
pub fn same_value(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => match (x.as_f64(), y.as_f64()) {
            (Some(x), Some(y)) => x == y,
            _ => x == y,
        },
        _ => a == b,
    }
}

fn normalize(v: &Value) -> Value {
    match v {
        Value::Number(n) => match n.as_f64() {
            Some(f) => Value::String(js_number_string(f)),
            None => v.clone(),
        },
        _ => v.clone(),
    }
}

/// The lookup key of a row from its key values.
pub fn key_string(values: &[Value]) -> String {
    serde_json::to_string(&values.iter().map(normalize).collect::<Vec<_>>()).unwrap_or_default()
}

/// A column of a row (exact name first, then case-insensitively: Oracle and
/// some drivers fold the case of the labels).
fn cell<'a>(row: &'a Row, name: &str) -> &'a Value {
    static NULL: Value = Value::Null;
    row.get(name).or_else(|| row.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v)).unwrap_or(&NULL)
}

fn values_of(row: &Row, columns: &[String]) -> Vec<Value> {
    columns.iter().map(|c| cell(row, c).clone()).collect()
}

/// The table as written in a query on `schema`.
pub fn table_sql(driver: DbDriver, schema: &str, table: &str) -> String {
    let q = |s: &str| quote_ident(driver, s);
    match driver {
        DbDriver::Sqlite => q(table),
        _ if schema.is_empty() => q(table),
        _ => format!("{}.{}", q(schema), q(table)),
    }
}

/// One chunk of rows ordered by the key.
pub fn page_sql(driver: DbDriver, table: &str, columns: &[String], key: &[String], offset: usize, limit: usize) -> String {
    let q = |s: &String| quote_ident(driver, s);
    let cols = columns.iter().map(q).collect::<Vec<_>>().join(", ");
    let order = key.iter().map(q).collect::<Vec<_>>().join(", ");
    match driver {
        DbDriver::Mssql | DbDriver::Oracle => {
            format!("SELECT {cols} FROM {table} ORDER BY {order} OFFSET {offset} ROWS FETCH NEXT {limit} ROWS ONLY")
        }
        _ => format!("SELECT {cols} FROM {table} ORDER BY {order} LIMIT {limit} OFFSET {offset}"),
    }
}

/// Reads up to `max_rows` rows (one more tells the table is larger), calling
/// `each` per chunk. Returns `(rows read, truncated)`.
async fn scan(
    session: &mut dyn Session,
    driver: DbDriver,
    table: &str,
    plan: &TablePlan,
    options: &DataOptions,
    mut each: impl FnMut(Vec<Row>),
) -> DriverResult<(u64, bool)> {
    let chunk = options.chunk_size.max(1);
    let mut read = 0usize;
    loop {
        let wanted = chunk.min(options.max_rows + 1 - read);
        let sql = page_sql(driver, table, &plan.columns, &plan.key, read, wanted);
        let mut rows = session.query(&sql, &[]).await?.rows;
        let got = rows.len();
        if read + got > options.max_rows {
            rows.truncate(options.max_rows - read);
            let kept = rows.len();
            each(rows);
            return Ok(((read + kept) as u64, true));
        }
        read += got;
        each(rows);
        if got < wanted || read > options.max_rows {
            return Ok((read as u64, false));
        }
    }
}

/// Accumulates the comparison of target rows against the source ones.
pub struct Comparer<'a> {
    plan: &'a TablePlan,
    sample_size: usize,
    source: HashMap<String, Row>,
    pub data: TableData,
    pub changes: Changes,
    column_counts: Vec<u64>,
}

impl<'a> Comparer<'a> {
    pub fn new(plan: &'a TablePlan, sample_size: usize) -> Self {
        Self {
            plan,
            sample_size,
            source: HashMap::new(),
            data: TableData {
                name: plan.name.clone(),
                status: "compared",
                key: plan.key.clone(),
                columns: plan.columns.clone(),
                source_only_columns: plan.source_only_columns.clone(),
                target_only_columns: plan.target_only_columns.clone(),
                ..Default::default()
            },
            changes: Changes::default(),
            column_counts: vec![0; plan.columns.len()],
        }
    }

    fn key_map(&self, row: &Row) -> Map<String, Value> {
        self.plan.key.iter().map(|k| (k.clone(), cell(row, k).clone())).collect()
    }

    fn sample(&mut self, sample: Sample) {
        if self.data.samples.len() < self.sample_size {
            self.data.samples.push(sample);
        }
    }

    pub fn add_source(&mut self, rows: Vec<Row>) {
        for row in rows {
            let key = key_string(&values_of(&row, &self.plan.key));
            self.source.insert(key, row);
        }
    }

    pub fn add_target(&mut self, rows: Vec<Row>) {
        for row in rows {
            let key_values = values_of(&row, &self.plan.key);
            let key = key_string(&key_values);
            match self.source.remove(&key) {
                None => {
                    self.data.only_in_target += 1;
                    let columns = self
                        .plan
                        .columns
                        .iter()
                        .map(|c| SampleColumn { name: c.clone(), source: Value::Null, target: cell(&row, c).clone() })
                        .collect();
                    let key_map = self.key_map(&row);
                    self.sample(Sample { kind: "onlyInTarget", key: key_map, columns });
                    if self.changes.room() {
                        self.changes.deletes.push(key_values);
                    }
                }
                Some(src) => {
                    let mut diffs = Vec::new();
                    for (i, c) in self.plan.columns.iter().enumerate() {
                        let (a, b) = (cell(&src, c), cell(&row, c));
                        if !same_value(a, b) {
                            self.column_counts[i] += 1;
                            diffs.push(SampleColumn { name: c.clone(), source: a.clone(), target: b.clone() });
                        }
                    }
                    if diffs.is_empty() {
                        self.data.identical += 1;
                        continue;
                    }
                    self.data.different += 1;
                    if self.changes.room() {
                        let set = diffs.iter().map(|d| (d.name.clone(), d.source.clone())).collect();
                        self.changes.updates.push((key_values, set));
                    }
                    let key_map = self.key_map(&row);
                    self.sample(Sample { kind: "different", key: key_map, columns: diffs });
                }
            }
        }
    }

    /// The rows left in the source are the ones the target lacks.
    pub fn finish(mut self) -> (TableData, Changes) {
        let mut left: Vec<Row> = std::mem::take(&mut self.source).into_values().collect();
        left.sort_by_cached_key(|r| key_string(&values_of(r, &self.plan.key)));
        for row in left {
            self.data.only_in_source += 1;
            let columns = self
                .plan
                .columns
                .iter()
                .map(|c| SampleColumn { name: c.clone(), source: cell(&row, c).clone(), target: Value::Null })
                .collect();
            let key_map = self.key_map(&row);
            self.sample(Sample { kind: "onlyInSource", key: key_map, columns });
            if self.changes.room() {
                self.changes.inserts.push(values_of(&row, &self.plan.columns));
            }
        }
        self.data.column_differences = self
            .plan
            .columns
            .iter()
            .zip(&self.column_counts)
            .filter(|(_, n)| **n > 0)
            .map(|(c, n)| ColumnCount { name: c.clone(), count: *n })
            .collect();
        (self.data, self.changes)
    }
}

/// Compares one table: the source rows are read first (their session closed:
/// both sides may share a single-connection pool), then the target's.
#[allow(clippy::too_many_arguments)]
pub async fn compare_table(
    source_pool: &dyn DriverPool,
    target_pool: &dyn DriverPool,
    driver: DbDriver,
    source_schema: &str,
    target_schema: &str,
    plan: &TablePlan,
    options: &DataOptions,
) -> DriverResult<(TableData, Changes)> {
    let mut comparer = Comparer::new(plan, options.sample_size);

    let mut session = source_pool.session().await?;
    let table = table_sql(driver, source_schema, &plan.name);
    let read = scan(session.as_mut(), driver, &table, plan, options, |rows| comparer.add_source(rows)).await;
    session.close(read.is_err()).await;
    let (source_rows, source_truncated) = read?;

    let mut session = target_pool.session().await?;
    let table = table_sql(driver, target_schema, &plan.name);
    let read = scan(session.as_mut(), driver, &table, plan, options, |rows| comparer.add_target(rows)).await;
    session.close(read.is_err()).await;
    let (target_rows, target_truncated) = read?;

    let (mut data, mut changes) = comparer.finish();
    data.source_rows = source_rows;
    data.target_rows = target_rows;
    data.truncated = source_truncated || target_truncated;
    if data.truncated {
        // The rows past the cap were not read: a key "missing" on one side
        // may well be there. Only the updates are safe.
        changes.deletes.clear();
        changes.inserts.clear();
    }
    Ok((data, changes))
}

/// A SQL literal for the sync script.
pub fn literal(v: &Value, driver: DbDriver) -> String {
    if let Some(bytes) = buffer_bytes(v) {
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        return match driver {
            DbDriver::Postgresql => format!("'\\x{hex}'::bytea"),
            DbDriver::Mssql => format!("0x{hex}"),
            DbDriver::Oracle => format!("HEXTORAW('{hex}')"),
            _ => format!("X'{hex}'"),
        };
    }
    match v {
        Value::Bool(b) if matches!(driver, DbDriver::Mssql | DbDriver::Oracle | DbDriver::Sqlite) => {
            if *b { "1" } else { "0" }.into()
        }
        Value::String(_) if driver == DbDriver::Mssql => format!("N{}", escape_value(v, driver)),
        _ => escape_value(v, driver),
    }
}

fn condition(driver: DbDriver, key: &[String], values: &[Value]) -> String {
    key.iter()
        .zip(values)
        .map(|(k, v)| match v {
            Value::Null => format!("{} IS NULL", quote_ident(driver, k)),
            _ => format!("{} = {}", quote_ident(driver, k), literal(v, driver)),
        })
        .collect::<Vec<_>>()
        .join(" AND ")
}

fn table_ref(driver: DbDriver, schema: &str, name: &str) -> String {
    match driver {
        DbDriver::Postgresql | DbDriver::Mssql | DbDriver::Oracle => table_sql(driver, schema, name),
        _ => quote_ident(driver, name),
    }
}

/// `WHERE` of a batch of deleted keys: `k IN (…)` for a single-column key.
fn delete_condition(driver: DbDriver, key: &[String], rows: &[Vec<Value>]) -> String {
    if rows.len() == 1 {
        return condition(driver, key, &rows[0]);
    }
    if key.len() == 1 && rows.iter().all(|r| !r[0].is_null()) {
        let values = rows.iter().map(|r| literal(&r[0], driver)).collect::<Vec<_>>().join(", ");
        return format!("{} IN ({values})", quote_ident(driver, &key[0]));
    }
    rows.iter().map(|r| format!("({})", condition(driver, key, r))).collect::<Vec<_>>().join(" OR ")
}

/// The statements that make the target rows match the source ones: deletes
/// (referencing tables first), inserts (referenced tables first), updates.
pub fn sync(driver: DbDriver, target: &Snapshot, tables: &[(TableData, Changes)]) -> Migration {
    let q = |s: &str| quote_ident(driver, s);
    let schema = target.schema.as_str();
    let mut b = ScriptBuilder::new();
    let compared: Vec<&(TableData, Changes)> = tables.iter().filter(|(d, _)| d.status == "compared").collect();
    let references = |child: &str, parent: &str| {
        child != parent && target.table(child).is_some_and(|t| t.foreign_keys.iter().any(|f| f.ref_schema.is_none() && f.ref_table == parent))
    };
    let parents_first = crate::script::topo(compared.clone(), |a: &(TableData, Changes), b: &(TableData, Changes)| references(&a.0.name, &b.0.name));
    let mut children_first = crate::script::topo(compared.clone(), |a: &(TableData, Changes), b: &(TableData, Changes)| references(&b.0.name, &a.0.name));
    children_first.retain(|(_, c)| !c.deletes.is_empty());
    let object = |name: &str| format!("{schema}.{name}");

    for (data, changes) in &compared {
        if data.truncated {
            b.note(format!("{}: the row cap was reached, only the rows compared on both sides are updated (no INSERT / DELETE).", data.name));
        }
        if changes.omitted > 0 {
            b.note(format!("{}: {} more rows left out (limit {MAX_SCRIPT_STATEMENTS} per table).", data.name, changes.omitted));
        }
    }

    for (data, changes) in children_first {
        let table = table_ref(driver, schema, &data.name);
        b.section(format!("{}: rows to delete", data.name));
        let cascades: Vec<&str> = target
            .tables
            .iter()
            .filter(|t| t.foreign_keys.iter().any(|f| f.ref_schema.is_none() && f.ref_table == data.name && f.on_delete.as_deref() == Some("CASCADE")))
            .map(|t| t.name.as_str())
            .collect();
        for rows in changes.deletes.chunks(BATCH_ROWS) {
            let mut message = format!("Supprime {} ligne(s) de {} absentes de la source.", rows.len(), data.name);
            if !cascades.is_empty() {
                message.push_str(&format!(" Les lignes liées de {} sont supprimées en cascade.", cascades.join(", ")));
            }
            let sql = format!("DELETE FROM {table} WHERE {}", delete_condition(driver, &data.key, rows));
            b.push("delete", object(&data.name), sql, false, Some(Risk::danger(message)));
        }
    }

    for (data, changes) in &parents_first {
        if changes.inserts.is_empty() {
            continue;
        }
        let table = table_ref(driver, schema, &data.name);
        let tbl = target.table(&data.name);
        let identity: Vec<&crate::model::Column> =
            tbl.map(|t| t.columns.iter().filter(|c| c.auto_increment.is_some() && data.columns.contains(&c.name)).collect()).unwrap_or_default();
        b.section(format!("{}: rows to insert", data.name));
        if driver == DbDriver::Mssql && !identity.is_empty() {
            b.push("set_identity_insert", object(&data.name), format!("SET IDENTITY_INSERT {table} ON"), false, None);
        }
        let always = identity.iter().any(|c| c.auto_increment.as_deref() == Some("always"));
        let overriding = if driver == DbDriver::Postgresql && always { " OVERRIDING SYSTEM VALUE" } else { "" };
        let risk = (driver == DbDriver::Oracle && always).then(|| {
            Risk::warning(format!("{} a une colonne GENERATED ALWAYS AS IDENTITY : l'insertion de valeurs explicites échoue.", data.name))
        });
        let cols = data.columns.iter().map(|c| q(c)).collect::<Vec<_>>().join(", ");
        let batch = if driver == DbDriver::Oracle { 1 } else { BATCH_ROWS };
        for rows in changes.inserts.chunks(batch) {
            let tuples: Vec<String> =
                rows.iter().map(|r| format!("({})", r.iter().map(|v| literal(v, driver)).collect::<Vec<_>>().join(", "))).collect();
            let values = if tuples.len() == 1 { format!(" {}", tuples[0]) } else { format!("\n  {}", tuples.join(",\n  ")) };
            let sql = format!("INSERT INTO {table} ({cols}){overriding} VALUES{values}");
            b.push("insert", object(&data.name), sql, false, risk.clone());
        }
        if driver == DbDriver::Mssql && !identity.is_empty() {
            b.push("set_identity_insert", object(&data.name), format!("SET IDENTITY_INSERT {table} OFF"), false, None);
        }
        for c in &identity {
            let col = q(&c.name);
            let sql = match driver {
                DbDriver::Postgresql => {
                    let name = table.replace('\'', "''");
                    Some(format!(
                        "SELECT setval(pg_get_serial_sequence('{name}', '{}'), COALESCE((SELECT MAX({col}) FROM {table}), 0) + 1, false)",
                        c.name.replace('\'', "''")
                    ))
                }
                DbDriver::Oracle if c.auto_increment.as_deref() != Some("always") => {
                    Some(format!("ALTER TABLE {table} MODIFY ({col} GENERATED BY DEFAULT AS IDENTITY (START WITH LIMIT VALUE))"))
                }
                _ => None,
            };
            if let Some(sql) = sql {
                b.push("reset_sequence", object(&data.name), sql, false, None);
            }
        }
    }

    for (data, changes) in &parents_first {
        if changes.updates.is_empty() {
            continue;
        }
        let table = table_ref(driver, schema, &data.name);
        b.section(format!("{}: rows to update", data.name));
        for (key, set) in &changes.updates {
            let set = set.iter().map(|(c, v)| format!("{} = {}", q(c), literal(v, driver))).collect::<Vec<_>>().join(", ");
            b.push("update", object(&data.name), format!("UPDATE {table} SET {set} WHERE {}", condition(driver, &data.key, key)), false, None);
        }
    }

    let header = vec![
        format!("-- dblumi data comparison ({}): makes the target rows match the source", driver.label()),
        "-- Review it before running it.".to_string(),
    ];
    b.finish(header, "No difference to apply.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Column, PrimaryKey, Table};
    use dblumi_engine::dblumi_driver::value::buffer_json;
    use serde_json::json;

    fn row(v: Value) -> Row {
        v.as_object().unwrap().clone()
    }

    fn table(name: &str, cols: &[&str], pk: Option<&[&str]>) -> Table {
        Table {
            name: name.into(),
            columns: cols.iter().map(|c| Column { name: (*c).into(), data_type: "text".into(), nullable: true, ..Default::default() }).collect(),
            primary_key: pk.map(|p| PrimaryKey { name: None, columns: p.iter().map(|c| (*c).into()).collect() }),
            ..Default::default()
        }
    }

    fn snap(tables: Vec<Table>) -> Snapshot {
        Snapshot { schema: "public".into(), tables, ..Default::default() }
    }

    #[test]
    fn plans_need_the_same_primary_key() {
        let s = snap(vec![table("a", &["id", "x", "only_s"], Some(&["id"])), table("nopk", &["x"], None), table("other", &["id"], Some(&["id"]))]);
        let t = snap(vec![table("a", &["id", "only_t", "x"], Some(&["id"])), table("nopk", &["x"], None), table("other", &["id", "x"], Some(&["x"]))]);
        let p = plan_table(&s, &t, "a").unwrap();
        assert_eq!(p.columns, vec!["id", "x"]);
        assert_eq!(p.source_only_columns, vec!["only_s"]);
        assert_eq!(p.target_only_columns, vec!["only_t"]);
        assert!(plan_table(&s, &t, "nopk").unwrap_err().contains("clé primaire"));
        assert!(plan_table(&s, &t, "other").unwrap_err().contains("diffère"));
        assert!(plan_table(&s, &t, "missing").is_err());
    }

    #[test]
    fn compares_rows_by_key() {
        let plan = TablePlan { name: "t".into(), key: vec!["id".into()], columns: vec!["id".into(), "a".into(), "b".into()], ..Default::default() };
        let mut c = Comparer::new(&plan, 10);
        c.add_source(vec![
            row(json!({"id": 1, "a": "x", "b": 1})),
            row(json!({"id": 2, "a": "y", "b": 2})),
            row(json!({"id": 3, "a": "z", "b": 3})),
        ]);
        c.add_target(vec![
            row(json!({"id": 1.0, "a": "x", "b": 1})),
            row(json!({"id": 2, "a": "Y", "b": 2.5})),
            row(json!({"id": 4, "a": "w", "b": null})),
        ]);
        let (data, changes) = c.finish();
        assert_eq!((data.identical, data.different, data.only_in_source, data.only_in_target), (1, 1, 1, 1));
        assert_eq!(data.column_differences, vec![ColumnCount { name: "a".into(), count: 1 }, ColumnCount { name: "b".into(), count: 1 }]);
        assert_eq!(data.samples.len(), 3);
        assert_eq!(changes.deletes, vec![vec![json!(4)]]);
        assert_eq!(changes.inserts, vec![vec![json!(3), json!("z"), json!(3)]]);
        assert_eq!(changes.updates, vec![(vec![json!(2)], vec![("a".into(), json!("y")), ("b".into(), json!(2))])]);

        let target = Snapshot { schema: "app".into(), ..Default::default() };
        let script = sync(DbDriver::Postgresql, &target, &[(data, changes)]).script;
        assert!(script.contains("DELETE FROM \"app\".\"t\" WHERE \"id\" = 4;"), "{script}");
        assert!(script.contains("UPDATE \"app\".\"t\" SET \"a\" = 'y', \"b\" = 2 WHERE \"id\" = 2;"), "{script}");
        assert!(script.contains("INSERT INTO \"app\".\"t\" (\"id\", \"a\", \"b\") VALUES (3, 'z', 3);"), "{script}");
    }

    #[test]
    fn composite_keys_and_samples_cap() {
        let plan = TablePlan { name: "t".into(), key: vec!["a".into(), "b".into()], columns: vec!["a".into(), "b".into(), "v".into()], ..Default::default() };
        let mut c = Comparer::new(&plan, 2);
        c.add_source((0..5).map(|i| row(json!({"a": i, "b": "k", "v": i}))).collect());
        c.add_target((0..5).map(|i| row(json!({"a": i, "b": "k", "v": i + 1}))).collect());
        let (data, changes) = c.finish();
        assert_eq!(data.different, 5);
        assert_eq!(data.samples.len(), 2);
        assert_eq!(data.samples[0].key, row(json!({"a": 0, "b": "k"})));
        let script = sync(DbDriver::Mysql, &Snapshot { schema: "db".into(), ..Default::default() }, &[(data, changes)]).script;
        assert!(script.contains("UPDATE `t` SET `v` = 0 WHERE `a` = 0 AND `b` = 'k';"), "{script}");
    }

    #[test]
    fn literals_per_dialect() {
        let bytes = buffer_json(&[0xde, 0xad]);
        assert_eq!(literal(&bytes, DbDriver::Postgresql), "'\\xdead'::bytea");
        assert_eq!(literal(&bytes, DbDriver::Mysql), "X'dead'");
        assert_eq!(literal(&bytes, DbDriver::Sqlite), "X'dead'");
        assert_eq!(literal(&bytes, DbDriver::Mssql), "0xdead");
        assert_eq!(literal(&bytes, DbDriver::Oracle), "HEXTORAW('dead')");
        assert_eq!(literal(&json!(true), DbDriver::Postgresql), "TRUE");
        assert_eq!(literal(&json!(true), DbDriver::Mssql), "1");
        assert_eq!(literal(&json!(false), DbDriver::Oracle), "0");
        assert_eq!(literal(&json!("l'été"), DbDriver::Mssql), "N'l''été'");
        assert_eq!(literal(&json!("a\\b"), DbDriver::Mysql), "'a\\\\b'");
        assert_eq!(literal(&json!(null), DbDriver::Sqlite), "NULL");
        assert_eq!(literal(&json!({"k": 1}), DbDriver::Postgresql), "'{\"k\":1}'");
    }

    #[test]
    fn pagination_per_dialect() {
        let cols = vec!["id".to_string(), "v".to_string()];
        let key = vec!["id".to_string()];
        assert_eq!(page_sql(DbDriver::Postgresql, "\"s\".\"t\"", &cols, &key, 10, 5), "SELECT \"id\", \"v\" FROM \"s\".\"t\" ORDER BY \"id\" LIMIT 5 OFFSET 10");
        assert_eq!(page_sql(DbDriver::Mssql, "[s].[t]", &cols, &key, 0, 5), "SELECT [id], [v] FROM [s].[t] ORDER BY [id] OFFSET 0 ROWS FETCH NEXT 5 ROWS ONLY");
        assert_eq!(table_sql(DbDriver::Sqlite, "main", "t"), "\"t\"");
        assert_eq!(table_sql(DbDriver::Mysql, "db", "t"), "`db`.`t`");
    }

    #[test]
    fn null_keys_and_empty_script() {
        assert_eq!(condition(DbDriver::Postgresql, &["a".into()], &[Value::Null]), "\"a\" IS NULL");
        let data = TableData { name: "t".into(), status: "compared", ..Default::default() };
        let script = sync(DbDriver::Postgresql, &snap(vec![]), &[(data, Changes::default())]).script;
        assert!(script.contains("-- No difference to apply."));
        let script = sync(DbDriver::Postgresql, &snap(vec![]), &[(TableData::error("x", "boom"), Changes::default())]).script;
        assert!(script.contains("-- No difference to apply."));
    }

    fn compared(name: &str, key: &[&str], columns: &[&str], changes: Changes) -> (TableData, Changes) {
        let data = TableData {
            name: name.into(),
            status: "compared",
            key: key.iter().map(|k| (*k).into()).collect(),
            columns: columns.iter().map(|k| (*k).into()).collect(),
            ..Default::default()
        };
        (data, changes)
    }

    #[test]
    fn sync_orders_by_foreign_keys_and_batches() {
        let mut orders = table("orders", &["id", "user_id"], Some(&["id"]));
        orders.foreign_keys = vec![crate::model::ForeignKey {
            name: "fk".into(),
            columns: vec!["user_id".into()],
            ref_table: "users".into(),
            ref_columns: vec!["id".into()],
            on_delete: Some("CASCADE".into()),
            ..Default::default()
        }];
        let mut users = table("users", &["id", "name"], Some(&["id"]));
        users.columns[0].auto_increment = Some("serial".into());
        let target = snap(vec![orders, users]);
        let inserts: Vec<Vec<Value>> = (0..501).map(|i| vec![json!(i), json!(format!("u{i}"))]).collect();
        let tables = vec![
            compared("users", &["id"], &["id", "name"], Changes { deletes: vec![vec![json!(7)], vec![json!(8)]], inserts, ..Default::default() }),
            compared(
                "orders",
                &["id"],
                &["id", "user_id"],
                Changes {
                    deletes: vec![vec![json!(1)]],
                    inserts: vec![vec![json!(2), json!(1)]],
                    updates: vec![(vec![json!(3)], vec![("user_id".into(), json!(2))])],
                    ..Default::default()
                },
            ),
        ];
        let m = sync(DbDriver::Postgresql, &target, &tables);
        let kinds: Vec<(&str, &str)> = m.statements.iter().map(|s| (s.kind, s.object.as_str())).collect();
        assert_eq!(
            kinds,
            [
                ("delete", "public.orders"),
                ("delete", "public.users"),
                ("insert", "public.users"),
                ("insert", "public.users"),
                ("reset_sequence", "public.users"),
                ("insert", "public.orders"),
                ("update", "public.orders"),
            ]
        );
        assert_eq!(m.statements[1].sql, "DELETE FROM \"public\".\"users\" WHERE \"id\" IN (7, 8)");
        let risk = m.statements[1].risk.as_ref().unwrap();
        assert_eq!(risk.level, crate::model::RiskLevel::Danger);
        assert!(risk.message.contains("orders"), "{}", risk.message);
        assert!(m.statements[2].sql.starts_with("INSERT INTO \"public\".\"users\" (\"id\", \"name\") VALUES\n  (0, 'u0'),\n  (1, 'u1'),"));
        assert_eq!(m.statements[2].sql.matches("\n  (").count(), 500);
        assert_eq!(m.statements[3].sql, "INSERT INTO \"public\".\"users\" (\"id\", \"name\") VALUES (500, 'u500')");
        assert_eq!(
            m.statements[4].sql,
            "SELECT setval(pg_get_serial_sequence('\"public\".\"users\"', 'id'), COALESCE((SELECT MAX(\"id\") FROM \"public\".\"users\"), 0) + 1, false)"
        );
        assert!(m.script.contains("-- [DANGER] Supprime 2 ligne(s) de users"), "{}", m.script);
    }

    #[test]
    fn sync_identity_per_dialect() {
        let mut t = table("t", &["id", "v"], Some(&["id"]));
        t.columns[0].auto_increment = Some("identity".into());
        let changes = || Changes { inserts: vec![vec![json!(1), json!("a")], vec![json!(2), json!("b")]], deletes: vec![vec![json!(5)]], ..Default::default() };
        let mut target = snap(vec![t.clone()]);
        target.schema = "dbo".into();
        let m = sync(DbDriver::Mssql, &target, &[compared("t", &["id"], &["id", "v"], changes())]);
        let sql: Vec<&str> = m.statements.iter().map(|s| s.sql.as_str()).collect();
        assert_eq!(
            sql,
            [
                "DELETE FROM [dbo].[t] WHERE [id] = 5",
                "SET IDENTITY_INSERT [dbo].[t] ON",
                "INSERT INTO [dbo].[t] ([id], [v]) VALUES\n  (1, N'a'),\n  (2, N'b')",
                "SET IDENTITY_INSERT [dbo].[t] OFF",
            ]
        );
        target.schema = "APP".into();
        target.tables[0].columns[0].auto_increment = Some("always".into());
        let m = sync(DbDriver::Oracle, &target, &[compared("t", &["id"], &["id", "v"], changes())]);
        let inserts: Vec<_> = m.statements.iter().filter(|s| s.kind == "insert").collect();
        assert_eq!(inserts.len(), 2);
        assert_eq!(inserts[0].risk.as_ref().map(|r| r.level), Some(crate::model::RiskLevel::Warning));
        target.schema = "public".into();
        let m = sync(DbDriver::Postgresql, &target, &[compared("t", &["id"], &["id", "v"], changes())]);
        assert!(m.statements.iter().any(|s| s.sql.contains("(\"id\", \"v\") OVERRIDING SYSTEM VALUE VALUES")), "{}", m.script);
        let composite = delete_condition(DbDriver::Mysql, &["a".into(), "b".into()], &[vec![json!(1), json!("x")], vec![json!(2), json!("y")]]);
        assert_eq!(composite, "(`a` = 1 AND `b` = 'x') OR (`a` = 2 AND `b` = 'y')");
    }

    #[test]
    fn generated_columns_are_not_compared() {
        let mut s = table("a", &["id", "x", "g"], Some(&["id"]));
        s.columns[2].generated = Some(crate::model::Generated { expression: "x || 'a'".into(), stored: true });
        let t = s.clone();
        assert_eq!(plan_table(&snap(vec![s]), &snap(vec![t]), "a").unwrap().columns, vec!["id", "x"]);
    }
}
