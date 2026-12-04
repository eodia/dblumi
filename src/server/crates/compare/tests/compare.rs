//! End-to-end tests of `/api/v1/compare/schema` and `/api/v1/compare/data` on
//! two SQLite files: the generated scripts, run on the target, must leave
//! nothing to compare.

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
        .join("compare-tests")
        .join(format!("{name}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut config = Config::for_tests();
    config.database_path = dir.join("dblumi.db").to_string_lossy().to_string();
    config.sqlite_allowed_dir = None;
    let state = AppState::new(config, db);
    let app = dblumi_engine::routes().merge(dblumi_compare::routes()).with_state(state.clone());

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
    async fn call(&self, uri: &str, body: Value) -> (StatusCode, Value) {
        let req = Request::builder()
            .method(Method::POST)
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {}", self.token));
        let res = self.app.clone().oneshot(req.body(Body::from(body.to_string())).unwrap()).await.unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    fn file(&self, name: &str) -> String {
        self.dir.join(name).to_string_lossy().to_string()
    }

    /// A SQLite file built with `sql`, and its connection.
    async fn sqlite(&mut self, name: &str, sql: &str) -> String {
        let file = self.file(name);
        sqlite::open(&file).unwrap().execute(sql).unwrap();
        let (status, res) = self.call("/api/v1/connections", json!({ "name": name, "driver": "sqlite", "filePath": file })).await;
        assert_eq!(status, StatusCode::CREATED, "{res}");
        let id = res["connection"]["id"].as_str().unwrap().to_string();
        self.pools.push(id.clone());
        id
    }

    /// Runs a script on a file, outside of the pools (released first).
    fn run(&self, name: &str, script: &str) {
        for id in &self.pools {
            dblumi_engine::release(id);
        }
        sqlite::open(self.file(name)).unwrap().execute(script).unwrap_or_else(|e| panic!("{e}\n{script}"));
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

const SOURCE: &str = "
CREATE TABLE users (id INTEGER PRIMARY KEY AUTOINCREMENT, email TEXT NOT NULL, age INTEGER, status TEXT NOT NULL DEFAULT 'active');
CREATE UNIQUE INDEX users_email ON users (email);
CREATE TABLE orders (id INTEGER PRIMARY KEY, user_id INTEGER REFERENCES users (id) ON DELETE CASCADE, total REAL NOT NULL DEFAULT 0, UNIQUE (user_id, total));
CREATE INDEX orders_user ON orders (user_id);
CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT);
CREATE VIEW active_users AS SELECT id, email FROM users WHERE status = 'active';
INSERT INTO users (email, age) VALUES ('a@x', 30), ('b@x', 40), ('c@x', 50);
";

const TARGET: &str = "
CREATE TABLE users (id INTEGER PRIMARY KEY AUTOINCREMENT, email TEXT, legacy TEXT, status TEXT NOT NULL DEFAULT 'active');
CREATE INDEX users_legacy ON users (legacy);
CREATE TABLE notes (id INTEGER PRIMARY KEY);
CREATE TABLE old_stuff (id INTEGER PRIMARY KEY, v TEXT);
CREATE VIEW active_users AS SELECT id FROM users;
INSERT INTO users (email, legacy) VALUES ('a@x', 'l1'), ('old@x', 'l2');
";

fn side(id: &str) -> Value {
    json!({ "connectionId": id })
}

fn status_of<'a>(list: &'a Value, name: &str) -> &'a str {
    list.as_array().unwrap().iter().find(|t| t["name"] == name).unwrap_or_else(|| panic!("{name} missing in {list}"))["status"]
        .as_str()
        .unwrap()
}

#[tokio::test]
async fn schema_script_makes_the_target_match() {
    let mut ctx = setup("schema").await;
    let source = ctx.sqlite("source.db", SOURCE).await;
    let target = ctx.sqlite("target.db", TARGET).await;

    let (status, res) =
        ctx.call("/api/v1/compare/schema", json!({ "source": side(&source), "target": side(&target), "options": { "includeDrops": true } })).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    let diff = &res["diff"];
    assert_eq!(status_of(&diff["tables"], "users"), "modified");
    assert_eq!(status_of(&diff["tables"], "orders"), "added");
    assert_eq!(status_of(&diff["tables"], "notes"), "modified");
    assert_eq!(status_of(&diff["tables"], "old_stuff"), "removed");
    assert_eq!(status_of(&diff["views"], "active_users"), "modified");
    let users = diff["tables"].as_array().unwrap().iter().find(|t| t["name"] == "users").unwrap();
    assert_eq!(status_of(&users["columns"], "email"), "modified");
    assert_eq!(status_of(&users["columns"], "age"), "added");
    assert_eq!(status_of(&users["columns"], "legacy"), "removed");
    let script = res["script"].as_str().unwrap();
    assert!(script.contains("CREATE TABLE \"orders\""), "{script}");
    assert!(script.contains("DROP TABLE \"old_stuff\";"), "{script}");
    assert!(script.contains("ALTER TABLE \"notes\" ADD COLUMN \"body\" TEXT;"), "{script}");

    ctx.run("target.db", script);
    let (status, res) =
        ctx.call("/api/v1/compare/schema", json!({ "source": side(&source), "target": side(&target), "options": { "includeDrops": true } })).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["diff"]["summary"], json!({ "added": 0, "removed": 0, "modified": 0, "identical": 4 }), "{res}");
    assert!(res["script"].as_str().unwrap().contains("No difference"), "{res}");
    // The rows of the rebuilt table were kept.
    let conn = sqlite::open(ctx.file("target.db")).unwrap();
    let mut stmt = conn.prepare("SELECT COUNT(*) FROM users").unwrap();
    stmt.next().unwrap();
    assert_eq!(stmt.read::<i64, _>(0).unwrap(), 2);
    drop(stmt);
    drop(conn);
    ctx.finish().await;
}

