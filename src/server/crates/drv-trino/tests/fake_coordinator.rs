//! Tests against a fake Trino coordinator (an axum server on an ephemeral port)
//! speaking the `/v1/statement` protocol.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::Response;
use axum::Router;
use dblumi_driver::{ConnectContext, DbDriver, Driver, DriverPool, PoolOptions, RunOptions, Statement};
use dblumi_drv_trino::{RunTrinoOptions, TrinoPool, DRIVER};
use serde_json::{json, Value};

#[derive(Clone)]
enum Script {
    /// Pages served by the successive `nextUri` GETs, with response headers
    /// sent on the last page.
    Pages(Vec<Value>, Vec<(&'static str, &'static str)>),
    /// The POST answers this HTTP status.
    Status(u16),
    /// The POST answers this non-JSON body.
    Raw(&'static str),
    /// Pages are served after this delay.
    Slow(Vec<Value>, Duration),
}

#[derive(Clone, Debug)]
struct Recorded {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: String,
}

struct Fake {
    base: String,
    /// Exact SQL first, then the first key the SQL starts with.
    scripts: Vec<(&'static str, Script)>,
    log: Mutex<Vec<Recorded>>,
    queries: Mutex<HashMap<String, Script>>,
}

impl Fake {
    fn script_for(&self, sql: &str) -> Option<Script> {
        self.scripts
            .iter()
            .find(|(k, _)| *k == sql)
            .or_else(|| self.scripts.iter().find(|(k, _)| sql.starts_with(k)))
            .map(|(_, s)| s.clone())
    }

    fn posts(&self) -> Vec<Recorded> {
        self.log.lock().unwrap().iter().filter(|r| r.method == "POST").cloned().collect()
    }

    fn deletes(&self) -> Vec<String> {
        self.log.lock().unwrap().iter().filter(|r| r.method == "DELETE").map(|r| r.path.clone()).collect()
    }
}

fn json_response(status: u16, body: String, headers: &[(&str, &str)]) -> Response {
    let mut b = Response::builder().status(status).header("content-type", "application/json");
    for (k, v) in headers {
        b = b.header(*k, *v);
    }
    b.body(Body::from(body)).unwrap()
}

async fn handler(State(fake): State<Arc<Fake>>, method: Method, uri: Uri, headers: HeaderMap, body: String) -> Response {
    let path = uri.path().to_string();
    fake.log.lock().unwrap().push(Recorded {
        method: method.to_string(),
        path: path.clone(),
        headers: headers
            .iter()
            .map(|(k, v)| (k.as_str().to_string(), v.to_str().unwrap_or_default().to_string()))
            .collect(),
        body: body.clone(),
    });

    if method == Method::POST && path == "/v1/statement" {
        let Some(script) = fake.script_for(&body) else {
            let page = json!({"id": "qerr", "error": {"message": format!("unknown query: {body}")}});
            return json_response(200, page.to_string(), &[]);
        };
        match script {
            Script::Status(s) => return json_response(s, String::new(), &[]),
            Script::Raw(s) => return json_response(200, s.to_string(), &[]),
            script => {
                let id = {
                    let mut q = fake.queries.lock().unwrap();
                    let id = format!("q{}", q.len() + 1);
                    q.insert(id.clone(), script);
                    id
                };
                let page = json!({
                    "id": id,
                    "nextUri": format!("{}/v1/statement/executing/{id}/0", fake.base),
                    "stats": {"state": "QUEUED"},
                });
                return json_response(200, page.to_string(), &[]);
            }
        }
    }

    if method == Method::GET {
        let parts: Vec<&str> = path.trim_start_matches("/v1/statement/executing/").split('/').collect();
        let (id, n) = (parts[0].to_string(), parts[1].parse::<usize>().unwrap());
        let script = fake.queries.lock().unwrap().get(&id).cloned().unwrap();
        let (pages, set, delay) = match script {
            Script::Pages(p, h) => (p, h, None),
            Script::Slow(p, d) => (p, vec![], Some(d)),
            _ => unreachable!(),
        };
        if let Some(d) = delay {
            tokio::time::sleep(d).await;
        }
        let mut page = pages[n].clone();
        page["id"] = json!(id);
        let last = n + 1 == pages.len();
        if !last {
            page["nextUri"] = json!(format!("{}/v1/statement/executing/{id}/{}", fake.base, n + 1));
        }
        return json_response(200, page.to_string(), if last { &set } else { &[] });
    }

    if method == Method::DELETE {
        return Response::builder().status(StatusCode::NO_CONTENT).body(Body::empty()).unwrap();
    }
    json_response(404, String::new(), &[])
}

/// axios only uses the proxy environment variables; keep loopback traffic direct.
fn no_proxy() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        for k in ["HTTP_PROXY", "http_proxy", "HTTPS_PROXY", "https_proxy"] {
            std::env::remove_var(k);
        }
    });
}

