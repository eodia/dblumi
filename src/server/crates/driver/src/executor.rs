//! Driver-agnostic part of `lib/query-executor.ts`: session-safety rules, grid
//! sort / count wrappers and pagination rewrites. Drivers call these; the
//! engine calls [`apply_sort`] before handing SQL to a driver.

use std::sync::LazyLock;

use regex::{Captures, Regex};

use crate::scan::{main_keyword, mask_sql, safe_end, scan_options_for, split_statements, top_level, ScanOptions};
use crate::types::{quote_ident, DbDriver, SortDirection, SortKey};
use crate::value::js_number_string;

/// Page size the grid sends for "All": no LIMIT is injected unless the user wrote one.
pub const ALL_ROWS_SENTINEL: u32 = 10_000;

/// Page size → row cap; the "All" sentinel means no cap.
pub fn cap(limit: u32) -> Option<u32> {
    (limit < ALL_ROWS_SENTINEL).then_some(limit)
}

fn opts(driver: DbDriver) -> ScanOptions {
    scan_options_for(Some(driver))
}

fn re(p: &str) -> Regex {
    Regex::new(p).unwrap()
}

/// Statements after which a pooled connection can safely be reused.
const STATELESS_KEYWORDS: [&str; 13] =
    ["SELECT", "INSERT", "UPDATE", "DELETE", "MERGE", "VALUES", "TABLE", "EXPLAIN", "SHOW", "DESCRIBE", "DESC", "LIST", "LS"];

static MSSQL_SESSION_STATE: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\b(?:USE|SET|BEGIN|SAVE|COMMIT|ROLLBACK)\b|#"));

/// `leavesSessionClean`: every statement of `sql` is stateless (`SELECT 1; SET x = 1`
/// is not). When false, the pooled connection that ran `sql` must be destroyed
/// (or the statement run on a dedicated session) instead of being reused.
pub fn leaves_session_clean(sql: &str, driver: DbDriver) -> bool {
    let o = opts(driver);
    let statements = split_statements(sql, o);
    let stateless = !statements.is_empty()
        && statements
            .iter()
            .all(|st| main_keyword(&st.masked).is_some_and(|k| STATELESS_KEYWORDS.contains(&k.as_str())));
    stateless && (driver != DbDriver::Mssql || !MSSQL_SESSION_STATE.is_match(&top_level(&mask_sql(sql, o))))
}

/// The single SELECT of `sql` without its trailing `;`/comments, or None.
fn single_query_body(driver: DbDriver, sql: &str) -> Option<String> {
    let o = opts(driver);
    if split_statements(sql, o).len() != 1 {
        return None;
    }
    let masked = mask_sql(sql, o);
    if main_keyword(&masked).as_deref() != Some("SELECT") {
        return None;
    }
    Some(sql[..safe_end(sql, &masked)].to_string())
}

/// Wraps a query so that the grid sort takes precedence without destroying the
/// user's own ORDER BY. Statements that are not a single query are returned as is.
pub fn apply_sort(driver: DbDriver, sql: &str, sort: &[SortKey]) -> String {
    let Some(body) = single_query_body(driver, sql) else { return sql.to_string() };
    if sort.is_empty() {
        return sql.to_string();
    }
    let order = sort
        .iter()
        .map(|s| {
            let dir = if s.direction == SortDirection::Desc { "DESC" } else { "ASC" };
            format!("{} {dir}", quote_ident(driver, &s.column))
        })
        .collect::<Vec<_>>()
        .join(", ");
    if driver == DbDriver::Mssql {
        return mssql_sort(&body, &order).unwrap_or_else(|| sql.to_string());
    }
    let alias = if driver == DbDriver::Oracle { "dblumi_s" } else { "AS _s" };
    format!("SELECT * FROM (\n{body}\n) {alias} ORDER BY {order}")
}

struct MssqlShape {
    top: String,
    unwrappable: bool,
    cte: bool,
    windowed: bool,
}

