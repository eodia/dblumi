//! Execution and introspection (`executeRedis`, `runRedisBatch`,
//! `getRedisSchema`, `listRedisDatabases`, `getRedisStats`,
//! `countRedisPattern`, `dumpRedisPattern` of lib/redis.ts).

use std::collections::HashSet;
use std::future::Future;
use std::time::{Duration, Instant};

use dblumi_driver::value::{js_num, js_number_string, js_to_number};
use dblumi_driver::{
    format_bytes, DbSchema, DriverError, DriverResult, ExecutionResult, QueryColumn, Row, SchemaColumn, SchemaItem,
    SchemaItemType, SortKey,
};
use futures_util::future::try_join_all;
use serde_json::{json, Value};

use crate::classify::{is_blocking, is_read, key_group, needs_dedicated, redis_command_name, upper};
use crate::collate::locale_compare;
use crate::command::quote_redis_arg;
use crate::conn::{Handle, Shared};
use crate::reply::{cell, columns_of, flat_pairs, info_field, keyspace_indexes, reply_to_rows, sort_rows, JsObject, Reply};

/// Keys sampled to build the schema browser (prefix groups).
const SCHEMA_SAMPLE_KEYS: usize = 5_000;
/// Upper bound of keys collected by a SCAN/KEYS page, a sort or a count.
const MAX_KEYS: usize = 10_000;
const COUNT_MAX_KEYS: usize = 100_000;
/// Strings above this size are not loaded into the grid (only their size).
const MAX_INLINE_VALUE: f64 = 64.0 * 1024.0;
/// A blocking command (BLPOP 0…) never holds a connection longer than this.
const BLOCKING_TIMEOUT: Duration = Duration::from_secs(30);

/// The grid part of a result (`Omit<RedisResult, 'durationMs'>`).
pub(crate) struct Page {
    pub columns: Vec<QueryColumn>,
    pub rows: Vec<Row>,
    pub row_count: u64,
    pub total: Option<u64>,
}

impl Page {
    fn finish(self, start: Instant) -> ExecutionResult {
        ExecutionResult {
            columns: self.columns,
            rows: self.rows,
            row_count: self.row_count,
            duration_ms: start.elapsed().as_millis() as u64,
            total: self.total,
        }
    }
}

/// `Array.prototype.slice(start, end)` with non-negative bounds.
fn slice<T: Clone>(v: &[T], start: usize, end: Option<usize>) -> Vec<T> {
    let end = end.unwrap_or(v.len()).min(v.len());
    if start >= end {
        return vec![];
    }
    v[start..end].to_vec()
}

/// A count reply as a `u64` (`total`, `rowCount`).
fn count_of(n: f64) -> u64 {
    if n.is_finite() && n > 0.0 {
        n as u64
    } else {
        0
    }
}

// ─── Key browsing (SCAN / KEYS) ─────────────────────────────────────────────

#[derive(Default)]
struct ScanOptions {
    cursor: String,
    r#match: Option<String>,
    count: Option<f64>,
    r#type: Option<String>,
}

fn parse_scan(args: &[String]) -> ScanOptions {
    let mut opts = ScanOptions { cursor: args.get(1).cloned().unwrap_or_else(|| "0".into()), ..Default::default() };
    let mut i = 2;
    while i + 1 < args.len() {
        match upper(args.get(i)).as_str() {
            "MATCH" => opts.r#match = Some(args[i + 1].clone()),
            "COUNT" => opts.count = Some(js_to_number(&Value::String(args[i + 1].clone()))),
            "TYPE" => opts.r#type = Some(args[i + 1].clone()),
            _ => {}
        }
        i += 2;
    }
    opts
}