async fn start(scripts: Vec<(&'static str, Script)>) -> (Arc<Fake>, u16) {
    no_proxy();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let fake = Arc::new(Fake {
        base: format!("http://127.0.0.1:{port}"),
        scripts,
        log: Mutex::new(vec![]),
        queries: Mutex::new(HashMap::new()),
    });
    let app = Router::new().fallback(handler).with_state(fake.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (fake, port)
}

fn opts(port: u16, database: &str, password: &str) -> PoolOptions {
    PoolOptions {
        host: Some("127.0.0.1".into()),
        port: Some(i64::from(port)),
        database: Some(database.into()),
        username: Some("marc".into()),
        password: Some(password.into()),
        ..PoolOptions::new(DbDriver::Trino)
    }
}

async fn pool(port: u16, database: &str) -> Arc<dyn DriverPool> {
    DRIVER.connect(&opts(port, database, ""), &ConnectContext::default()).await.unwrap()
}

fn run_opts(limit: u32, offset: u64) -> RunOptions {
    RunOptions { limit, offset, sort: vec![], target: None }
}

fn sql(s: &str) -> Statement {
    Statement::Sql(s.into())
}

fn rows_json(rows: Vec<dblumi_driver::Row>) -> Value {
    Value::Array(rows.into_iter().map(Value::Object).collect())
}

#[tokio::test]
async fn select_follows_next_uri_and_skips_empty_pages() {
    let (fake, port) = start(vec![(
        "SELECT a, b FROM t\nOFFSET 10\nLIMIT 100",
        Script::Pages(
            vec![
                json!({"columns": [{"name": "a", "type": "bigint"}, {"name": "b", "type": "varchar(10)"}], "data": [[1, "x"]]}),
                json!({"data": []}),
                json!({"data": [[2, null], [3, {"k": [1, 2]}]]}),
                json!({"stats": {"state": "FINISHED"}}),
            ],
            vec![],
        ),
    )])
    .await;
    let pool = pool(port, "hive/sales").await;
    let r = pool.run_statement(&sql("SELECT a, b FROM t;"), &run_opts(100, 10)).await.unwrap();
    assert_eq!(
        serde_json::to_value(&r.columns).unwrap(),
        json!([{"name": "a", "dataType": "bigint"}, {"name": "b", "dataType": "varchar(10)"}])
    );
    assert_eq!(rows_json(r.rows), json!([{"a": 1, "b": "x"}, {"a": 2, "b": null}, {"a": 3, "b": {"k": [1, 2]}}]));
    assert_eq!(r.row_count, 3);

    let post = &fake.posts()[0];
    assert_eq!(post.body, "SELECT a, b FROM t\nOFFSET 10\nLIMIT 100");
    assert_eq!(post.headers["x-trino-user"], "marc");
    assert_eq!(post.headers["x-trino-source"], "dblumi");
    assert_eq!(post.headers["x-trino-catalog"], "hive");
    assert_eq!(post.headers["x-trino-schema"], "sales");
    assert!(!post.headers.contains_key("authorization"));
    // POST, then the four pages.
    assert_eq!(fake.log.lock().unwrap().len(), 5);
}

#[tokio::test]
async fn duplicate_names_overwrite_and_missing_columns_are_positional() {
    let (_fake, port) = start(vec![
        (
            "SELECT 1 AS a, 2 AS a",
            Script::Pages(
                vec![json!({"columns": [{"name": "a", "type": "integer"}, {"name": "a", "type": "integer"}], "data": [[1, 2]]})],
                vec![],
            ),
        ),
        ("VALUES 1", Script::Pages(vec![json!({"data": [[1], [2, 3]]})], vec![])),
    ])
    .await;
    let pool = pool(port, "hive").await;
    let r = pool.run_statement(&sql("SELECT 1 AS a, 2 AS a"), &run_opts(10_000, 0)).await.unwrap();
    assert_eq!(rows_json(r.rows), json!([{"a": 2}]));
    let r = pool.run_statement(&sql("VALUES 1"), &run_opts(100, 0)).await.unwrap();
    assert_eq!(
        serde_json::to_value(&r.columns).unwrap(),
        json!([{"name": "_col0", "dataType": "unknown"}, {"name": "_col1", "dataType": "unknown"}])
    );
    assert_eq!(rows_json(r.rows), json!([{"_col0": 1, "_col1": null}, {"_col0": 2, "_col1": 3}]));
}

#[tokio::test]
async fn dml_reports_update_count() {
    let (fake, port) = start(vec![(
        "INSERT INTO t VALUES (1), (2), (3)",
        Script::Pages(
            vec![
                json!({"updateType": "INSERT", "stats": {"state": "RUNNING"}}),
                json!({"updateType": "INSERT", "updateCount": 3, "stats": {"state": "FINISHED"}}),
            ],
            vec![],
        ),
    )])
    .await;
    let pool = pool(port, "hive/sales").await;
    let r = pool.run_statement(&sql("INSERT INTO t VALUES (1), (2), (3);;"), &run_opts(100, 0)).await.unwrap();
    assert!(r.columns.is_empty());
    assert_eq!(r.row_count, 3);
    assert_eq!(fake.posts()[0].body, "INSERT INTO t VALUES (1), (2), (3)");
}

#[tokio::test]
async fn sql_errors_arrive_with_http_200() {
    let (_fake, port) = start(vec![(
        "SELECT * FROM nope\nLIMIT 100",
        Script::Pages(
            vec![json!({
                "error": {"message": "line 1:15: Table 'hive.sales.nope' does not exist", "errorCode": 46, "errorName": "TABLE_NOT_FOUND", "errorType": "USER_ERROR"},
                "stats": {"state": "FAILED"}
            })],
            vec![],
        ),
    )])
    .await;
    let pool = pool(port, "hive/sales").await;
    let err = pool.run_statement(&sql("SELECT * FROM nope"), &run_opts(100, 0)).await.unwrap_err();
    assert_eq!(err.message, "line 1:15: Table 'hive.sales.nope' does not exist");
    assert_eq!(err.code, None);
}

#[tokio::test]
async fn basic_auth_and_http_errors() {
    let (fake, port) = start(vec![
        ("SELECT 1", Script::Status(401)),
        ("SELECT 2", Script::Status(502)),
        ("SELECT 3", Script::Raw("<html>proxy</html>")),
    ])
    .await;
    let pool = DRIVER.connect(&opts(port, "", "pwd"), &ConnectContext::default()).await.unwrap();
    let server = format!("http://127.0.0.1:{port}");
    let err = pool.run_statement(&sql("SELECT 1"), &run_opts(10_000, 0)).await.unwrap_err();
    assert_eq!(
        err.message,
        format!("Authentification refusée par le coordinateur Trino ({server}). Vérifiez l'utilisateur et le mot de passe.")
    );
    let post = &fake.posts()[0];
    assert_eq!(post.headers["authorization"], "Basic bWFyYzpwd2Q=");
    assert_eq!(post.headers["x-trino-user"], "marc");
    assert!(!post.headers.contains_key("x-trino-catalog"));

    let err = pool.run_statement(&sql("SELECT 2"), &run_opts(10_000, 0)).await.unwrap_err();
    assert_eq!(err.message, format!("Le serveur {server} a répondu HTTP 502. Vérifiez l'URL et le port du coordinateur Trino."));
    let err = pool.run_statement(&sql("SELECT 3"), &run_opts(10_000, 0)).await.unwrap_err();
    assert_eq!(err.message, "Réponse inattendue du coordinateur Trino (payload /v1/statement invalide).");
}

#[tokio::test]
async fn connection_refused() {
    no_proxy();
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let pool = pool(port, "hive").await;
    let err = pool.run_statement(&sql("SELECT 1"), &run_opts(100, 0)).await.unwrap_err();
    assert_eq!(
        err.message,
        format!("Connexion refusée par http://127.0.0.1:{port}. Vérifiez que le coordinateur Trino est démarré et que le port est correct.")
    );
}

#[tokio::test]
async fn deadline_cancels_the_query() {
    let (fake, port) =
        start(vec![("SELECT slow", Script::Slow(vec![json!({"data": [[1]]})], Duration::from_secs(5)))]).await;
    let pool = pool(port, "hive").await;
    let trino = pool.as_any().downcast_ref::<TrinoPool>().unwrap();
    let err = trino.run("SELECT slow", None, RunTrinoOptions { timeout_ms: Some(200), max_rows: None }).await.unwrap_err();
    assert_eq!(err.message, "Délai dépassé (200 ms) en attendant le coordinateur Trino.");
    assert_eq!(fake.deletes(), vec!["/v1/query/q1".to_string()]);
}

#[tokio::test]
async fn max_rows_truncates_and_cancels() {
    let (fake, port) = start(vec![(
        "SELECT * FROM big",
        Script::Pages(
            vec![json!({"columns": [{"name": "n", "type": "integer"}], "data": [[1], [2]]}), json!({"data": [[3]]}), json!({})],
            vec![],
        ),
    )])
    .await;
    let pool = pool(port, "hive").await;
    let trino = pool.as_any().downcast_ref::<TrinoPool>().unwrap();
    let r = trino.run("SELECT * FROM big", None, RunTrinoOptions { timeout_ms: None, max_rows: Some(2) }).await.unwrap();
    assert!(r.truncated);
    assert_eq!(r.data, vec![vec![json!(1)], vec![json!(2)]]);
    assert_eq!(fake.deletes(), vec!["/v1/query/q1".to_string()]);
}

#[tokio::test]
async fn use_does_not_rebind_the_shared_client() {
    let (fake, port) = start(vec![
        (
            "USE other.s",
            Script::Pages(
                vec![json!({"updateType": "USE"})],
                vec![("X-Trino-Set-Catalog", "other"), ("X-Trino-Set-Schema", "s")],
            ),
        ),
        (
            "SELECT 1",
            Script::Pages(vec![json!({"columns": [{"name": "_col0", "type": "integer"}], "data": [[1]]})], vec![]),
        ),
    ])
    .await;
    let pool = pool(port, "hive/sales").await;
    pool.run_statement(&sql("USE other.s"), &run_opts(100, 0)).await.unwrap();
    let trino = pool.as_any().downcast_ref::<TrinoPool>().unwrap();
    assert_eq!(trino.client().instance_headers()["X-Trino-Catalog"], "other");
    pool.run_statement(&sql("SELECT 1"), &run_opts(10_000, 0)).await.unwrap();
    let post = &fake.posts()[1];
    assert_eq!(post.headers["x-trino-catalog"], "hive");
    assert_eq!(post.headers["x-trino-schema"], "sales");
}

fn rows(data: Value) -> Script {
    Script::Pages(vec![json!({"columns": [{"name": "c", "type": "varchar"}], "data": data})], vec![])
}

#[tokio::test]
async fn schema_of_a_catalog() {
    let (fake, port) = start(vec![
        ("SHOW SCHEMAS FROM \"hive\"", rows(json!([["default"], ["information_schema"], ["sales"]]))),
        (
            "SELECT table_schema || '.' || table_name AS table_name, table_type",
            Script::Pages(
                vec![json!({
                    "columns": [{"name": "table_name", "type": "varchar"}, {"name": "table_type", "type": "varchar"}],
                    "data": [["default.orders", "BASE TABLE"], ["sales.v", "VIEW"]]
                })],
                vec![],
            ),
        ),
        (
            "SELECT table_schema || '.' || table_name AS table_name, column_name",
            Script::Pages(
                vec![json!({
                    "columns": [
                        {"name": "table_name", "type": "varchar"}, {"name": "column_name", "type": "varchar"},
                        {"name": "data_type", "type": "varchar"}, {"name": "is_nullable", "type": "varchar"}
                    ],
                    "data": [
                        ["default.orders", "id", "bigint", "NO"],
                        ["default.orders", "id", "bigint", "NO"],
                        ["default.orders", "name", "varchar", "YES"]
                    ]
                })],
                vec![],
            ),
        ),
    ])
    .await;
    let pool = pool(port, "hive").await;
    let schema = pool.schema(Some("hive")).await.unwrap();
    assert_eq!(
        serde_json::to_value(&schema).unwrap(),
        json!({
            "tables": [
                {"name": "default.orders", "type": "table", "comment": "", "columns": [
                    {"name": "id", "dataType": "bigint", "nullable": false, "primaryKey": false},
                    {"name": "name", "dataType": "varchar", "nullable": true, "primaryKey": false}
                ], "indexes": [], "foreignKeys": []},
                {"name": "sales.v", "type": "view", "comment": "", "columns": [], "indexes": [], "foreignKeys": []}
            ],
            "functions": []
        })
    );
    assert_eq!(
        fake.posts()[1].body,
        "SELECT table_schema || '.' || table_name AS table_name, table_type\n     FROM \"hive\".information_schema.tables\n     WHERE table_schema IN ('default', 'sales')\n     ORDER BY 1"
    );
}

#[tokio::test]
async fn schema_errors_and_column_fallback() {
    let (_fake, port) = start(vec![
        ("SHOW SCHEMAS FROM \"hive\"", rows(json!([["sales"]]))),
        ("SELECT table_name AS table_name, table_type", rows(json!([]))),
        ("SELECT table_name AS table_name, column_name", Script::Status(500)),
    ])
    .await;
    let pool = pool(port, "").await;
    let err = pool.schema(None).await.unwrap_err();
    assert_eq!(err.message, "Aucun catalogue Trino défini : renseignez le champ Catalogue (ex. hive ou hive/default).");
    let err = pool.schema(Some("hive/nope")).await.unwrap_err();
    assert_eq!(
        err.message,
        "Schéma 'nope' introuvable dans le catalogue 'hive' : corrigez le champ Catalogue de la connexion."
    );
    // A known but empty schema; the failing column query is not an error.
    assert!(pool.schema(Some("hive/sales")).await.unwrap().tables.is_empty());
}

#[tokio::test]
async fn databases_stats_count_and_ping() {
    let (fake, port) = start(vec![
        ("SHOW CATALOGS", rows(json!([["hive"], ["system"]]))),
        (
            "SELECT schema_name FROM \"hive\".information_schema.schemata ORDER BY 1",
            rows(json!([["default"], ["information_schema"], [""]])),
        ),
        ("SELECT version()", rows(json!([["470"]]))),
        (
            "SELECT COUNT(*) AS c FROM \"sales\".\"orders\"",
            Script::Pages(vec![json!({"columns": [{"name": "c", "type": "bigint"}], "data": [[42]]})], vec![]),
        ),
        ("SELECT 1", rows(json!([[1]]))),
        ("SHOW SCHEMAS FROM \"hive\"", rows(json!([["Sales"]]))),
    ])
    .await;
    let pool = pool(port, "").await;
    assert_eq!(pool.list_databases(None).await.unwrap(), vec!["hive", "system"]);
    assert_eq!(pool.list_databases(Some("hive/sales")).await.unwrap(), vec!["hive/default"]);
    assert_eq!(
        pool.stats(None).await.unwrap(),
        json!({"version": "Trino 470", "encoding": "UTF-8", "timezone": null, "sizePretty": null, "sizeBytes": null})
    );
    assert_eq!(pool.table_count("sales.orders", Some("hive/x")).await.unwrap(), 42.0);
    let count_post = fake.posts().into_iter().find(|p| p.body.starts_with("SELECT COUNT")).unwrap();
    assert_eq!(count_post.headers["x-trino-catalog"], "hive");
    assert_eq!(count_post.headers["x-trino-schema"], "x");

    pool.ping(Some("hive/sales")).await.unwrap();
    let err = pool.ping(Some("hive/nope")).await.unwrap_err();
    assert_eq!(err.message, "Schéma 'nope' introuvable dans le catalogue 'hive'.");
}

#[tokio::test]
async fn dump_table() {
    let (_fake, port) = start(vec![
        ("SHOW CREATE TABLE \"s\".\"t\"", rows(json!([["CREATE TABLE hive.s.t (\n   id bigint\n)"]]))),
        (
            "SELECT * FROM \"s\".\"t\"",
            Script::Pages(
                vec![json!({
                    "columns": [{"name": "id", "type": "bigint"}, {"name": "v", "type": "varchar"}],
                    "data": [[1, "it's"], [2.5, null], [true, {"a": 1}]]
                })],
                vec![],
            ),
        ),
    ])
    .await;
    let pool = pool(port, "hive").await;
    let out = pool.dump_table("s.t", true, None).await.unwrap();
    assert_eq!(
        out,
        "-- Table: s.t\nCREATE TABLE hive.s.t (\n   id bigint\n);\n\
         INSERT INTO \"s\".\"t\" (\"id\", \"v\") VALUES (1, 'it''s');\n\
         INSERT INTO \"s\".\"t\" (\"id\", \"v\") VALUES (2.5, NULL);\n\
         INSERT INTO \"s\".\"t\" (\"id\", \"v\") VALUES (TRUE, '{\"a\":1}');"
    );
    assert_eq!(
        pool.dump_table("s.t", false, None).await.unwrap(),
        "-- Table: s.t\nCREATE TABLE hive.s.t (\n   id bigint\n);"
    );
}
