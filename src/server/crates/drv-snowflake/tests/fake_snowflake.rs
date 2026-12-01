//! The driver against a fake Snowflake endpoint (axum on an ephemeral port).

use std::collections::BTreeMap;
use std::io::Write;
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use dblumi_driver::{
    async_trait, BatchHooks, BatchOptions, DbDriver, DriverPool, DriverResult, ExecutionResult, PoolOptions, RunOptions,
    Statement,
};
use dblumi_drv_snowflake::SnowflakePool;
use serde_json::{json, Value};

#[derive(Default)]
struct Fake {
    logins: Vec<Value>,
    login_params: Vec<BTreeMap<String, String>>,
    queries: Vec<String>,
    deletes: usize,
    renewals: usize,
    expired_once: bool,
    tokens: usize,
}

type Shared = Arc<Mutex<Fake>>;
type AppState = (Shared, String);

fn ok(data: Value) -> Json<Value> {
    Json(json!({ "success": true, "code": null, "message": null, "data": data }))
}

fn fail(code: &str, message: &str) -> Json<Value> {
    Json(json!({ "success": false, "code": code, "message": message, "data": null }))
}

fn col(name: &str, ty: &str) -> Value {
    json!({ "name": name, "type": ty, "precision": 38, "scale": 0, "nullable": true })
}

fn params() -> Value {
    json!([
        { "name": "DATE_OUTPUT_FORMAT", "value": "YYYY-MM-DD" },
        { "name": "TIMESTAMP_OUTPUT_FORMAT", "value": "YYYY-MM-DD HH24:MI:SS.FF3 TZHTZM" },
        { "name": "TIMESTAMP_NTZ_OUTPUT_FORMAT", "value": "YYYY-MM-DD HH24:MI:SS.FF3" },
        { "name": "TIMEZONE", "value": "Europe/Paris" }
    ])
}

fn result(rowtype: Value, rowset: Value) -> Value {
    let n = rowset.as_array().map_or(0, Vec::len);
    json!({ "rowtype": rowtype, "rowset": rowset, "returned": n, "total": n, "parameters": params(),
            "version": 1, "statementTypeId": 4096, "queryResultFormat": "json" })
}

fn answer(sql: &str, base: &str) -> Json<Value> {
    match sql {
        "SELECT TYPES" => ok(result(
            json!([col("N", "fixed"), {"name": "PRICE", "type": "fixed", "precision": 10, "scale": 2},
                   col("D", "date"), {"name": "TS", "type": "timestamp_ntz", "scale": 3},
                   {"name": "LTZ", "type": "timestamp_ltz", "scale": 0},
                   col("V", "variant"), col("E", "variant"), col("B", "boolean"), col("S", "text"), col("BIN", "binary")]),
            json!([["42", "12.50", "19723", "1700000000.123", "1700000000", "{\"a\":[1,2]}", "", "1", "it's", "CAFE"],
                   [null, null, null, null, null, null, null, null, null, null]]),
        )),
        "SELECT * FROM BIG" => {
            let mut data = result(
                json!([col("ID", "fixed"), col("NAME", "text"), col("ID", "fixed")]),
                json!([["1", "a", "1"], ["2", "b", "2"]]),
            );
            data["returned"] = json!(6);
            data["chunks"] = json!([
                { "url": format!("{base}/chunks/1"), "rowCount": 2, "uncompressedSize": 40 },
                { "url": format!("{base}/chunks/2"), "rowCount": 2, "uncompressedSize": 40 }
            ]);
            data["qrmk"] = json!("qrmk-key");
            ok(data)
        }
        "SLOW" => Json(json!({ "success": true, "code": "333334", "message": "running",
                               "data": { "getResultUrl": "/queries/q1/result", "queryId": "q1" } })),
        "BAD" => fail("002003", "SQL compilation error:\nObject 'BAD' does not exist or not authorized."),
        "INSERT INTO T VALUES (1), (2), (3)" => {
            let mut data = result(json!([col("number of rows inserted", "fixed")]), json!([["3"]]));
            data["statementTypeId"] = json!(0x3100);
            ok(data)
        }
        "SELECT CURRENT_VERSION() AS V, CURRENT_WAREHOUSE() AS WH" => {
            ok(result(json!([col("V", "text"), col("WH", "text")]), json!([["8.40.1", null]])))
        }
        "SHOW SCHEMAS IN DATABASE ANALYTICS" => {
            ok(result(json!([col("name", "text")]), json!([["PUBLIC"], ["RAW"], ["INFORMATION_SCHEMA"]])))
        }
        "SHOW TABLES LIKE 'ORDERS' IN SCHEMA ANALYTICS.RAW" => ok(result(
            json!([col("name", "text"), col("rows", "fixed")]),
            json!([["ORDERS_X", "1"], ["ORDERS", "1234"]]),
        )),
        "SELECT GET_DDL('TABLE', 'ANALYTICS.RAW.ORDERS') AS DDL" => {
            ok(result(json!([col("DDL", "text")]), json!([["create or replace TABLE ORDERS (ID NUMBER);\n"]])))
        }
        "SELECT * FROM ANALYTICS.RAW.ORDERS" => ok(result(
            json!([col("ID", "fixed"), col("NOTE", "text"), col("D", "date")]),
            json!([["1", "o'k", "19723"], ["2", null, null]]),
        )),
        _ if sql.starts_with("USE ") => {
            ok(result(json!([col("status", "text")]), json!([["Statement executed successfully."]])))
        }
        _ => ok(result(json!([col("X", "fixed")]), json!([["1"]]))),
    }
}