static MSSQL_UNWRAPPABLE: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\bFOR\s+(?:XML|JSON|BROWSE)\b|\bOPTION\s*\(|\bINTO\b"));
static MSSQL_CTE: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^\s*WITH\b"));
static MSSQL_WINDOWED: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\bTOP\b|\bOFFSET\b"));
static ORDER_BY: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\bORDER\s+BY\b"));

fn mssql_shape(body: &str) -> MssqlShape {
    let top = top_level(&mask_sql(body, opts(DbDriver::Mssql)));
    MssqlShape {
        unwrappable: MSSQL_UNWRAPPABLE.is_match(&top),
        cte: MSSQL_CTE.is_match(&top),
        windowed: MSSQL_WINDOWED.is_match(&top),
        top,
    }
}

fn mssql_sort(body: &str, order: &str) -> Option<String> {
    let shape = mssql_shape(body);
    if shape.unwrappable {
        return None;
    }
    if shape.windowed {
        return (!shape.cte).then(|| format!("SELECT * FROM (\n{body}\n) AS _s ORDER BY {order}"));
    }
    if let Some(m) = ORDER_BY.find_iter(&shape.top).last() {
        return Some(format!("{}ORDER BY {order}", &body[..m.start()]));
    }
    Some(format!("{body}\nORDER BY {order}"))
}

/// `SELECT COUNT(*)` over a query, for the grid's page count — None when not a query.
/// The count column is `total` on every dialect.
pub fn build_count_sql(driver: DbDriver, sql: &str) -> Option<String> {
    let body = single_query_body(driver, sql)?;
    if driver == DbDriver::Mssql {
        let shape = mssql_shape(&body);
        if shape.unwrappable || shape.cte {
            return None;
        }
        let order_by = if shape.windowed { None } else { ORDER_BY.find_iter(&shape.top).last() };
        let inner = order_by.map(|m| &body[..m.start()]).unwrap_or(&body);
        return Some(format!("SELECT COUNT_BIG(*) AS total FROM (\n{inner}\n) AS _cnt"));
    }
    Some(if driver == DbDriver::Oracle {
        format!("SELECT COUNT(*) AS \"total\" FROM (\n{body}\n) dblumi_cnt")
    } else {
        format!("SELECT COUNT(*) AS total FROM (\n{body}\n) AS _cnt")
    })
}

/// Page window over a query that may carry its own LIMIT/OFFSET: the grid pages
/// INSIDE the user's window instead of replacing it. Returns `(limit, offset)`;
/// a `None` limit means "no cap".
pub fn page_window(user_limit: Option<f64>, user_offset: Option<f64>, limit: f64, offset: f64) -> (Option<f64>, f64) {
    let eff_offset = user_offset.unwrap_or(0.0) + offset;
    if let Some(user_limit) = user_limit {
        return (Some(0f64.max(limit.min(user_limit - offset))), eff_offset);
    }
    (if limit >= f64::from(ALL_ROWS_SENTINEL) { None } else { Some(limit) }, eff_offset)
}

struct Tail {
    user_limit: Option<f64>,
    user_offset: Option<f64>,
    body: String,
}

static COMMA_LIMIT: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\s+LIMIT\s+([0-9]+)\s*,\s*([0-9]+)\s*$"));
static LIMIT_OFFSET: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\s+LIMIT\s+([0-9]+)\s+OFFSET\s+([0-9]+)\s*$"));
static LIMIT_ONLY: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\s+LIMIT\s+([0-9]+)\s*$"));
static FETCH_FIRST: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)\s+FETCH\s+(?:FIRST|NEXT)\s+(?:([0-9]+)\s+)?ROWS?\s+ONLY\s*$"));
static OFFSET_ONLY: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\s+OFFSET\s+([0-9]+)(?:\s+ROWS?)?\s*$"));
static REST_LIMIT: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\bLIMIT\s+(?:[0-9]|\$[0-9]|:[A-Za-z0-9_]|\?|\(|ALL\b)"));
static REST_OFFSET: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\bOFFSET\s+(?:[0-9]|\$[0-9]|:[A-Za-z0-9_]|\?|\()"));
static REST_FETCH: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\bFETCH\s+(?:FIRST|NEXT)\b"));

fn num(c: &Captures, i: usize) -> f64 {
    c[i].parse::<f64>().unwrap_or(f64::NAN)
}

/// Strips the trailing LIMIT/OFFSET/FETCH clause of a statement (matched on the
/// masked text, anchored at the end). None when the tail uses a form that
/// cannot be rewritten safely: the statement then runs as written.
fn strip_limit_tail(sql: &str, driver: DbDriver) -> Option<Tail> {
    let masked = mask_sql(sql, opts(driver));
    let end = safe_end(sql, &masked);
    let mut body = sql[..end].to_string();
    let mut m_body = masked[..end].to_string();
    let mut user_limit = None;
    let mut user_offset = None;
    let cut = |body: &mut String, m_body: &mut String, at: usize| {
        let b = body[..at].trim_end().len();
        body.truncate(b);
        let mb = m_body[..at].trim_end().len();
        m_body.truncate(mb);
    };

    let comma_form = matches!(driver, DbDriver::Mysql | DbDriver::Sqlite);
    let standard_form = matches!(driver, DbDriver::Postgresql | DbDriver::Oracle | DbDriver::Trino);

    if let Some(c) = comma_form.then(|| COMMA_LIMIT.captures(&m_body)).flatten() {
        user_offset = Some(num(&c, 1));
        user_limit = Some(num(&c, 2));
        let at = c.get(0).unwrap().start();
        cut(&mut body, &mut m_body, at);
    } else if let Some(c) =
        (!matches!(driver, DbDriver::Oracle | DbDriver::Trino)).then(|| LIMIT_OFFSET.captures(&m_body)).flatten()
    {
        user_limit = Some(num(&c, 1));
        user_offset = Some(num(&c, 2));
        let at = c.get(0).unwrap().start();
        cut(&mut body, &mut m_body, at);
    } else {
        if let Some(c) = (driver != DbDriver::Oracle).then(|| LIMIT_ONLY.captures(&m_body)).flatten() {
            user_limit = Some(num(&c, 1));
            let at = c.get(0).unwrap().start();
            cut(&mut body, &mut m_body, at);
        } else if let Some(c) = standard_form.then(|| FETCH_FIRST.captures(&m_body)).flatten() {
            // `FETCH FIRST ROW ONLY` means one row.
            user_limit = Some(if c.get(1).is_some() { num(&c, 1) } else { 1.0 });
            let at = c.get(0).unwrap().start();
            cut(&mut body, &mut m_body, at);
        }
        if let Some(c) = standard_form.then(|| OFFSET_ONLY.captures(&m_body)).flatten() {
            user_offset = Some(num(&c, 1));
            let at = c.get(0).unwrap().start();
            cut(&mut body, &mut m_body, at);
        }
    }

    let rest = top_level(&m_body);
    if REST_LIMIT.is_match(&rest) || REST_OFFSET.is_match(&rest) || REST_FETCH.is_match(&rest) {
        return None;
    }
    Some(Tail { user_limit, user_offset, body })
}

/// `isQuery`: the main keyword is SELECT.
pub fn is_query(sql: &str, driver: DbDriver) -> bool {
    main_keyword(&mask_sql(sql, opts(driver))).as_deref() == Some("SELECT")
}

/// Trailing `;` and comments removed — drivers reject some of them, e.g. Trino.
pub fn without_trailing_noise(sql: &str, driver: DbDriver) -> String {
    sql[..safe_end(sql, &mask_sql(sql, opts(driver)))].trim().to_string()
}

fn n(v: f64) -> String {
    js_number_string(v)
}

/// PostgreSQL / MySQL / SQLite pagination: `LIMIT n [OFFSET m]` appended to
/// queries; any other statement is returned without its trailing `;`/comments.
/// `driver` must be one of those three.
pub fn inject_limit(sql: &str, limit: u32, offset: u64, driver: DbDriver) -> String {
    let trimmed = without_trailing_noise(sql, driver);
    if !is_query(&trimmed, driver) {
        return trimmed;
    }
    let Some(tail) = strip_limit_tail(&trimmed, driver) else { return trimmed };
    let (win_limit, win_offset) = page_window(tail.user_limit, tail.user_offset, f64::from(limit), offset as f64);
    match win_limit {
        None => {
            if win_offset == 0.0 {
                return tail.body;
            }
            if driver == DbDriver::Postgresql {
                return format!("{}\nOFFSET {}", tail.body, n(win_offset));
            }
            let unbounded = if driver == DbDriver::Mysql { "18446744073709551615" } else { "-1" };
            format!("{}\nLIMIT {unbounded} OFFSET {}", tail.body, n(win_offset))
        }
        Some(l) => {
            let off = if win_offset > 0.0 { format!(" OFFSET {}", n(win_offset)) } else { String::new() };
            format!("{}\nLIMIT {}{off}", tail.body, n(l))
        }
    }
}

static PLSQL: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)^\s*(BEGIN|DECLARE|CREATE\s+(OR\s+REPLACE\s+)?(FUNCTION|PROCEDURE|TRIGGER|PACKAGE|TYPE)\b)")
});

