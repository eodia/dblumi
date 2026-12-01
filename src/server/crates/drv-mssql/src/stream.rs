//! `streamMssql`: runs one statement and keeps the page window only.
//!
//! Differences forced by tiberius (documented in the crate root):
//! * no ATTENTION/cancel: when the page is full the caller drops the
//!   connection (pool) or lets tiberius drain the rest at the next request
//!   (dedicated batch session);
//! * no DONE row counts: without a result set, `rowCount` comes from a
//!   follow-up `@@ROWCOUNT` on the same connection.

use std::panic::AssertUnwindSafe;
use std::time::Instant;

use dblumi_driver::{DriverError, DriverResult, ExecutionResult, QueryColumn, Row};
use futures_util::{FutureExt, TryStreamExt};
use serde_json::Value;
use tiberius::error::Error as TdsError;
use tiberius::{ColumnData, ColumnType, Query, QueryItem};

use crate::config::REQUEST_TIMEOUT;
use crate::conn::{request_error, Conn};
use crate::value::{cell, column_names, declaration, refine_declaration, Cell};

/// FOR JSON / FOR XML results arrive as one column split in ~2 KB rows.
pub const JSON_COLUMN_ID: &str = "JSON_F52E2B61-18A1-11d1-B105-00805F49916B";
pub const XML_COLUMN_ID: &str = "XML_F52E2B61-18A1-11d1-B105-00805F49916B";

/// What one statement produced.
#[derive(Clone, Debug, Default)]
pub struct Page {
    /// Column names of the first result set (deduplicated), `None` without one.
    pub names: Option<Vec<String>>,
    pub columns: Vec<QueryColumn>,
    pub rows: Vec<Vec<Cell>>,
    pub row_count: u64,
    pub duration_ms: u64,
    /// False when reading stopped at a full page: the connection still has
    /// unread data (and the statement may still be running server-side).
    pub complete: bool,
}

impl Page {
    /// Rows as objects keyed by the column names (a later duplicate key
    /// overwrites in place, like `Object.defineProperty`).
    pub fn json_rows(&self) -> Vec<Row> {
        let Some(names) = &self.names else { return Vec::new() };
        self.rows
            .iter()
            .map(|cells| {
                let mut row = Row::new();
                for (name, c) in names.iter().zip(cells) {
                    row.insert(name.clone(), c.as_json());
                }
                row
            })
            .collect()
    }

    pub fn into_result(self) -> ExecutionResult {
        let rows = self.json_rows();
        ExecutionResult { columns: self.columns, rows, row_count: self.row_count, duration_ms: self.duration_ms, total: None }
    }
}