/// Walks the SCAN cursor until `want` keys are collected or the keyspace is exhausted.
async fn scan_keys(conn: &Handle, opts: &ScanOptions, want: usize) -> DriverResult<(Vec<String>, bool)> {
    let mut keys: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut cursor = opts.cursor.clone();
    let mut iterations = 0;
    let count = match opts.count {
        Some(c) if c > 0.0 => js_number_string(c),
        _ => "1000".into(),
    };
    loop {
        let mut args = vec!["SCAN".to_string(), cursor.clone()];
        if let Some(m) = opts.r#match.as_ref().filter(|m| !m.is_empty()) {
            args.extend(["MATCH".into(), m.clone()]);
        }
        args.extend(["COUNT".into(), count.clone()]);
        if let Some(t) = opts.r#type.as_ref().filter(|t| !t.is_empty()) {
            args.extend(["TYPE".into(), t.clone()]);
        }
        let reply = conn.send(&args).await?;
        let not_iterable = || DriverError::new("batch is not iterable");
        let items = reply.as_array().ok_or_else(not_iterable)?;
        cursor = items.first().map(Reply::js_string).unwrap_or_else(|| "undefined".into());
        let batch = items.get(1).and_then(Reply::as_array).ok_or_else(not_iterable)?;
        for k in batch {
            let k = k.js_string();
            if seen.insert(k.clone()) {
                keys.push(k);
            }
        }
        iterations += 1;
        if cursor == "0" || keys.len() >= want || iterations >= 10_000 {
            break;
        }
    }
    let complete = cursor == "0";
    Ok((keys, complete))
}

fn size_command(t: &str) -> Option<&'static str> {
    match t {
        "hash" => Some("HLEN"),
        "list" => Some("LLEN"),
        "set" => Some("SCARD"),
        "zset" => Some("ZCARD"),
        "stream" => Some("XLEN"),
        _ => None,
    }
}

/// `Number(x)` of a reply.
fn reply_number(r: &Reply) -> f64 {
    match r {
        Reply::Num(n) => *n,
        other => js_to_number(&cell(other)),
    }
}

async fn describe_key(conn: &Handle, key: String) -> DriverResult<Row> {
    let (type_cmd, ttl_cmd) = (["TYPE", key.as_str()], ["TTL", key.as_str()]);
    let (t, ttl) = tokio::try_join!(conn.cmd(&type_cmd), conn.cmd(&ttl_cmd))?;
    let mut size = Value::Null;
    let mut value = Value::Null;
    if t.as_str() == Some("string") {
        let s = conn.cmd(&["STRLEN", &key]).await?;
        size = cell(&s);
        // `size <= MAX_INLINE_VALUE` (JS comparison of a number reply).
        if reply_number(&s) <= MAX_INLINE_VALUE {
            value = cell(&conn.cmd(&["GET", &key]).await?);
        }
    } else if let Some(cmd) = size_command(&t.js_string()) {
        size = cell(&conn.cmd(&[cmd, &key]).await?);
    }
    let mut row = JsObject::default();
    row.set("key", Value::String(key));
    row.set("type", cell(&t));
    row.set("ttl", js_num(reply_number(&ttl)));
    row.set("size", size);
    row.set("value", value);
    Ok(row.finish())
}

/// One grid row per key; the commands of all keys are pipelined.
async fn describe_keys(conn: &Handle, keys: Vec<String>) -> DriverResult<Vec<Row>> {
    try_join_all(keys.into_iter().map(|k| describe_key(conn, k))).await
}

fn key_columns() -> Vec<QueryColumn> {
    vec![
        QueryColumn::new("key", "string"),
        QueryColumn::new("type", "string"),
        QueryColumn::new("ttl", "int"),
        QueryColumn::new("size", "int"),
        QueryColumn::new("value", "string"),
    ]
}