/// Oracle pagination: `OFFSET m ROWS FETCH NEXT n ROWS ONLY` (Oracle 12c+).
pub fn inject_oracle_limit(sql: &str, limit: u32, offset: u64) -> String {
    // PL/SQL blocks and stored code need their final `;` (after END): run verbatim.
    if PLSQL.is_match(&mask_sql(sql, ScanOptions::default())) {
        return sql.trim().to_string();
    }
    let trimmed = without_trailing_noise(sql, DbDriver::Oracle);
    if !is_query(&trimmed, DbDriver::Oracle) {
        return trimmed;
    }
    let Some(tail) = strip_limit_tail(&trimmed, DbDriver::Oracle) else { return trimmed };
    let (win_limit, win_offset) = page_window(tail.user_limit, tail.user_offset, f64::from(limit), offset as f64);
    match win_limit {
        None if win_offset > 0.0 => format!("{}\nOFFSET {} ROWS", tail.body, n(win_offset)),
        None => tail.body,
        Some(l) => format!("{}\nOFFSET {} ROWS FETCH NEXT {} ROWS ONLY", tail.body, n(win_offset), n(l)),
    }
}

static TIES: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)\s+FETCH\s+(?:FIRST|NEXT)\s+(?:([0-9]+)\s+)?ROWS?\s+WITH\s+TIES\s*$"));