/// How the statement is sent.
pub enum Request<'a> {
    /// A plain SQL batch, as SSMS sends it: `#temp` tables, `USE` and `SET`
    /// outlive it (`request.batch`).
    Batch(&'a str),
    /// `sp_executesql` with bound `@P1…` parameters (`request.query`).
    Rpc(Query<'a>),
}

/// `streamMssql(conn, sql, limit, offset)` within the 600 s request timeout.
/// Panics of the TDS decoder (types tiberius cannot decode) become errors; the
/// caller must then discard the connection.
pub async fn stream_mssql(conn: &mut Conn, request: Request<'_>, limit: Option<u32>, offset: u64) -> DriverResult<Page> {
    let work = AssertUnwindSafe(read(conn, request, limit, offset)).catch_unwind();
    match tokio::time::timeout(REQUEST_TIMEOUT, work).await {
        Err(_) => Err(DriverError::new(format!(
            "Timeout: Request failed to complete in {}ms",
            REQUEST_TIMEOUT.as_millis()
        ))
        .with_code("ETIMEOUT")),
        Ok(Err(panic)) => {
            let detail = panic
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            Err(DriverError::new(format!("Type de donnée SQL Server non pris en charge par ce serveur. {detail}").trim_end().to_string())
                .with_code("EREQUEST"))
        }
        Ok(Ok(r)) => r.map_err(|e| request_error(&e)),
    }
}

async fn read(conn: &mut Conn, request: Request<'_>, limit: Option<u32>, offset: u64) -> Result<Page, TdsError> {
    let start = Instant::now();
    let mut page = Page { complete: true, ..Page::default() };
    let mut types: Vec<ColumnType> = Vec::new();
    let mut decls: Vec<&'static str> = Vec::new();
    let mut recordsets = 0usize;
    let mut seen = 0u64;
    // Chunks of a FOR JSON/XML first result set, emitted as one row at its end.
    let mut chunks: Option<String> = None;
    {
        let mut stream = match request {
            Request::Batch(sql) => conn.simple_query(sql).await?,
            Request::Rpc(q) => q.query(conn).await?,
        };
        while let Some(item) = stream.try_next().await? {
            match item {
                QueryItem::Metadata(meta) => {
                    if let Some(joined) = chunks.take() {
                        if push_row(&mut page, &mut seen, vec![Cell::Json(Value::String(joined))], limit, offset) {
                            page.complete = false;
                            break;
                        }
                    }
                    recordsets += 1;
                    if recordsets != 1 {
                        continue;
                    }
                    let cols = meta.columns();
                    page.names = Some(column_names(cols.iter().map(|c| c.name())));
                    types = cols.iter().map(|c| c.column_type()).collect();
                    decls = types.iter().map(|t| declaration(*t)).collect();
                    if cols.len() == 1 && (cols[0].name() == JSON_COLUMN_ID || cols[0].name() == XML_COLUMN_ID) {
                        chunks = Some(String::new());
                    }
                }
                QueryItem::Row(row) => {
                    if recordsets != 1 || page.names.is_none() {
                        continue;
                    }
                    if let Some(buf) = chunks.as_mut() {
                        if let Some(Value::String(s)) = row.into_iter().next().map(|d| cell(d).into_json()) {
                            buf.push_str(&s);
                        }
                        continue;
                    }
                    let mut cells = Vec::with_capacity(types.len());
                    for (i, data) in row.into_iter().enumerate() {
                        if let (Some(ty), Some(slot)) = (types.get(i), decls.get_mut(i)) {
                            if let Some(refined) = refine_declaration(*ty, &data) {
                                *slot = refined;
                            }
                        }
                        cells.push(cell(data));
                    }
                    if push_row(&mut page, &mut seen, cells, limit, offset) {
                        page.complete = false;
                        break;
                    }
                }
            }
        }
    }
    if let Some(joined) = chunks.take() {
        if push_row(&mut page, &mut seen, vec![Cell::Json(Value::String(joined))], limit, offset) {
            page.complete = false;
        }
    }
    if let Some(names) = &page.names {
        page.columns = names.iter().zip(&decls).map(|(n, d)| QueryColumn::new(n.clone(), *d)).collect();
        page.row_count = page.rows.len() as u64;
    } else {
        page.row_count = rows_affected(conn).await;
    }
    page.duration_ms = start.elapsed().as_millis() as u64;
    Ok(page)
}

/// Adds a row past the offset; true when the page is now full.
fn push_row(page: &mut Page, seen: &mut u64, cells: Vec<Cell>, limit: Option<u32>, offset: u64) -> bool {
    let index = *seen;
    *seen += 1;
    if index < offset {
        return false;
    }
    page.rows.push(cells);
    limit.is_some_and(|l| page.rows.len() >= l as usize)
}

/// Rows affected by the batch that just ran (0 under `SET NOCOUNT ON`, like
/// the DONE tokens tedious sums). tiberius' query stream does not expose DONE
/// counts, so this is the count of the LAST statement.
async fn rows_affected(conn: &mut Conn) -> u64 {
    let sql = "SELECT CAST(CASE WHEN @@OPTIONS & 512 = 0 THEN @@ROWCOUNT ELSE 0 END AS bigint)";
    let Ok(stream) = conn.simple_query(sql).await else { return 0 };
    match stream.into_row().await {
        Ok(Some(row)) => match row.into_iter().next() {
            Some(ColumnData::I64(Some(n))) => u64::try_from(n).unwrap_or(0),
            _ => 0,
        },
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn page_window() {
        let mut page = Page::default();
        let mut seen = 0;
        let mk = |n: i32| vec![Cell::Json(json!(n))];
        assert!(!push_row(&mut page, &mut seen, mk(1), Some(2), 1));
        assert!(!push_row(&mut page, &mut seen, mk(2), Some(2), 1));
        assert!(push_row(&mut page, &mut seen, mk(3), Some(2), 1));
        assert_eq!(page.rows, vec![mk(2), mk(3)]);
        // limit 0 still keeps the first row, like Node (push, then compare).
        let mut p0 = Page::default();
        let mut s0 = 0;
        assert!(push_row(&mut p0, &mut s0, mk(1), Some(0), 0));
        assert_eq!(p0.rows.len(), 1);
    }

    #[test]
    fn duplicate_names_overwrite_in_place() {
        let page = Page {
            names: Some(vec!["a".into(), "a_1".into(), "a_1".into()]),
            rows: vec![vec![Cell::Json(json!(1)), Cell::Json(json!(2)), Cell::Date("x".into())]],
            ..Page::default()
        };
        assert_eq!(Value::Object(page.json_rows().remove(0)), json!({"a": 1, "a_1": "x"}));
    }
}