async fn browse_keys(conn: &Handle, args: &[String], limit: Option<u64>, offset: usize, sort: &[SortKey]) -> DriverResult<Page> {
    let name = redis_command_name(args);
    let page_end = match limit {
        Some(l) => offset.saturating_add(l as usize),
        None => MAX_KEYS,
    };
    let keys: Vec<String>;
    let mut total: Option<u64> = None;
    if name == "KEYS" {
        let reply = conn.send(args).await?;
        keys = reply
            .as_array()
            .ok_or_else(|| DriverError::new("(intermediate value).map is not a function"))?
            .iter()
            .map(Reply::js_string)
            .collect();
        total = Some(keys.len() as u64);
    } else {
        let opts = parse_scan(args);
        let everything = opts.r#match.as_deref().is_none_or(|m| m.is_empty() || m == "*")
            && opts.r#type.as_deref().is_none_or(str::is_empty)
            && opts.cursor == "0";
        // Sorting needs every key (bounded), a page only needs the keys up to its end.
        let (scanned, complete) = scan_keys(conn, &opts, if sort.is_empty() { page_end } else { MAX_KEYS }).await?;
        keys = scanned;
        if everything {
            total = Some(count_of(reply_number(&conn.cmd(&["DBSIZE"]).await?)));
        } else if complete {
            total = Some(keys.len() as u64);
        }
    }
    let rows = if sort.is_empty() {
        describe_keys(conn, slice(&keys, offset, Some(page_end))).await?
    } else {
        let all = sort_rows(describe_keys(conn, slice(&keys, 0, Some(MAX_KEYS))).await?, sort);
        slice(&all, offset, Some(page_end))
    };
    Ok(Page { columns: key_columns(), row_count: rows.len() as u64, rows, total })
}

// ─── Execution ───────────────────────────────────────────────────────────────

/// Runs `fut` with the blocking-command timeout when `blocking`.
async fn with_timeout<T>(blocking: bool, fut: impl Future<Output = DriverResult<T>>) -> DriverResult<T> {
    if !blocking {
        return fut.await;
    }
    match tokio::time::timeout(BLOCKING_TIMEOUT, fut).await {
        Ok(r) => r,
        Err(_) => Err(DriverError::new(format!(
            "Commande bloquante interrompue après {} s.",
            js_number_string(BLOCKING_TIMEOUT.as_millis() as f64 / 1000.0)
        ))),
    }
}

pub(crate) async fn run_on(conn: &Handle, args: &[String], limit: Option<u64>, offset: usize, sort: &[SortKey]) -> DriverResult<Page> {
    let name = redis_command_name(args);
    if name == "SCAN" || name == "KEYS" {
        return browse_keys(conn, args, limit, offset, sort).await;
    }
    let reply = conn.send(args).await?;
    let all = sort_rows(reply_to_rows(args, &reply), sort);
    let end = limit.map(|l| offset.saturating_add(l as usize));
    let rows = slice(&all, offset, end);
    let row_count = match reply.as_number() {
        Some(n) if !is_read(args) => count_of(n),
        _ => rows.len() as u64,
    };
    Ok(Page { columns: columns_of(&all), rows, row_count, total: Some(all.len() as u64) })
}

/// `executeRedis` (the command was already checked by `assertRunnable` in `prepare`).
pub(crate) async fn execute(
    shared: &std::sync::Arc<Shared>,
    args: &[String],
    limit: Option<u64>,
    offset: usize,
    sort: &[SortKey],
) -> DriverResult<ExecutionResult> {
    let start = Instant::now();
    let page = if needs_dedicated(args) {
        let conn = shared.dedicated().await?;
        with_timeout(is_blocking(args), run_on(&conn, args, limit, offset, sort)).await?
    } else {
        let conn = shared.handle().await?;
        run_on(&conn, args, limit, offset, sort).await?
    };
    Ok(page.finish(start))
}

/// `runRedisBatch`: the whole batch on one dedicated connection.
pub(crate) async fn run_batch(
    shared: &Shared,
    commands: &[Vec<String>],
    limit: u32,
    hooks: &mut dyn dblumi_driver::BatchHooks,
) -> DriverResult<()> {
    let conn = shared.dedicated().await?;
    let blocking = commands.iter().any(|c| is_blocking(c));
    with_timeout(blocking, async {
        for (i, args) in commands.iter().enumerate() {
            hooks.on_start(i).await;
            let start = Instant::now();
            let page = run_on(&conn, args, Some(limit as u64), 0, &[]).await?;
            hooks.on_result(i, page.finish(start)).await;
        }
        Ok(())
    })
    .await
}

// ─── Introspection ───────────────────────────────────────────────────────────

