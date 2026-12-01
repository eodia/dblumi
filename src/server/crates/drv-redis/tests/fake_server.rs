//! The driver against a tiny in-process RESP2 server (port of the `fakeRedis`
//! tests of redis.test.ts), plus a real server when `DBLUMI_TEST_REDIS_URL`
//! is set (`redis://[user[:password]@]host[:port][/db]`, `rediss://` for TLS).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use dblumi_driver::{
    async_trait, BatchHooks, BatchOptions, ConnectContext, DbDriver, Driver, DriverPool, ExecutionResult, PoolOptions,
    RunOptions, SortDirection, SortKey, Statement,
};
use dblumi_drv_redis::DRIVER;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

#[derive(Clone)]
enum Val {
    Str(String),
    List(Vec<String>),
    Hash(Vec<(String, String)>),
}

#[derive(Default)]
struct State {
    data: BTreeMap<String, Val>,
    ttl: BTreeMap<String, i64>,
    connections: usize,
}

type Shared = Arc<Mutex<State>>;

const WRONGTYPE: &str = "-WRONGTYPE Operation against a key holding the wrong kind of value\r\n";

fn bulk(s: &str) -> String {
    format!("${}\r\n{s}\r\n", s.len())
}

fn array(items: &[String]) -> String {
    format!("*{}\r\n{}", items.len(), items.concat())
}

/// Redis glob with `*` only.
fn glob(pattern: &str, key: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == key;
    }
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if key.len() < first.len() + last.len() || !key.starts_with(first) || !key.ends_with(last) {
        return false;
    }
    let mut rest = &key[first.len()..key.len() - last.len()];
    for p in &parts[1..parts.len() - 1] {
        match rest.find(p) {
            Some(i) => rest = &rest[i + p.len()..],
            None => return false,
        }
    }
    true
}

/// The reply to one command; `None` never answers (a blocked command).
fn answer(state: &Shared, args: &[String]) -> Option<String> {
    let st = state.lock().unwrap();
    let name = args[0].to_uppercase();
    let a1 = args.get(1).cloned().unwrap_or_default();
    let keys: Vec<String> = st.data.keys().cloned().collect();
    let int = |n: i64| format!(":{n}\r\n");
    Some(match name.as_str() {
        "CLIENT" | "SELECT" | "SET" | "MULTI" => "+OK\r\n".into(),
        "PING" => "+PONG\r\n".into(),
        "EXEC" => "*2\r\n+OK\r\n-ERR nested failure\r\n".into(),
        "SCAN" => {
            // Two keys per iteration, to exercise the cursor walk.
            let cursor: usize = a1.parse().unwrap_or(0);
            let pattern = args.iter().position(|a| a == "MATCH").map(|i| args[i + 1].clone()).unwrap_or("*".into());
            let batch: Vec<String> =
                keys.iter().skip(cursor).take(2).filter(|k| glob(&pattern, k)).map(|k| bulk(k)).collect();
            let next = if cursor + 2 >= keys.len() { "0".to_string() } else { (cursor + 2).to_string() };
            array(&[bulk(&next), array(&batch)])
        }
        "KEYS" => array(&keys.iter().filter(|k| glob(&a1, k)).map(|k| bulk(k)).collect::<Vec<_>>()),
        "DBSIZE" => int(keys.len() as i64),
        "TYPE" => match st.data.get(&a1) {
            None => "+none\r\n".into(),
            Some(Val::Str(_)) => "+string\r\n".into(),
            Some(Val::List(_)) => "+list\r\n".into(),
            Some(Val::Hash(_)) => "+hash\r\n".into(),
        },
        "TTL" => int(*st.ttl.get(&a1).unwrap_or(&-1)),
        "STRLEN" => match st.data.get(&a1) {
            Some(Val::Str(s)) => int(s.len() as i64),
            _ => WRONGTYPE.into(),
        },
        "GET" => match st.data.get(&a1) {
            None => "$-1\r\n".into(),
            Some(Val::Str(s)) => bulk(s),
            _ => WRONGTYPE.into(),
        },
        "LLEN" => match st.data.get(&a1) {
            Some(Val::List(l)) => int(l.len() as i64),
            _ => int(0),
        },
        "HLEN" => match st.data.get(&a1) {
            Some(Val::Hash(h)) => int(h.len() as i64),
            _ => int(0),
        },
        "LRANGE" => match st.data.get(&a1) {
            Some(Val::List(l)) => array(&l.iter().map(|x| bulk(x)).collect::<Vec<_>>()),
            _ => "*0\r\n".into(),
        },
        "HGETALL" => match st.data.get(&a1) {
            Some(Val::Hash(h)) => array(&h.iter().flat_map(|(k, v)| [bulk(k), bulk(v)]).collect::<Vec<_>>()),
            _ => "*0\r\n".into(),
        },
        "INCR" => int(8),
        "DECR" => int(-1),
        "INFO" => bulk(match a1.as_str() {
            "server" => "# Server\r\nredis_version:7.2.4\r\nredis_mode:standalone\r\n",
            "memory" => "# Memory\r\nused_memory:2097152\r\n",
            "keyspace" => "# Keyspace\r\ndb0:keys=5,expires=1\r\ndb5:keys=1,expires=0\r\n",
            _ => "# Server\r\nredis_version:7.2.4\r\n",
        }),
        "BLPOP" => return None,
        _ => format!("-ERR unknown command '{}', with args beginning with: \r\n", args[0]),
    })
}