/// Trino pagination: OFFSET before LIMIT (`LIMIT n OFFSET m` is a Trino parse error).
pub fn inject_trino_limit(sql: &str, limit: u32, offset: u64) -> String {
    let trimmed = without_trailing_noise(sql, DbDriver::Trino);
    if !is_query(&trimmed, DbDriver::Trino) {
        return trimmed;
    }
    let masked = mask_sql(&trimmed, ScanOptions::default());
    let source = match TIES.captures(&masked) {
        Some(c) => {
            let at = c.get(0).unwrap().start();
            let lim = c.get(1).map(|m| format!("\nLIMIT {}", m.as_str())).unwrap_or_else(|| "\nLIMIT 1".into());
            format!("{}{lim}", &trimmed[..at])
        }
        None => trimmed.clone(),
    };
    let Some(tail) = strip_limit_tail(&source, DbDriver::Trino) else { return trimmed };
    let (win_limit, win_offset) = page_window(tail.user_limit, tail.user_offset, f64::from(limit), offset as f64);
    let mut result = tail.body;
    if win_offset > 0.0 {
        result += &format!("\nOFFSET {}", n(win_offset));
    }
    if let Some(l) = win_limit {
        result += &format!("\nLIMIT {}", n(l));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use DbDriver::*;

    fn il(sql: &str, limit: u32) -> String {
        inject_limit(sql, limit, 0, Postgresql)
    }
    fn key(column: &str, direction: SortDirection) -> SortKey {
        SortKey { column: column.into(), direction }
    }

    #[test]
    fn page_window_pages_inside_the_user_window() {
        assert_eq!(page_window(None, None, 100.0, 0.0), (Some(100.0), 0.0));
        assert_eq!(page_window(Some(150.0), None, 100.0, 100.0), (Some(50.0), 100.0));
        assert_eq!(page_window(None, Some(10.0), 20.0, 40.0), (Some(20.0), 50.0));
        assert_eq!(page_window(Some(50.0), None, 100.0, 100.0), (Some(0.0), 100.0));
        assert_eq!(page_window(None, None, 10_000.0, 0.0), (None, 0.0));
        assert_eq!(page_window(Some(7.0), None, 10_000.0, 0.0), (Some(7.0), 0.0));
    }

    #[test]
    fn inject_limit_cases() {
        assert_eq!(il("SELECT * FROM t;", 100), "SELECT * FROM t\nLIMIT 100");
        assert_eq!(inject_limit("SELECT * FROM t", 100, 200, Postgresql), "SELECT * FROM t\nLIMIT 100 OFFSET 200");
        assert_eq!(
            il("SELECT count(*) FROM (SELECT 1 FROM t LIMIT 100) x", 1000),
            "SELECT count(*) FROM (SELECT 1 FROM t LIMIT 100) x\nLIMIT 1000"
        );
        assert_eq!(
            il("WITH top AS (SELECT * FROM t ORDER BY s DESC LIMIT 10) SELECT * FROM top", 1000),
            "WITH top AS (SELECT * FROM t ORDER BY s DESC LIMIT 10) SELECT * FROM top\nLIMIT 1000"
        );
        assert_eq!(
            il("SELECT * FROM log WHERE msg = 'LIMIT 5 reached'", 100),
            "SELECT * FROM log WHERE msg = 'LIMIT 5 reached'\nLIMIT 100"
        );
        assert_eq!(il("SELECT * FROM t -- LIMIT 5", 100), "SELECT * FROM t\nLIMIT 100");
        let ins = "WITH src AS (SELECT * FROM a) INSERT INTO archive SELECT * FROM src";
        assert_eq!(il(ins, 1000), ins);
        assert_eq!(il("-- note\nSELECT * FROM big", 100), "-- note\nSELECT * FROM big\nLIMIT 100");
        assert_eq!(il("SELECT * FROM t LIMIT 10 OFFSET 20", 100), "SELECT * FROM t\nLIMIT 10 OFFSET 20");
        assert_eq!(inject_limit("SELECT * FROM t LIMIT 1500", 1000, 1000, Postgresql), "SELECT * FROM t\nLIMIT 500 OFFSET 1000");
        assert_eq!(il("SELECT * FROM t OFFSET 5 LIMIT 10", 100), "SELECT * FROM t\nLIMIT 10 OFFSET 5");
        assert_eq!(inject_limit("SELECT * FROM t LIMIT 10, 20", 100, 0, Mysql), "SELECT * FROM t\nLIMIT 20 OFFSET 10");
        assert_eq!(il("SELECT * FROM t FETCH FIRST 5 ROWS ONLY", 100), "SELECT * FROM t\nLIMIT 5");
        assert_eq!(il("SELECT * FROM t LIMIT ALL", 100), "SELECT * FROM t LIMIT ALL");
        assert_eq!(il("SELECT * FROM t LIMIT $1", 100), "SELECT * FROM t LIMIT $1");
        assert_eq!(il("SELECT offset, \"limit\" FROM t", 100), "SELECT offset, \"limit\" FROM t\nLIMIT 100");
        assert_eq!(
            inject_limit("SELECT * FROM t", 10_000, 10_000, Mysql),
            "SELECT * FROM t\nLIMIT 18446744073709551615 OFFSET 10000"
        );
        assert_eq!(inject_limit("SELECT * FROM t", 10_000, 10_000, Sqlite), "SELECT * FROM t\nLIMIT -1 OFFSET 10000");
        assert_eq!(inject_limit("SELECT * FROM t", 10_000, 10_000, Postgresql), "SELECT * FROM t\nOFFSET 10000");
        assert_eq!(il("UPDATE t SET a = 1 WHERE id = 2;", 100), "UPDATE t SET a = 1 WHERE id = 2");
        assert_eq!(il("EXPLAIN SELECT * FROM t", 100), "EXPLAIN SELECT * FROM t");
        assert_eq!(
            inject_limit("SELECT * FROM t WHERE a = 'it\\'s LIMIT 3'", 100, 0, Mysql),
            "SELECT * FROM t WHERE a = 'it\\'s LIMIT 3'\nLIMIT 100"
        );
    }

    #[test]
    fn never_truncates_a_statement() {
        let sql = "DELETE FROM orders # don't touch\nWHERE id = 5";
        assert_eq!(inject_limit(sql, 100, 0, Mysql), sql);
        let sql = "DELETE FROM t WHERE name = E'O\\'Brien' AND tenant_id = 42";
        assert_eq!(il(sql, 100), sql);
        assert_eq!(
            il("SELECT * FROM t WHERE name = E'O\\'Brien' AND tenant_id = 42", 100),
            "SELECT * FROM t WHERE name = E'O\\'Brien' AND tenant_id = 42\nLIMIT 100"
        );
        let sql = "UPDATE t SET note = q'[it's]' WHERE id = 5";
        assert_eq!(inject_oracle_limit(sql, 100, 0), sql);
        assert_eq!(il("UPDATE t SET a = 'x WHERE id = 5;", 100), "UPDATE t SET a = 'x WHERE id = 5");
        assert_eq!(
            inject_oracle_limit("SELECT * FROM events ORDER BY offset DESC", 50, 0),
            "SELECT * FROM events ORDER BY offset DESC\nOFFSET 0 ROWS FETCH NEXT 50 ROWS ONLY"
        );
        assert_eq!(il("SELECT * FROM t LIMIT 5 FOR UPDATE", 100), "SELECT * FROM t LIMIT 5 FOR UPDATE");
    }

    #[test]
    fn oracle_limit() {
        assert_eq!(inject_oracle_limit("SELECT * FROM emp", 100, 0), "SELECT * FROM emp\nOFFSET 0 ROWS FETCH NEXT 100 ROWS ONLY");
        assert_eq!(
            inject_oracle_limit("SELECT * FROM emp FETCH FIRST 5 ROWS ONLY", 100, 0),
            "SELECT * FROM emp\nOFFSET 0 ROWS FETCH NEXT 5 ROWS ONLY"
        );
        assert_eq!(
            inject_oracle_limit("SELECT * FROM emp FETCH FIRST ROW ONLY", 100, 0),
            "SELECT * FROM emp\nOFFSET 0 ROWS FETCH NEXT 1 ROWS ONLY"
        );
        assert_eq!(
            inject_oracle_limit("SELECT * FROM (SELECT * FROM emp FETCH FIRST 3 ROWS ONLY) e", 100, 0),
            "SELECT * FROM (SELECT * FROM emp FETCH FIRST 3 ROWS ONLY) e\nOFFSET 0 ROWS FETCH NEXT 100 ROWS ONLY"
        );
        assert_eq!(inject_oracle_limit("BEGIN NULL; END;", 100, 0), "BEGIN NULL; END;");
    }

    #[test]
    fn trino_limit() {
        assert_eq!(inject_trino_limit("SELECT * FROM t;", 100, 200), "SELECT * FROM t\nOFFSET 200\nLIMIT 100");
        assert_eq!(
            inject_trino_limit("SELECT * FROM t FETCH FIRST 3 ROWS WITH TIES", 100, 0),
            "SELECT * FROM t\nLIMIT 3"
        );
    }

    #[test]
    fn sort_wrappers() {
        assert_eq!(
            apply_sort(Postgresql, "SELECT * FROM t;", &[key("Created At", SortDirection::Desc)]),
            "SELECT * FROM (\nSELECT * FROM t\n) AS _s ORDER BY \"Created At\" DESC"
        );
        assert_eq!(
            apply_sort(Mysql, "SELECT * FROM t", &[key("a", SortDirection::Asc), key("b`c", SortDirection::Desc)]),
            "SELECT * FROM (\nSELECT * FROM t\n) AS _s ORDER BY `a` ASC, `b``c` DESC"
        );
        assert_eq!(
            apply_sort(Oracle, "SELECT * FROM emp", &[key("ENAME", SortDirection::Asc)]),
            "SELECT * FROM (\nSELECT * FROM emp\n) dblumi_s ORDER BY \"ENAME\" ASC"
        );
        assert_eq!(
            apply_sort(Postgresql, "SELECT 1 AS a -- note", &[key("a", SortDirection::Asc)]),
            "SELECT * FROM (\nSELECT 1 AS a\n) AS _s ORDER BY \"a\" ASC"
        );
        assert_eq!(apply_sort(Postgresql, "UPDATE t SET a = 1", &[key("a", SortDirection::Asc)]), "UPDATE t SET a = 1");
        assert_eq!(apply_sort(Postgresql, "SELECT 1; SELECT 2", &[key("a", SortDirection::Asc)]), "SELECT 1; SELECT 2");
    }

    #[test]
    fn count_sql() {
        assert_eq!(
            build_count_sql(Postgresql, "SELECT * FROM t;").as_deref(),
            Some("SELECT COUNT(*) AS total FROM (\nSELECT * FROM t\n) AS _cnt")
        );
        assert_eq!(
            build_count_sql(Oracle, "SELECT * FROM emp").as_deref(),
            Some("SELECT COUNT(*) AS \"total\" FROM (\nSELECT * FROM emp\n) dblumi_cnt")
        );
        assert_eq!(build_count_sql(Postgresql, "DELETE FROM t"), None);
        assert_eq!(build_count_sql(Postgresql, "SELECT 1; DROP TABLE t"), None);
    }

    #[test]
    fn mssql_sort_and_count() {
        let by_name = [key("name", SortDirection::Desc)];
        assert_eq!(apply_sort(Mssql, "SELECT * FROM dbo.users", &by_name), "SELECT * FROM dbo.users\nORDER BY [name] DESC");
        assert_eq!(apply_sort(Mssql, "SELECT * FROM users ORDER BY id;", &by_name), "SELECT * FROM users ORDER BY [name] DESC");
        assert_eq!(
            apply_sort(Mssql, "SELECT TOP (10) * FROM users ORDER BY id", &by_name),
            "SELECT * FROM (\nSELECT TOP (10) * FROM users ORDER BY id\n) AS _s ORDER BY [name] DESC"
        );
        for sql in [
            "SELECT id FROM users FOR XML PATH",
            "SELECT * INTO #tmp FROM users",
            "WITH c AS (SELECT * FROM users) SELECT TOP 5 * FROM c",
        ] {
            assert_eq!(apply_sort(Mssql, sql, &by_name), sql);
        }
        assert_eq!(
            apply_sort(Mssql, "WITH c AS (SELECT 1 AS name) SELECT * FROM c", &by_name),
            "WITH c AS (SELECT 1 AS name) SELECT * FROM c\nORDER BY [name] DESC"
        );
        assert_eq!(
            build_count_sql(Mssql, "SELECT * FROM users ORDER BY id").as_deref(),
            Some("SELECT COUNT_BIG(*) AS total FROM (\nSELECT * FROM users \n) AS _cnt")
        );
        assert_eq!(
            build_count_sql(Mssql, "SELECT TOP 5 * FROM users ORDER BY id").as_deref(),
            Some("SELECT COUNT_BIG(*) AS total FROM (\nSELECT TOP 5 * FROM users ORDER BY id\n) AS _cnt")
        );
        assert_eq!(build_count_sql(Mssql, "WITH c AS (SELECT 1 AS x) SELECT * FROM c"), None);
        assert_eq!(build_count_sql(Mssql, "SELECT * INTO #t FROM users"), None);
        assert_eq!(
            apply_sort(Mssql, "SELECT [order by], [top] FROM t", &by_name),
            "SELECT [order by], [top] FROM t\nORDER BY [name] DESC"
        );
    }

    #[test]
    fn session_cleanliness() {
        assert!(leaves_session_clean("SELECT 1", Postgresql));
        assert!(!leaves_session_clean("SELECT 1; SET x = 1", Postgresql));
        assert!(!leaves_session_clean("BEGIN", Postgresql));
        assert!(!leaves_session_clean("", Postgresql));
        assert!(!leaves_session_clean("UPDATE t SET a = 1", Mssql));
        assert!(leaves_session_clean("SELECT [set] FROM t", Mssql));
    }
}