#[tokio::test]
async fn schema_drops_are_commented_by_default() {
    let mut ctx = setup("nodrops").await;
    let source = ctx.sqlite("source.db", SOURCE).await;
    let target = ctx.sqlite("target.db", TARGET).await;
    let (status, res) = ctx.call("/api/v1/compare/schema", json!({ "source": side(&source), "target": side(&target) })).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    let script = res["script"].as_str().unwrap();
    assert!(script.contains("-- DROP TABLE \"old_stuff\";"), "{script}");
    // The target-only column survives the rebuild.
    assert!(script.contains("\"legacy\" TEXT"), "{script}");
    ctx.run("target.db", script);
    let (_, res) = ctx.call("/api/v1/compare/schema", json!({ "source": side(&source), "target": side(&target) })).await;
    assert_eq!(status_of(&res["diff"]["tables"], "old_stuff"), "removed");
    assert_eq!(status_of(&res["diff"]["tables"], "orders"), "identical");
    ctx.finish().await;
}

#[tokio::test]
async fn data_script_makes_the_rows_match() {
    let mut ctx = setup("data").await;
    let schema = "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT, price REAL, raw BLOB);
CREATE TABLE logs (msg TEXT);
CREATE TABLE pairs (a INTEGER, b TEXT, v TEXT, PRIMARY KEY (a, b));";
    let source = ctx
        .sqlite(
            "source.db",
            &format!(
                "{schema}
INSERT INTO items VALUES (1, 'one', 1.5, X'00ff'), (2, 'two', 2, NULL), (3, 'l''été', 3, NULL), (5, 'five', NULL, NULL);
INSERT INTO pairs VALUES (1, 'x', 'same'), (2, 'y', 'new');"
            ),
        )
        .await;
    let target = ctx
        .sqlite(
            "target.db",
            &format!(
                "{schema}
INSERT INTO items VALUES (1, 'one', 1.5, X'00ff'), (2, 'TWO', 2.5, NULL), (4, 'four', 4, NULL), (5, 'five', NULL, NULL);
INSERT INTO pairs VALUES (1, 'x', 'same'), (2, 'y', 'old');"
            ),
        )
        .await;
    let body = json!({ "source": side(&source), "target": side(&target), "tables": ["items", "logs", "pairs", "missing"] });
    let (status, res) = ctx.call("/api/v1/compare/data", body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    let items = &res["tables"][0];
    assert_eq!(items["status"], "compared", "{res}");
    assert_eq!((items["identical"].as_u64(), items["different"].as_u64()), (Some(2), Some(1)), "{items}");
    assert_eq!((items["onlyInSource"].as_u64(), items["onlyInTarget"].as_u64()), (Some(1), Some(1)), "{items}");
    assert_eq!(items["columnDifferences"], json!([{ "name": "name", "count": 1 }, { "name": "price", "count": 1 }]));
    assert_eq!(res["tables"][1]["status"], "error");
    assert_eq!(res["tables"][2]["different"], 1);
    assert_eq!(res["tables"][3]["status"], "error");
    let script = res["script"].as_str().unwrap();
    assert!(script.contains("DELETE FROM \"items\" WHERE \"id\" = 4;"), "{script}");
    assert!(script.contains("UPDATE \"items\" SET \"name\" = 'two', \"price\" = 2 WHERE \"id\" = 2;"), "{script}");
    assert!(script.contains("INSERT INTO \"items\" (\"id\", \"name\", \"price\", \"raw\") VALUES (3, 'l''été', 3, NULL);"), "{script}");
    assert!(script.contains("UPDATE \"pairs\" SET \"v\" = 'new' WHERE \"a\" = 2 AND \"b\" = 'y';"), "{script}");

    ctx.run("target.db", script);
    let (_, res) = ctx.call("/api/v1/compare/data", body).await;
    for i in [0, 2] {
        let t = &res["tables"][i];
        assert_eq!(t["identical"].as_u64().unwrap(), t["sourceRows"].as_u64().unwrap(), "{t}");
        assert_eq!(t["different"].as_u64().unwrap() + t["onlyInSource"].as_u64().unwrap() + t["onlyInTarget"].as_u64().unwrap(), 0, "{t}");
    }
    assert!(res["script"].as_str().unwrap().contains("No difference"));
    ctx.finish().await;
}

#[tokio::test]
async fn data_row_cap_truncates_and_keeps_only_updates() {
    let mut ctx = setup("cap").await;
    let source = ctx.sqlite("source.db", "CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT); INSERT INTO t VALUES (1,'a'),(2,'b'),(3,'c'),(4,'d');").await;
    let target = ctx.sqlite("target.db", "CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT); INSERT INTO t VALUES (1,'A'),(3,'c'),(4,'d');").await;
    let body = json!({ "source": side(&source), "target": side(&target), "tables": ["t"], "options": { "maxRows": 2, "chunkSize": 1 } });
    let (status, res) = ctx.call("/api/v1/compare/data", body).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    let t = &res["tables"][0];
    assert_eq!(t["truncated"], true, "{t}");
    assert_eq!(t["sourceRows"], 2);
    let script = res["script"].as_str().unwrap();
    assert!(script.contains("UPDATE \"t\" SET \"v\" = 'a' WHERE \"id\" = 1;"), "{script}");
    assert!(!script.contains("\nINSERT") && !script.contains("\nDELETE"), "{script}");
    ctx.finish().await;
}

#[tokio::test]
async fn checks_generated_columns_statements_and_objects_filter() {
    let mut ctx = setup("checks").await;
    let source = ctx
        .sqlite(
            "source.db",
            "CREATE TABLE lines (id INTEGER PRIMARY KEY, qty INTEGER NOT NULL CHECK (qty > 0), price REAL NOT NULL,
  total REAL GENERATED ALWAYS AS (qty * price) STORED, CONSTRAINT price_positive CHECK (price >= 0));
CREATE TABLE tags (id INTEGER PRIMARY KEY, label TEXT);",
        )
        .await;
    let target = ctx
        .sqlite("target.db", "CREATE TABLE lines (id INTEGER PRIMARY KEY, qty INTEGER NOT NULL, price REAL NOT NULL); INSERT INTO lines VALUES (1, 2, 3);")
        .await;
    let body = |objects: Value| json!({ "source": side(&source), "target": side(&target), "options": { "objects": objects } });

    let (status, res) = ctx.call("/api/v1/compare/schema", body(Value::Null)).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    let lines = res["diff"]["tables"].as_array().unwrap().iter().find(|t| t["name"] == "lines").unwrap();
    assert_eq!(status_of(&lines["checks"], "price_positive"), "added", "{lines}");
    assert_eq!(status_of(&lines["checks"], "CHECK (qty > 0)"), "added", "{lines}");
    assert_eq!(status_of(&lines["columns"], "total"), "added", "{lines}");
    let statements = res["statements"].as_array().unwrap();
    let rebuild: Vec<&Value> = statements.iter().filter(|s| s["kind"] == "rebuild_table").collect();
    assert!(!rebuild.is_empty() && rebuild.iter().all(|s| s["object"] == "main.lines"), "{res}");
    assert!(rebuild.iter().any(|s| s["risk"]["level"] == "danger"), "{res}");
    assert!(statements.iter().any(|s| s["kind"] == "create_table" && s["object"] == "main.tags"), "{res}");

    // Only the selected objects make it to the script.
    let (_, filtered) = ctx.call("/api/v1/compare/schema", body(json!(["tags"]))).await;
    let script = filtered["script"].as_str().unwrap();
    assert!(script.contains("CREATE TABLE \"tags\""), "{script}");
    assert!(!script.contains("lines"), "{script}");
    assert!(filtered["statements"].as_array().unwrap().iter().all(|s| s["object"] == "main.tags"), "{filtered}");

    ctx.run("target.db", res["script"].as_str().unwrap());
    let (_, res) = ctx.call("/api/v1/compare/schema", body(Value::Null)).await;
    assert_eq!(res["diff"]["summary"]["modified"], 0, "{res}");
    assert_eq!(res["diff"]["summary"]["added"], 0, "{res}");
    // The rebuilt table kept its row and computes the generated column.
    let conn = sqlite::open(ctx.file("target.db")).unwrap();
    let mut stmt = conn.prepare("SELECT total FROM lines WHERE id = 1").unwrap();
    stmt.next().unwrap();
    assert_eq!(stmt.read::<f64, _>(0).unwrap(), 6.0);
    drop(stmt);
    drop(conn);
    ctx.finish().await;
}