async fn read_command<R: tokio::io::AsyncBufRead + Unpin>(r: &mut R) -> Option<Vec<String>> {
    let mut line = String::new();
    if r.read_line(&mut line).await.ok()? == 0 {
        return None;
    }
    let n: usize = line.trim_end().strip_prefix('*')?.parse().ok()?;
    let mut args = Vec::with_capacity(n);
    for _ in 0..n {
        line.clear();
        r.read_line(&mut line).await.ok()?;
        let len: usize = line.trim_end().strip_prefix('$')?.parse().ok()?;
        let mut buf = vec![0; len + 2];
        r.read_exact(&mut buf).await.ok()?;
        buf.truncate(len);
        args.push(String::from_utf8_lossy(&buf).into_owned());
    }
    Some(args)
}

/// Starts the fake server; returns its port and state.
async fn fake_redis(data: &[(&str, Val)], ttl: &[(&str, i64)]) -> (u16, Shared) {
    let state: Shared = Arc::new(Mutex::new(State {
        data: data.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(),
        ttl: ttl.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
        ..Default::default()
    }));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let st = state.clone();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            st.lock().unwrap().connections += 1;
            let st = st.clone();
            tokio::spawn(async move {
                let (r, mut w) = socket.into_split();
                let mut r = BufReader::new(r);
                while let Some(args) = read_command(&mut r).await {
                    if args.is_empty() {
                        continue;
                    }
                    let Some(reply) = answer(&st, &args) else { continue };
                    if w.write_all(reply.as_bytes()).await.is_err() {
                        break;
                    }
                }
            });
        }
    });
    (port, state)
}

fn sample() -> Vec<(&'static str, Val)> {
    vec![
        ("user:1", Val::Str("Ada".into())),
        ("user:2", Val::Str("Linus".into())),
        ("user:3", Val::Hash(vec![("name".into(), "Grace".into())])),
        ("queue:jobs", Val::List(vec!["a".into(), "b".into(), "c".into()])),
        ("counter", Val::Str("7".into())),
    ]
}

fn options(port: u16) -> PoolOptions {
    let mut o = PoolOptions::new(DbDriver::Redis);
    o.host = Some(" 127.0.0.1 ".into());
    o.port = Some(port as i64);
    o.password = Some(String::new());
    o
}

fn ctx() -> ConnectContext {
    ConnectContext { database_path: String::new(), sqlite_allowed_dir: None }
}

async fn pool(port: u16) -> Arc<dyn DriverPool> {
    DRIVER.connect(&options(port), &ctx()).await.unwrap()
}

fn st(cmd: &str) -> Statement {
    DRIVER.prepare(cmd).unwrap().0
}

fn run(limit: u32, offset: u64, sort: Vec<SortKey>) -> RunOptions {
    RunOptions { limit, offset, sort, target: None }
}

fn rows(r: &ExecutionResult) -> Value {
    Value::Array(r.rows.iter().map(|x| Value::Object(x.clone())).collect())
}

fn keys(r: &ExecutionResult) -> Vec<Value> {
    r.rows.iter().map(|row| row["key"].clone()).collect()
}

#[tokio::test]
async fn walks_the_scan_cursor_to_fill_a_page_and_describes_each_key() {
    let (port, _) = fake_redis(&sample(), &[("user:1", 60)]).await;
    let p = pool(port).await;
    let r = p.run_statement(&st("SCAN 0 MATCH user:*"), &run(100, 0, vec![])).await.unwrap();
    assert_eq!(
        rows(&r),
        json!([
            { "key": "user:1", "type": "string", "ttl": 60, "size": 3, "value": "Ada" },
            { "key": "user:2", "type": "string", "ttl": -1, "size": 5, "value": "Linus" },
            { "key": "user:3", "type": "hash", "ttl": -1, "size": 1, "value": null },
        ])
    );
    // The whole keyspace was walked: the total is known without another count.
    assert_eq!(r.total, Some(3));
    assert_eq!(r.row_count, 3);
    let names: Vec<&str> = r.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["key", "type", "ttl", "size", "value"]);
}