fn schema_column(name: &str, data_type: &str, nullable: bool, primary_key: bool) -> SchemaColumn {
    SchemaColumn { name: name.into(), data_type: data_type.into(), nullable, primary_key }
}

/// `getRedisSchema`: `*` (every key) and one pseudo-table per key prefix of a sample.
pub(crate) async fn schema(conn: &Handle) -> DriverResult<DbSchema> {
    let opts = ScanOptions { cursor: "0".into(), count: Some(1000.0), ..Default::default() };
    let ((keys, complete), dbsize) = tokio::try_join!(scan_keys(conn, &opts, SCHEMA_SAMPLE_KEYS), conn.cmd(&["DBSIZE"]))?;
    let mut groups: Vec<(String, u64)> = Vec::new();
    for key in &keys {
        let g = key_group(key);
        if g == "*" {
            continue;
        }
        match groups.iter_mut().find(|(name, _)| *name == g) {
            Some((_, n)) => *n += 1,
            None => groups.push((g, 1)),
        }
    }
    groups.sort_by(|(a, _), (b, _)| locale_compare(a, b));
    let columns = vec![
        schema_column("key", "string", false, true),
        schema_column("type", "string", false, false),
        schema_column("ttl", "int", false, false),
        schema_column("size", "int", true, false),
        schema_column("value", "string", true, false),
    ];
    let table = |name: String, comment: String| SchemaItem {
        name,
        kind: SchemaItemType::Table,
        comment,
        columns: columns.clone(),
        indexes: vec![],
        foreign_keys: vec![],
        schema: None,
    };
    let sampled = if complete { "" } else { " (échantillon)" };
    let mut tables = vec![table("*".into(), format!("{} clés", dbsize.js_string()))];
    tables.extend(groups.into_iter().map(|(g, n)| table(g, format!("{n} clés{sampled}"))));
    Ok(DbSchema { tables, functions: vec![] })
}

/// `listRedisDatabases`: the non-empty indexes of INFO keyspace, plus the current one.
pub(crate) async fn list_databases(conn: &Handle, current: i64) -> DriverResult<Vec<String>> {
    let info = conn.cmd(&["INFO", "keyspace"]).await?.js_string();
    let mut found: Vec<f64> = vec![current as f64];
    for n in keyspace_indexes(&info) {
        if !found.iter().any(|f| f == &n || (f.is_nan() && n.is_nan())) {
            found.push(n);
        }
    }
    found.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    Ok(found.into_iter().map(js_number_string).collect())
}

/// `getRedisStats`.
pub(crate) async fn stats(conn: &Handle) -> DriverResult<Value> {
    let (server, memory) = tokio::try_join!(conn.cmd(&["INFO", "server"]), conn.cmd(&["INFO", "memory"]))?;
    let (server, memory) = (server.js_string(), memory.js_string());
    let version = info_field(&server, "redis_version").or_else(|| info_field(&server, "valkey_version"));
    let used = js_to_number(&Value::String(info_field(&memory, "used_memory").unwrap_or_else(|| "0".into())));
    let used = (used != 0.0 && !used.is_nan()).then_some(used);
    Ok(json!({
        "version": version.filter(|v| !v.is_empty()).map(|v| format!("Redis {v}")),
        "encoding": null,
        "timezone": null,
        "sizeBytes": used.map(js_num).unwrap_or(Value::Null),
        "sizePretty": used.map(format_bytes),
    }))
}