#[tokio::test]
async fn data_statements_follow_foreign_keys_and_batch_inserts() {
    let mut ctx = setup("fkdata").await;
    let schema = "CREATE TABLE parents (id INTEGER PRIMARY KEY, name TEXT);
CREATE TABLE children (id INTEGER PRIMARY KEY, parent_id INTEGER REFERENCES parents (id), v TEXT);";
    let source = ctx
        .sqlite("source.db", &format!("{schema}\nINSERT INTO parents VALUES (1, 'a'), (2, 'b'); INSERT INTO children VALUES (10, 1, 'x'), (11, 2, 'y');"))
        .await;
    let target = ctx.sqlite("target.db", &format!("{schema}\nINSERT INTO parents VALUES (3, 'c'); INSERT INTO children VALUES (12, 3, 'z');")).await;
    let body = json!({ "source": side(&source), "target": side(&target), "tables": ["children", "parents"] });
    let (status, res) = ctx.call("/api/v1/compare/data", body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    let order: Vec<(String, String)> = res["statements"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["kind"].as_str().unwrap().to_string(), s["object"].as_str().unwrap().to_string()))
        .collect();
    let pos = |kind: &str, object: &str| order.iter().position(|(k, o)| k == kind && o == object).unwrap_or_else(|| panic!("{kind} {object}: {order:?}"));
    assert!(pos("delete", "main.children") < pos("delete", "main.parents"), "{order:?}");
    assert!(pos("delete", "main.parents") < pos("insert", "main.parents"), "{order:?}");
    assert!(pos("insert", "main.parents") < pos("insert", "main.children"), "{order:?}");
    let script = res["script"].as_str().unwrap();
    assert!(script.contains("INSERT INTO \"parents\" (\"id\", \"name\") VALUES\n  (1, 'a'),\n  (2, 'b');"), "{script}");

    ctx.run("target.db", &format!("PRAGMA foreign_keys = ON;\n{script}"));
    let (_, res) = ctx.call("/api/v1/compare/data", body).await;
    assert!(res["script"].as_str().unwrap().contains("No difference"), "{res}");
    ctx.finish().await;
}

#[tokio::test]
async fn refuses_unknown_connections_and_bad_requests() {
    let mut ctx = setup("refusals").await;
    let source = ctx.sqlite("source.db", "CREATE TABLE t (id INTEGER PRIMARY KEY);").await;
    let (status, _) = ctx.call("/api/v1/compare/schema", json!({ "source": side(&source), "target": side(UNKNOWN) })).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = ctx.call("/api/v1/compare/schema", json!({ "source": side(&source) })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = ctx.call("/api/v1/compare/data", json!({ "source": side(&source), "target": side(&source), "tables": [] })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, res) = ctx.call("/api/v1/compare/schema", json!({ "source": side(&source), "target": side(&source) })).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["diff"]["summary"]["identical"], 1);
    ctx.finish().await;
}