fn authorized(fake: &Fake, headers: &HeaderMap) -> bool {
    let expected = format!("Snowflake Token=\"session-{}\"", fake.tokens);
    headers.get("authorization").and_then(|v| v.to_str().ok()).is_some_and(|v| v == expected)
}

async fn login(
    State(s): State<AppState>,
    Query(q): Query<BTreeMap<String, String>>,
    Json(body): Json<Value>,
) -> Json<Value> {
    let mut f = s.0.lock().unwrap();
    f.logins.push(body.clone());
    f.login_params.push(q);
    if body["data"]["PASSWORD"] != json!("secret") {
        return fail("390100", "Incorrect username or password was specified.");
    }
    f.tokens += 1;
    ok(json!({ "token": format!("session-{}", f.tokens), "masterToken": "master", "parameters": [] }))
}

async fn query(State(s): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let sql = body["sqlText"].as_str().unwrap_or_default().to_string();
    let mut f = s.0.lock().unwrap();
    if !authorized(&f, &headers) || body["parameters"]["QUERY_RESULT_FORMAT"] != json!("JSON") {
        return (StatusCode::UNAUTHORIZED, "no").into_response();
    }
    f.queries.push(sql.clone());
    if sql == "EXPIRE" && !f.expired_once {
        f.expired_once = true;
        return fail("390112", "Your session has expired. Please login again.").into_response();
    }
    answer(&sql, &s.1).into_response()
}

async fn renew(State(s): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Json<Value> {
    let mut f = s.0.lock().unwrap();
    if headers["authorization"] != "Snowflake Token=\"master\"" || body["requestType"] != json!("RENEW") {
        return fail("390100", "bad renew");
    }
    f.renewals += 1;
    f.tokens += 1;
    ok(json!({ "sessionToken": format!("session-{}", f.tokens) }))
}

async fn slow_result(State(s): State<AppState>, headers: HeaderMap) -> Response {
    if !authorized(&s.0.lock().unwrap(), &headers) {
        return (StatusCode::UNAUTHORIZED, "no").into_response();
    }
    ok(result(json!([col("DONE", "text")]), json!([["yes"]]))).into_response()
}

async fn chunk(Path(n): Path<u32>, headers: HeaderMap) -> Response {
    if headers.get("x-amz-server-side-encryption-customer-key").and_then(|v| v.to_str().ok()) != Some("qrmk-key") {
        return (StatusCode::FORBIDDEN, "missing key").into_response();
    }
    let (a, b) = (2 * n + 1, 2 * n + 2);
    let body = format!("[\"{a}\", \"r{a}\", \"{a}\"],\n[\"{b}\", \"r{b}\", \"{b}\"]");
    if n == 1 {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(body.as_bytes()).unwrap();
        Bytes::from(gz.finish().unwrap()).into_response()
    } else {
        body.into_response()
    }
}

async fn logout(State(s): State<AppState>, Query(q): Query<BTreeMap<String, String>>) -> Json<Value> {
    if q.get("delete").map(String::as_str) == Some("true") {
        s.0.lock().unwrap().deletes += 1;
    }
    ok(Value::Null)
}

async fn start() -> (Shared, String) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let shared: Shared = Arc::default();
    let app = Router::new()
        .route("/session/v1/login-request", post(login))
        .route("/session/token-request", post(renew))
        .route("/session", post(logout))
        .route("/queries/v1/query-request", post(query))
        .route("/queries/q1/result", get(slow_result))
        .route("/chunks/{n}", get(chunk))
        .with_state((shared.clone(), base.clone()));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (shared, base)
}