#[tokio::test]
async fn pages_and_sorts_keys() {
    let (port, _) = fake_redis(&sample(), &[]).await;
    let p = pool(port).await;
    let page = p.run_statement(&st("SCAN 0"), &run(2, 2, vec![])).await.unwrap();
    assert_eq!(keys(&page), [json!("user:1"), json!("user:2")]);
    assert_eq!(page.total, Some(5));
    let sort = vec![SortKey { column: "key".into(), direction: SortDirection::Desc }];
    let sorted = p.run_statement(&st("SCAN 0"), &run(2, 0, sort)).await.unwrap();
    assert_eq!(keys(&sorted), [json!("user:3"), json!("user:2")]);
    let all = p.run_statement(&st("KEYS user:*"), &run(10_000, 0, vec![])).await.unwrap();
    assert_eq!(all.total, Some(3));
    assert_eq!(all.rows.len(), 3);
}

#[tokio::test]
async fn shapes_a_plain_command_reply_and_reports_its_total() {
    let (port, _) = fake_redis(&sample(), &[]).await;
    let p = pool(port).await;
    let r = p.run_statement(&st("LRANGE queue:jobs 0 -1"), &run(2, 0, vec![])).await.unwrap();
    assert_eq!(rows(&r), json!([{ "index": 0, "value": "a" }, { "index": 1, "value": "b" }]));
    assert_eq!(r.total, Some(3));
    assert_eq!(r.row_count, 2);
    let incr = p.run_statement(&st("INCR counter"), &run(100, 0, vec![])).await.unwrap();
    assert_eq!(incr.row_count, 8);
    assert_eq!(rows(&incr), json!([{ "value": 8 }]));
    let get = p.run_statement(&st("GET missing"), &run(100, 0, vec![])).await.unwrap();
    assert_eq!(rows(&get), json!([{ "value": null }]));
}

#[tokio::test]
async fn reports_server_errors_like_node() {
    let (port, _) = fake_redis(&sample(), &[]).await;
    let p = pool(port).await;
    let e = p.run_statement(&st("FOO bar"), &run(100, 0, vec![])).await.unwrap_err();
    assert_eq!(e.message, "ERR unknown command 'FOO', with args beginning with: ");
    let e = p.run_statement(&st("GET user:3"), &run(100, 0, vec![])).await.unwrap_err();
    assert_eq!(e.message, "WRONGTYPE Operation against a key holding the wrong kind of value");
    // The shared connection is still usable.
    p.ping(None).await.unwrap();
}

#[tokio::test]
async fn writes_redis_cli_commands_that_recreate_the_keys() {
    let data = [("user:1", Val::Str("Ada Lovelace".into())), ("user:2", Val::Hash(vec![("name".into(), "Grace".into())]))];
    let (port, _) = fake_redis(&data, &[("user:1", 120)]).await;
    let p = pool(port).await;
    let dump = p.dump_table("user:*", true, None).await.unwrap();
    assert_eq!(dump, "# Keys: user:*\nSET user:1 \"Ada Lovelace\"\nEXPIRE user:1 120\nDEL user:2\nHSET user:2 name Grace");
    assert_eq!(p.dump_table("user:*", false, None).await.unwrap(), "# Keys: user:*");
}

#[tokio::test]
async fn introspects_schema_counts_databases_and_stats() {
    let (port, _) = fake_redis(&sample(), &[]).await;
    let mut opts = options(port);
    opts.database = Some("3".into());
    let p = DRIVER.connect(&opts, &ctx()).await.unwrap();

    let schema = serde_json::to_value(p.schema(None).await.unwrap().tables).unwrap();
    let tables: Vec<(Value, Value)> =
        schema.as_array().unwrap().iter().map(|t| (t["name"].clone(), t["comment"].clone())).collect();
    assert_eq!(
        tables,
        [(json!("*"), json!("5 clés")), (json!("queue:*"), json!("1 clés")), (json!("user:*"), json!("3 clés"))]
    );
    assert_eq!(schema[0]["columns"][0], json!({ "name": "key", "dataType": "string", "nullable": false, "primaryKey": true }));

    assert_eq!(p.table_count("*", None).await.unwrap(), 5.0);
    assert_eq!(p.table_count("user:*", None).await.unwrap(), 3.0);
    assert_eq!(p.list_databases(Some("ignored")).await.unwrap(), ["0", "3", "5"]);
    assert_eq!(
        serde_json::to_string(&p.stats(None).await.unwrap()).unwrap(),
        r#"{"version":"Redis 7.2.4","encoding":null,"timezone":null,"sizeBytes":2097152,"sizePretty":"2.0 MB"}"#
    );
}

#[derive(Default)]
struct Collect(Vec<(usize, Option<ExecutionResult>)>);