/// `countRedisPattern`.
pub(crate) async fn count_pattern(conn: &Handle, pattern: &str) -> DriverResult<f64> {
    if pattern == "*" {
        return Ok(reply_number(&conn.cmd(&["DBSIZE"]).await?));
    }
    let opts = ScanOptions { cursor: "0".into(), r#match: Some(pattern.into()), count: Some(1000.0), r#type: None };
    let (keys, _) = scan_keys(conn, &opts, COUNT_MAX_KEYS).await?;
    Ok(keys.len() as f64)
}

/// `dumpRedisPattern`: a redis-cli script recreating the keys of a pattern.
pub(crate) async fn dump_pattern(conn: &Handle, pattern: &str, include_data: bool) -> DriverResult<String> {
    let mut lines = vec![format!("# Keys: {}", quote_redis_arg(pattern))];
    if !include_data {
        return Ok(lines.join("\n"));
    }
    let opts = ScanOptions { cursor: "0".into(), r#match: Some(pattern.into()), count: Some(1000.0), r#type: None };
    let (keys, complete) = scan_keys(conn, &opts, COUNT_MAX_KEYS).await?;
    let q = |items: &[String]| items.iter().map(|x| quote_redis_arg(x)).collect::<Vec<_>>().join(" ");
    let strings = |r: &Reply| -> Vec<String> {
        match r {
            Reply::Arr(a) => a.iter().map(Reply::js_string).collect(),
            _ => vec![],
        }
    };
    for key in &keys {
        let k = quote_redis_arg(key);
        let t = conn.cmd(&["TYPE", key]).await?.js_string();
        match t.as_str() {
            "string" => {
                let v = conn.cmd(&["GET", key]).await?.js_string();
                lines.push(format!("SET {k} {}", quote_redis_arg(&v)));
            }
            "hash" => {
                let flat: Vec<String> = flat_pairs(&conn.cmd(&["HGETALL", key]).await?).iter().map(Reply::js_string).collect();
                lines.push(format!("DEL {k}"));
                lines.push(format!("HSET {k} {}", q(&flat)));
            }
            "list" => {
                let items = strings(&conn.cmd(&["LRANGE", key, "0", "-1"]).await?);
                lines.push(format!("DEL {k}"));
                lines.push(format!("RPUSH {k} {}", q(&items)));
            }
            "set" => {
                let items = strings(&conn.cmd(&["SMEMBERS", key]).await?);
                lines.push(format!("DEL {k}"));
                lines.push(format!("SADD {k} {}", q(&items)));
            }
            "zset" => {
                let flat = flat_pairs(&conn.cmd(&["ZRANGE", key, "0", "-1", "WITHSCORES"]).await?);
                let mut score_first = Vec::new();
                for p in flat.as_chunks::<2>().0 {
                    score_first.push(p[1].js_string());
                    score_first.push(p[0].js_string());
                }
                lines.push(format!("DEL {k}"));
                lines.push(format!("ZADD {k} {}", q(&score_first)));
            }
            other => {
                lines.push(format!("# {k}: type {other} not exported"));
                continue;
            }
        }
        let ttl = conn.cmd(&["TTL", key]).await?;
        if reply_number(&ttl) > 0.0 {
            lines.push(format!("EXPIRE {k} {}", ttl.js_string()));
        }
    }
    if !complete {
        lines.push(format!("# truncated at {COUNT_MAX_KEYS} keys"));
    }
    Ok(lines.join("\n"))
}

/// `PING` (`pingPool`).
pub(crate) async fn ping(conn: &Handle) -> DriverResult<()> {
    conn.cmd(&["PING"]).await.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_scan_options() {
        let args: Vec<String> = ["SCAN", "12", "match", "user:*", "COUNT", "50", "TYPE", "hash"].iter().map(|s| s.to_string()).collect();
        let o = parse_scan(&args);
        assert_eq!(o.cursor, "12");
        assert_eq!(o.r#match.as_deref(), Some("user:*"));
        assert_eq!(o.count, Some(50.0));
        assert_eq!(o.r#type.as_deref(), Some("hash"));
        let o = parse_scan(&["SCAN".to_string()]);
        assert_eq!(o.cursor, "0");
        assert!(o.r#match.is_none() && o.count.is_none());
    }

    #[test]
    fn slices_like_js() {
        let v = [1, 2, 3, 4, 5];
        assert_eq!(slice(&v, 2, Some(4)), vec![3, 4]);
        assert_eq!(slice(&v, 4, Some(10)), vec![5]);
        assert_eq!(slice(&v, 7, None), Vec::<i32>::new());
        assert_eq!(slice(&v, 1, None), vec![2, 3, 4, 5]);
    }
}