fn opts(password: &str) -> PoolOptions {
    let mut o = PoolOptions::new(DbDriver::Snowflake);
    o.host = Some("https://myorg-acc.snowflakecomputing.com".into());
    o.username = Some("svc".into());
    o.password = Some(password.into());
    o.database = Some("ANALYTICS/RAW".into());
    o.options = Some(BTreeMap::from([("warehouse".into(), "WH_XS".into()), ("role".into(), "ANALYST".into())]));
    o
}

async fn pool(password: &str) -> (Shared, SnowflakePool) {
    let (shared, base) = start().await;
    (shared, SnowflakePool::with_endpoint(opts(password), base).unwrap())
}

async fn exec(p: &SnowflakePool, sql: &str, limit: u32, offset: u64) -> DriverResult<ExecutionResult> {
    let run = RunOptions { limit, offset, sort: vec![], target: Some("ANALYTICS/RAW".into()) };
    p.run_statement(&Statement::Sql(sql.into()), &run).await
}

fn counts(shared: &Shared) -> (usize, usize) {
    let f = shared.lock().unwrap();
    (f.logins.len(), f.deletes)
}

#[tokio::test]
async fn logs_in_with_the_connection_settings_and_reuses_pooled_sessions() {
    let (shared, p) = pool("secret").await;
    exec(&p, "SELECT 1", 100, 0).await.unwrap();
    exec(&p, "SELECT 2", 100, 0).await.unwrap();
    {
        let f = shared.lock().unwrap();
        assert_eq!(f.logins.len(), 1);
        let data = &f.logins[0]["data"];
        assert_eq!(data["ACCOUNT_NAME"], json!("myorg-acc"));
        assert_eq!(data["LOGIN_NAME"], json!("svc"));
        assert_eq!(data["CLIENT_ENVIRONMENT"]["APPLICATION"], json!("dblumi"));
        let q = &f.login_params[0];
        assert_eq!(q.get("warehouse").map(String::as_str), Some("WH_XS"));
        assert_eq!(q.get("roleName").map(String::as_str), Some("ANALYST"));
        assert_eq!(q.get("databaseName").map(String::as_str), Some("ANALYTICS"));
        assert_eq!(q.get("schemaName").map(String::as_str), Some("RAW"));
    }
    p.close().await;
    assert_eq!(counts(&shared), (1, 1));
}

#[tokio::test]
async fn reports_login_failures_on_first_use() {
    let (_, p) = pool("wrong").await;
    let err = exec(&p, "SELECT 1", 100, 0).await.unwrap_err();
    assert_eq!(err.message, "Incorrect username or password was specified.");
    assert_eq!(err.code.as_deref(), Some("390100"));
}

#[tokio::test]
async fn converts_an_inline_rowset() {
    let (_, p) = pool("secret").await;
    let r = exec(&p, "SELECT TYPES", 100, 0).await.unwrap();
    assert_eq!(r.total, Some(2));
    assert_eq!(r.row_count, 2);
    let types: Vec<&str> = r.columns.iter().map(|c| c.data_type.as_str()).collect();
    assert_eq!(types[..4], ["NUMBER(38,0)", "NUMBER(10,2)", "DATE", "TIMESTAMP_NTZ"]);
    assert_eq!(types[8], "VARCHAR");
    assert_eq!(
        Value::Object(r.rows[0].clone()),
        json!({"N": 42, "PRICE": 12.5, "D": "2024-01-01", "TS": "2023-11-14 22:13:20.123",
               "LTZ": "2023-11-14 23:13:20.000 +0100", "V": {"a": [1, 2]}, "B": true, "S": "it's",
               "BIN": {"type": "Buffer", "data": [202, 254]}})
    );
    assert_eq!(r.rows[1].len(), 10);
    assert!(r.rows[1].values().all(Value::is_null));
}

#[tokio::test]
async fn pages_through_downloaded_chunks() {
    let (shared, p) = pool("secret").await;
    let r = exec(&p, "SELECT * FROM BIG", 4, 1).await.unwrap();
    assert_eq!(r.total, Some(6));
    let ids: Vec<Value> = r.rows.iter().map(|row| row["ID"].clone()).collect();
    assert_eq!(ids, vec![json!(2), json!(3), json!(4), json!(5)]);
    assert_eq!(r.rows[1]["NAME"], json!("r3"));
    assert_eq!(r.rows[1]["ID_2"], json!(3));
    assert_eq!(r.columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["ID", "NAME", "ID"]);
    assert_eq!(exec(&p, "SELECT * FROM BIG", 1000, 0).await.unwrap().rows.len(), 6);
    assert!(exec(&p, "SELECT * FROM BIG", 100, 6).await.unwrap().rows.is_empty());
    assert_eq!(shared.lock().unwrap().queries.len(), 3);
}

