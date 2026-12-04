//! End-to-end tests of `/api/v1/import` and `/api/v1/sync`: validation and
//! refusals on SQLite (no import wizard, no sync), the full flows on
//! PostgreSQL when `DBLUMI_TEST_PG_URL` is set
//! (`postgres://user:pass@host:5432/db`).

use std::path::PathBuf;

use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
    Router,
};
use chrono::Utc;
use dblumi_base::{config::Config, db::Db, jwt, params, AppState};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

const UNKNOWN: &str = "00000000-0000-4000-8000-000000000000";

struct Ctx {
    app: Router,
    dir: PathBuf,
    token: String,
    pools: Vec<String>,
}

async fn setup(name: &str) -> Ctx {
    let db = Db::open_test();
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("target")
        .join("transfer-tests")
        .join(format!("{name}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut config = Config::for_tests();
    config.database_path = dir.join("dblumi.db").to_string_lossy().to_string();
    config.sqlite_allowed_dir = None;
    let state = AppState::new(config, db);
    let app = dblumi_engine::routes().merge(dblumi_transfer::routes()).with_state(state.clone());

    let id = uuid::Uuid::new_v4().to_string();
    let uid = id.clone();
    state
        .db
        .call(move |c| {
            c.execute(
                "INSERT INTO users (id, email, name, role) VALUES (?, ?, ?, ?)",
                params![uid.as_str(), "t@example.com", "User", "admin"],
            )?;
            dblumi_base::decide::grant_legacy_role(c, &uid, "admin")
        })
        .await
        .unwrap();
    let token = jwt::sign(&state.config.jwt_secret, &id, "t@example.com", Utc::now());
    Ctx { app, dir, token, pools: vec![] }
}

impl Ctx {
    async fn raw(&self, uri: &str, token: Option<&str>, body: Value) -> (StatusCode, String) {
        let mut req = Request::builder().method(Method::POST).uri(uri).header(header::CONTENT_TYPE, "application/json");
        if let Some(token) = token {
            req = req.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        let res = self.app.clone().oneshot(req.body(Body::from(body.to_string())).unwrap()).await.unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8_lossy(&bytes).to_string())
    }

    async fn call(&self, uri: &str, body: Value) -> (StatusCode, Value) {
        let (status, text) = self.raw(uri, Some(&self.token), body).await;
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    /// The `(event, data)` pairs of an SSE response.
    async fn events(&self, uri: &str, body: Value) -> Vec<(String, Value)> {
        let (status, text) = self.raw(uri, Some(&self.token), body).await;
        assert_eq!(status, StatusCode::OK, "{text}");
        text.split("\n\n")
            .filter(|b| !b.trim().is_empty())
            .map(|block| {
                let mut event = String::new();
                let mut data = Value::Null;
                for line in block.lines() {
                    if let Some(e) = line.strip_prefix("event: ") {
                        event = e.to_string();
                    } else if let Some(d) = line.strip_prefix("data: ") {
                        data = serde_json::from_str(d).unwrap();
                    }
                }
                (event, data)
            })
            .collect()
    }

    async fn connection(&mut self, body: Value) -> String {
        let (status, res) = self.call("/api/v1/connections", body).await;
        assert_eq!(status, StatusCode::CREATED, "{res}");
        let id = res["connection"]["id"].as_str().unwrap().to_string();
        self.pools.push(id.clone());
        id
    }

    async fn sqlite_connection(&mut self) -> String {
        let file = self.dir.join("data.db").to_string_lossy().to_string();
        let conn = sqlite::open(&file).unwrap();
        conn.execute("CREATE TABLE IF NOT EXISTS items (id INTEGER PRIMARY KEY, name TEXT)").unwrap();
        drop(conn);
        self.connection(json!({ "name": "Local", "driver": "sqlite", "filePath": file })).await
    }

    async fn finish(self) {
        for id in &self.pools {
            dblumi_engine::release(id);
        }
        for _ in 0..20 {
            if std::fs::remove_dir_all(&self.dir).is_ok() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }
}

fn import_body(connection_id: &str) -> Value {
    json!({
        "connectionId": connection_id, "tableName": "people", "createTable": true,
        "columns": [{ "name": "id", "type": "integer" }], "rows": [[1], [2]],
    })
}

fn sync_body(source: &str, target: &str) -> Value {
    json!({ "sourceConnectionId": source, "targetConnectionId": target, "tables": [{ "source": "a", "target": "b" }] })
}

#[tokio::test]
async fn requires_authentication() {
    let ctx = setup("auth").await;
    let (status, _) = ctx.raw("/api/v1/import", None, import_body(UNKNOWN)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = ctx.raw("/api/v1/sync", None, sync_body(UNKNOWN, UNKNOWN)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    ctx.finish().await;
}

#[tokio::test]
async fn import_validation() {
    let ctx = setup("import-zod").await;
    let (status, body) = ctx
        .call(
            "/api/v1/import",
            json!({
                "connectionId": "nope", "tableName": "", "createTable": "yes", "ifExists": "merge",
                "columns": [{ "name": "a", "type": "json" }], "rows": [[1, {"x": 1}], "row"],
            }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["success"], json!(false));
    assert_eq!(body["error"]["name"], json!("ZodError"));
    let issues = body["error"]["issues"].as_array().unwrap();
    let paths: Vec<Value> = issues.iter().map(|i| i["path"].clone()).collect();
    assert_eq!(
        paths,
        [
            json!(["connectionId"]),
            json!(["tableName"]),
            json!(["createTable"]),
            json!(["ifExists"]),
            json!(["columns", 0, "type"]),
            json!(["rows", 0, 1]),
            json!(["rows", 1]),
        ]
    );
    assert_eq!(issues[0]["message"], json!("Invalid uuid"));
    assert_eq!(issues[1]["message"], json!("String must contain at least 1 character(s)"));
    assert_eq!(issues[2]["message"], json!("Expected boolean, received string"));
    assert_eq!(issues[3]["message"], json!("Invalid enum value. Expected 'error' | 'append' | 'replace', received 'merge'"));
    assert_eq!(issues[5]["code"], json!("invalid_union"));
    assert_eq!(issues[6]["message"], json!("Expected array, received string"));

    let empty = json!({ "connectionId": UNKNOWN, "tableName": "t", "createTable": false, "columns": [], "rows": [] });
    let (status, body) = ctx.call("/api/v1/import", empty).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["issues"][0]["message"], json!("Array must contain at least 1 element(s)"));
    ctx.finish().await;
}

#[tokio::test]
async fn sync_validation() {
    let ctx = setup("sync-zod").await;
    let (status, body) = ctx
        .call("/api/v1/sync", json!({ "sourceConnectionId": UNKNOWN, "tables": [{ "source": "" }], "includeData": 1 }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let paths: Vec<Value> = body["error"]["issues"].as_array().unwrap().iter().map(|i| i["path"].clone()).collect();
    assert_eq!(
        paths,
        [json!(["targetConnectionId"]), json!(["tables", 0, "source"]), json!(["tables", 0, "target"]), json!(["includeData"])]
    );
    assert_eq!(body["error"]["issues"][0]["message"], json!("Required"));
    ctx.finish().await;
}

#[tokio::test]
async fn unknown_connections() {
    let mut ctx = setup("unknown").await;
    let (status, body) = ctx.call("/api/v1/import", import_body(UNKNOWN)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, json!({ "type": "error", "message": "Connexion introuvable ou non autorisée." }));

    let (status, body) = ctx.call("/api/v1/sync", sync_body(UNKNOWN, UNKNOWN)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["message"], json!("Source connection not found."));

    let id = ctx.sqlite_connection().await;
    let (status, body) = ctx.call("/api/v1/sync", sync_body(&id, UNKNOWN)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["message"], json!("Target connection not found."));
    ctx.finish().await;
}

#[tokio::test]
async fn sqlite_is_refused() {
    let mut ctx = setup("sqlite").await;
    let id = ctx.sqlite_connection().await;
    let (status, body) = ctx.call("/api/v1/import", import_body(&id)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body, json!({ "type": "error", "message": "Import non supporté pour SQLite." }));

    let (status, body) = ctx.call("/api/v1/sync", sync_body(&id, &id)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body, json!({ "type": "error", "message": "Synchronisation non supportée pour SQLite." }));
    ctx.finish().await;
}

// ── PostgreSQL ───────────────────────────────

async fn pg_connection(ctx: &mut Ctx) -> Option<String> {
    let raw = std::env::var("DBLUMI_TEST_PG_URL").ok()?;
    let url = url::Url::parse(&raw).expect("DBLUMI_TEST_PG_URL");
    let body = json!({
        "name": "PG", "driver": "postgresql", "host": url.host_str().unwrap_or("localhost"),
        "port": url.port().unwrap_or(5432), "database": url.path().trim_start_matches('/'),
        "username": url.username(), "password": url.password().unwrap_or(""),
    });
    Some(ctx.connection(body).await)
}

async fn pg_run(ctx: &Ctx, id: &str, sql: &str) -> Vec<(String, Value)> {
    ctx.events("/api/v1/query", json!({ "connectionId": id, "sql": sql, "force": true })).await
}

async fn pg_scalar(ctx: &Ctx, id: &str, sql: &str) -> Value {
    let events = pg_run(ctx, id, sql).await;
    let rows = events.iter().find(|(e, _)| e == "rows").map(|(_, d)| d.clone()).unwrap_or(json!([]));
    rows[0].as_object().and_then(|r| r.values().next().cloned()).unwrap_or(Value::Null)
}

#[tokio::test]
async fn pg_import_and_sync() {
    let mut ctx = setup("pg").await;
    let Some(id) = pg_connection(&mut ctx).await else {
        eprintln!("DBLUMI_TEST_PG_URL not set: skipped");
        ctx.finish().await;
        return;
    };
    let suffix = uuid::Uuid::new_v4().simple().to_string()[..8].to_string();
    let (src, dst) = (format!("dblumi_imp_{suffix}"), format!("dblumi_sync_{suffix}"));

    let rows: Vec<Value> = (0..450).map(|i| json!([i, format!("n'{i}"), i % 2 == 0, "2024-01-02"])).collect();
    let body = json!({
        "connectionId": id, "tableName": src, "createTable": true, "ifExists": "replace",
        "columns": [
            { "name": "id", "type": "integer" }, { "name": "name", "type": "text" },
            { "name": "flag", "type": "boolean" }, { "name": "day", "type": "date" },
        ],
        "rows": rows,
    });
    let events = ctx.events("/api/v1/import", body.clone()).await;
    let phases: Vec<&str> = events.iter().map(|(_, d)| d["phase"].as_str().unwrap_or("")).collect();
    assert_eq!(phases, ["create", "insert", "insert", "insert", "done"], "{events:?}");
    assert_eq!(events[4].1, json!({ "phase": "done", "rowsInserted": 450, "totalRows": 450 }));
    let count = format!("SELECT count(*)::int AS n FROM \"{src}\" WHERE name LIKE 'n''%'");
    assert_eq!(pg_scalar(&ctx, &id, &count).await, json!(450));

    // 'error' mode on an existing table: the error event, nothing inserted.
    let mut again = body.clone();
    again["ifExists"] = json!("error");
    let events = ctx.events("/api/v1/import", again).await;
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0].0, "error");
    assert!(events[0].1["message"].as_str().unwrap().contains("already exists"), "{events:?}");

    // Same connection, same table: refused.
    let same = json!({ "sourceConnectionId": id, "targetConnectionId": id, "tables": [{ "source": src, "target": src }] });
    let (status, res) = ctx.call("/api/v1/sync", same).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(res["message"], json!("La source et la cible désignent la même table."));

    let sync = json!({ "sourceConnectionId": id, "targetConnectionId": id, "tables": [{ "source": src, "target": dst }] });
    let events = ctx.events("/api/v1/sync", sync).await;
    let phases: Vec<&str> = events.iter().map(|(_, d)| d["phase"].as_str().unwrap_or("")).collect();
    assert_eq!(phases, ["schema", "create", "insert", "insert", "insert", "table-done", "done"], "{events:?}");
    assert_eq!(events[5].1["table"], json!(format!("{src} → {dst}")));
    assert_eq!(events[5].1["rowsInserted"], json!(450));
    let flagged = format!("SELECT count(*)::int AS n FROM \"{dst}\" WHERE flag");
    assert_eq!(pg_scalar(&ctx, &id, &flagged).await, json!(225));

    for t in [&src, &dst] {
        pg_run(&ctx, &id, &format!("DROP TABLE IF EXISTS \"{t}\"")).await;
    }
    ctx.finish().await;
}

#[tokio::test]
async fn generates_and_inserts_rows_without_ai() {
    let mut ctx = setup("ai-generate").await;
    let file = ctx.dir.join("gen.db").to_string_lossy().to_string();
    let conn = sqlite::open(&file).unwrap();
    conn.execute(
        "CREATE TABLE countries (id INTEGER PRIMARY KEY, name TEXT);
         INSERT INTO countries (id, name) VALUES (10, 'France'), (20, 'Spain');
         CREATE TABLE people (id INTEGER PRIMARY KEY, email VARCHAR(60) NOT NULL UNIQUE,
           country_id INTEGER NOT NULL REFERENCES countries(id), born DATE, active BOOLEAN);
         INSERT INTO people (email, country_id) VALUES ('taken@example.com', 10);",
    )
    .unwrap();
    drop(conn);
    let id = ctx.connection(json!({ "name": "Gen", "driver": "sqlite", "filePath": file })).await;

    let (status, _) = ctx
        .call("/api/v1/transfer/ai-generate", json!({ "connectionId": id, "table": "people", "rowCount": 5000 }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = ctx
        .call("/api/v1/transfer/ai-generate", json!({ "connectionId": id, "table": "nope", "rowCount": 5 }))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let events = ctx
        .events("/api/v1/transfer/ai-generate", json!({ "connectionId": id, "table": "people", "rowCount": 40 }))
        .await;
    let (event, done) = events.last().unwrap();
    assert_eq!(event, "done", "{events:?}");
    assert_eq!(done["ai"], json!(false));
    assert_eq!(done["columns"], json!(["email", "country_id", "born", "active"]));
    let rows = done["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 40);
    assert!(rows.iter().all(|r| r[1] == json!(10) || r[1] == json!(20)));
    assert!(done["sql"].as_str().unwrap().starts_with("INSERT INTO \"people\" (\"email\", \"country_id\", \"born\", \"active\") VALUES"));

    let (status, res) = ctx
        .call(
            "/api/v1/transfer/ai-generate/insert",
            json!({ "connectionId": id, "table": "people", "columns": done["columns"], "rows": rows }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["inserted"], json!(40));

    // A duplicate of an existing unique value rolls the whole insert back.
    let (status, _) = ctx
        .call(
            "/api/v1/transfer/ai-generate/insert",
            json!({ "connectionId": id, "table": "people", "columns": ["email", "country_id"],
                    "rows": [["new@example.com", 10], ["taken@example.com", 10]] }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let conn = sqlite::open(&file).unwrap();
    let mut stmt = conn.prepare("SELECT COUNT(*) FROM people").unwrap();
    stmt.next().unwrap();
    assert_eq!(stmt.read::<i64, _>(0).unwrap(), 41);
    drop(stmt);
    drop(conn);
    ctx.finish().await;
}