#[async_trait]
impl BatchHooks for Collect {
    async fn on_start(&mut self, index: usize) {
        self.0.push((index, None));
    }
    async fn on_result(&mut self, index: usize, result: ExecutionResult) {
        self.0.push((index, Some(result)));
    }
}

#[tokio::test]
async fn runs_session_commands_and_batches_on_a_dedicated_connection() {
    let (port, state) = fake_redis(&sample(), &[]).await;
    let p = pool(port).await;
    let before = state.lock().unwrap().connections;
    p.run_statement(&st("SELECT 2"), &run(100, 0, vec![])).await.unwrap();
    assert_eq!(state.lock().unwrap().connections, before + 1);

    let mut hooks = Collect::default();
    let batch = [st("MULTI"), st("SET a 1"), st("EXEC")];
    p.run_batch(&batch, &BatchOptions { limit: 100, target: None }, &mut hooks).await.unwrap();
    assert_eq!(state.lock().unwrap().connections, before + 2);
    let order: Vec<(usize, bool)> = hooks.0.iter().map(|(i, r)| (*i, r.is_some())).collect();
    assert_eq!(order, [(0, false), (0, true), (1, false), (1, true), (2, false), (2, true)]);
    let exec = hooks.0[5].1.as_ref().unwrap();
    // A nested error reply is an ErrorReply object: `{}` once serialized.
    assert_eq!(rows(exec), json!([{ "index": 0, "value": "OK" }, { "index": 1, "value": {} }]));
    assert_eq!(exec.row_count, 2);
}

#[tokio::test]
async fn closed_client_and_unreachable_server() {
    let (port, _) = fake_redis(&sample(), &[]).await;
    let p = pool(port).await;
    p.close().await;
    assert_eq!(p.ping(None).await.unwrap_err().message, "The client is closed");

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead = listener.local_addr().unwrap().port();
    drop(listener);
    let err = DRIVER.connect(&options(dead), &ctx()).await.err().unwrap();
    assert_eq!(err.message, "Redis injoignable");
}

// ─── Real server ─────────────────────────────────────────────────────────────

fn real_options() -> Option<PoolOptions> {
    let raw = std::env::var("DBLUMI_TEST_REDIS_URL").ok().filter(|s| !s.is_empty())?;
    let url = url::Url::parse(&raw).expect("DBLUMI_TEST_REDIS_URL");
    let mut o = PoolOptions::new(DbDriver::Redis);
    o.host = url.host_str().map(str::to_string);
    o.port = url.port().map(i64::from);
    o.username = Some(url.username().to_string());
    o.password = Some(url.password().unwrap_or_default().to_string());
    o.database = Some(url.path().trim_start_matches('/').to_string());
    o.ssl = url.scheme() == "rediss";
    Some(o)
}

#[tokio::test]
async fn real_server_round_trip() {
    let Some(opts) = real_options() else { return };
    let p = DRIVER.connect(&opts, &ctx()).await.unwrap();
    let prefix = format!("dblumi-test:{}:", std::process::id());
    let exec = |cmd: String| {
        let p = p.clone();
        async move { p.run_statement(&DRIVER.prepare(&cmd).unwrap().0, &run(10_000, 0, vec![])).await.unwrap() }
    };
    exec(format!("SET {prefix}s \"Ada Lovelace\" EX 120")).await;
    exec(format!("HSET {prefix}h name Grace")).await;
    exec(format!("RPUSH {prefix}l a b c")).await;
    exec(format!("ZADD {prefix}z 1 ada 2.5 linus")).await;

    let r = exec(format!("SCAN 0 MATCH {prefix}*")).await;
    assert_eq!(r.total, Some(4));
    let h = exec(format!("HGETALL {prefix}h")).await;
    assert_eq!(rows(&h), json!([{ "field": "name", "value": "Grace" }]));
    let z = exec(format!("ZRANGE {prefix}z 0 -1 WITHSCORES")).await;
    assert_eq!(rows(&z), json!([{ "member": "ada", "score": "1" }, { "member": "linus", "score": "2.5" }]));
    let dump = p.dump_table(&format!("{prefix}*"), true, None).await.unwrap();
    assert!(dump.contains(&format!("SET {prefix}s \"Ada Lovelace\"")), "{dump}");
    assert!(dump.contains(&format!("RPUSH {prefix}l a b c")), "{dump}");
    assert_eq!(p.table_count(&format!("{prefix}*"), None).await.unwrap(), 4.0);
    assert!(p.stats(None).await.unwrap()["version"].as_str().unwrap().starts_with("Redis "));
    p.schema(None).await.unwrap();
    p.list_databases(None).await.unwrap();

    let deleted = exec(format!("DEL {prefix}s {prefix}h {prefix}l {prefix}z")).await;
    assert_eq!(deleted.row_count, 4);
    p.close().await;
}