#[tokio::test]
async fn polls_running_queries_and_surfaces_errors() {
    let (_, p) = pool("secret").await;
    let r = exec(&p, "SLOW", 100, 0).await.unwrap();
    assert_eq!(r.rows[0]["DONE"], json!("yes"));
    let err = exec(&p, "BAD", 100, 0).await.unwrap_err();
    assert_eq!(err.code.as_deref(), Some("002003"));
    assert!(err.message.starts_with("SQL compilation error:"));
    let dml = exec(&p, "INSERT INTO T VALUES (1), (2), (3)", 100, 0).await.unwrap();
    assert_eq!(dml.row_count, 3);
}

#[tokio::test]
async fn renews_an_expired_session_token() {
    let (shared, p) = pool("secret").await;
    exec(&p, "EXPIRE", 100, 0).await.unwrap();
    let f = shared.lock().unwrap();
    assert_eq!(f.renewals, 1);
    assert_eq!(f.queries, vec!["EXPIRE", "EXPIRE"]);
}

#[derive(Default)]
struct Hooks(Vec<String>);

#[async_trait]
impl BatchHooks for Hooks {
    async fn on_start(&mut self, index: usize) {
        self.0.push(format!("start {index}"));
    }
    async fn on_result(&mut self, index: usize, result: ExecutionResult) {
        self.0.push(format!("result {index} {}", result.rows.len()));
    }
}

#[tokio::test]
async fn runs_session_changing_statements_and_batches_on_dedicated_sessions() {
    let (shared, p) = pool("secret").await;
    exec(&p, "USE SCHEMA PUBLIC", 100, 0).await.unwrap();
    assert_eq!(counts(&shared), (1, 1));

    let mut hooks = Hooks::default();
    let statements: Vec<Statement> =
        ["SELECT 1", "BAD", "SELECT 3"].iter().map(|s| Statement::Sql(s.to_string())).collect();
    let err = p.run_batch(&statements, &BatchOptions { limit: 100, target: None }, &mut hooks).await.unwrap_err();
    assert_eq!(err.code.as_deref(), Some("002003"));
    assert_eq!(hooks.0, ["start 0", "result 0 1", "start 1"]);
    assert_eq!(counts(&shared), (2, 2));
}

#[tokio::test]
async fn ping_checks_the_warehouse_and_the_schema() {
    let (_, p) = pool("secret").await;
    let err = p.ping(Some("ANALYTICS/RAW")).await.unwrap_err();
    assert_eq!(err.message, "Warehouse 'WH_XS' introuvable ou inaccessible avec ce rôle.");

    let (_, base) = start().await;
    let mut o = opts("secret");
    o.options = None;
    let p = SnowflakePool::with_endpoint(o, base).unwrap();
    p.ping(Some("ANALYTICS/RAW")).await.unwrap();
    let err = p.ping(Some("ANALYTICS/NOPE")).await.unwrap_err();
    assert_eq!(err.message, "Schéma 'NOPE' introuvable dans la base 'ANALYTICS'.");
    assert_eq!(p.list_databases(Some("ANALYTICS")).await.unwrap(), ["ANALYTICS/PUBLIC", "ANALYTICS/RAW"]);
}

#[tokio::test]
async fn counts_and_dumps_tables() {
    let (_, p) = pool("secret").await;
    assert_eq!(p.table_count("ORDERS", Some("ANALYTICS/RAW")).await.unwrap(), 1234.0);
    let dump = p.dump_table("ORDERS", true, Some("ANALYTICS/RAW")).await.unwrap();
    assert_eq!(
        dump,
        "-- Table: ANALYTICS.RAW.ORDERS\ncreate or replace TABLE ORDERS (ID NUMBER);\n\
         INSERT INTO ANALYTICS.RAW.ORDERS (\"ID\", \"NOTE\", \"D\") VALUES (1, 'o''k', '2024-01-01T00:00:00.000Z');\n\
         INSERT INTO ANALYTICS.RAW.ORDERS (\"ID\", \"NOTE\", \"D\") VALUES (2, NULL, NULL);"
    );
}
