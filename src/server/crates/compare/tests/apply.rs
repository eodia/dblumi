//! `/api/v1/compare/apply` on SQLite files: transactions, dry runs, sequential
//! runs, read-only access and production confirmation.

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

struct Ctx {
    app: Router,
    state: AppState,
    dir: PathBuf,
    token: String,
    pools: Vec<String>,
}

async fn add_user(state: &AppState, email: &str, role: &str) -> (String, String) {
    let id = uuid::Uuid::new_v4().to_string();
    let (uid, mail, role_s) = (id.clone(), email.to_string(), role.to_string());
    state
        .db
        .call(move |c| {
            c.execute("INSERT INTO users (id, email, name, role) VALUES (?, ?, ?, ?)", params![uid.as_str(), mail.as_str(), "User", role_s.as_str()])?;
            dblumi_base::decide::grant_legacy_role(c, &uid, &role_s)
        })
        .await
        .unwrap();
    let token = jwt::sign(&state.config.jwt_secret, &id, email, Utc::now());
    (id, token)
}

async fn setup(name: &str) -> Ctx {
    let db = Db::open_test();
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("target")
        .join("compare-tests")
        .join(format!("apply-{name}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut config = Config::for_tests();
    config.database_path = dir.join("dblumi.db").to_string_lossy().to_string();
    config.sqlite_allowed_dir = None;
    let state = AppState::new(config, db);
    let app = dblumi_engine::routes().merge(dblumi_compare::routes()).with_state(state.clone());
    let (_, token) = add_user(&state, "t@example.com", "admin").await;
    Ctx { app, state, dir, token, pools: vec![] }
}

impl Ctx {
    async fn call_as(&self, token: &str, uri: &str, body: Value) -> (StatusCode, Value) {
        let req = Request::builder()
            .method(Method::POST)
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {token}"));
        let res = self.app.clone().oneshot(req.body(Body::from(body.to_string())).unwrap()).await.unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    async fn call(&self, uri: &str, body: Value) -> (StatusCode, Value) {
        self.call_as(&self.token, uri, body).await
    }

    fn file(&self, name: &str) -> String {
        self.dir.join(name).to_string_lossy().to_string()
    }

    async fn sqlite(&mut self, name: &str, sql: &str, extra: Value) -> String {
        let file = self.file(name);
        sqlite::open(&file).unwrap().execute(sql).unwrap();
        let mut body = json!({ "name": name, "driver": "sqlite", "filePath": file });
        if let (Some(b), Some(e)) = (body.as_object_mut(), extra.as_object()) {
            b.extend(e.clone());
        }
        let (status, res) = self.call("/api/v1/connections", body).await;
        assert_eq!(status, StatusCode::CREATED, "{res}");
        let id = res["connection"]["id"].as_str().unwrap().to_string();
        self.pools.push(id.clone());
        id
    }

    /// Tables of a file, read outside of the pools (released first).
    fn tables(&self, name: &str) -> Vec<String> {
        for id in &self.pools {
            dblumi_engine::release(id);
        }
        let conn = sqlite::open(self.file(name)).unwrap();
        let mut stmt = conn.prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name").unwrap();
        let mut out = vec![];
        while let Ok(sqlite::State::Row) = stmt.next() {
            out.push(stmt.read::<String, _>(0).unwrap());
        }
        out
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

fn body(id: &str, statements: &[&str], mode: &str) -> Value {
    json!({ "target": { "connectionId": id }, "statements": statements, "mode": mode })
}

const APPLY: &str = "/api/v1/compare/apply";

#[tokio::test]
async fn transaction_commits_or_rolls_back_everything() {
    let mut ctx = setup("tx").await;
    let id = ctx.sqlite("t.db", "CREATE TABLE a (id INTEGER PRIMARY KEY);", json!({})).await;

    let (status, res) = ctx.call(APPLY, body(&id, &["CREATE TABLE b (id INTEGER)", "INSERT INTO a (id) VALUES (1)"], "transaction")).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!((res["committed"].clone(), res["rolledBack"].clone(), res["transactional"].clone()), (json!(true), json!(false), json!(true)));
    assert_eq!(res["results"][1]["rowsAffected"], 1, "{res}");
    assert!(res.get("stoppedAt").is_none(), "{res}");
    assert_eq!(ctx.tables("t.db"), ["a", "b"]);

    let (status, res) = ctx
        .call(APPLY, body(&id, &["CREATE TABLE c (id INTEGER)", "INSERT INTO nope VALUES (1)", "CREATE TABLE d (id INTEGER)"], "transaction"))
        .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!((res["committed"].clone(), res["rolledBack"].clone(), res["stoppedAt"].clone()), (json!(false), json!(true), json!(1)));
    assert_eq!(res["results"].as_array().unwrap().len(), 2, "{res}");
    assert_eq!(res["results"][1]["ok"], false);
    assert!(res["results"][1]["error"].as_str().unwrap().contains("nope"), "{res}");
    assert_eq!(ctx.tables("t.db"), ["a", "b"]);
    ctx.finish().await;
}

#[tokio::test]
async fn dry_run_never_commits() {
    let mut ctx = setup("dry").await;
    let id = ctx.sqlite("t.db", "CREATE TABLE a (id INTEGER PRIMARY KEY);", json!({})).await;
    let (status, res) = ctx.call(APPLY, body(&id, &["CREATE TABLE b (id INTEGER)", "DROP TABLE a"], "dry_run")).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!((res["committed"].clone(), res["rolledBack"].clone(), res["mode"].clone()), (json!(false), json!(true), json!("dry_run")));
    assert!(res["results"].as_array().unwrap().iter().all(|r| r["ok"] == true), "{res}");
    assert_eq!(ctx.tables("t.db"), ["a"]);
    ctx.finish().await;
}

#[tokio::test]
async fn sequential_stops_at_the_error_and_keeps_what_ran() {
    let mut ctx = setup("seq").await;
    let id = ctx.sqlite("t.db", "CREATE TABLE a (id INTEGER PRIMARY KEY);", json!({})).await;
    let (status, res) =
        ctx.call(APPLY, body(&id, &["CREATE TABLE b (id INTEGER)", "CREATE TABLE a (id INTEGER)", "CREATE TABLE c (id INTEGER)"], "sequential")).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!((res["committed"].clone(), res["rolledBack"].clone(), res["stoppedAt"].clone()), (json!(true), json!(false), json!(1)));
    assert_eq!(res["transactional"], false);
    assert!(res["results"][1]["error"].as_str().unwrap().contains("already exists"), "{res}");
    assert_eq!(ctx.tables("t.db"), ["a", "b"]);
    ctx.finish().await;
}

#[tokio::test]
async fn read_only_access_is_refused() {
    let mut ctx = setup("ro").await;
    let id = ctx.sqlite("t.db", "CREATE TABLE a (id INTEGER PRIMARY KEY);", json!({})).await;
    let (viewer, token) = add_user(&ctx.state, "v@example.com", "viewer").await;
    let cid = id.clone();
    ctx.state
        .db
        .call(move |c| {
            c.batch("INSERT INTO groups (id, name, kind, created_at, updated_at) VALUES ('g1', 'Readers', 'custom', '', '')")?;
            c.execute("INSERT INTO user_groups (user_id, group_id) VALUES (?, 'g1')", params![viewer.as_str()])?;
            c.execute(
                "INSERT INTO data_permissions (id, group_id, connection_id, access, updated_at) VALUES ('d1', 'g1', ?, 'read', '')",
                params![cid.as_str()],
            )
        })
        .await
        .unwrap();
    let (status, res) = ctx.call_as(&token, APPLY, body(&id, &["CREATE TABLE b (id INTEGER)"], "transaction")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{res}");
    assert_eq!(ctx.tables("t.db"), ["a"]);
    ctx.finish().await;
}

#[tokio::test]
async fn production_requires_confirmation_and_bad_requests_fail() {
    let mut ctx = setup("prod").await;
    let id = ctx.sqlite("prod.db", "CREATE TABLE a (id INTEGER PRIMARY KEY);", json!({ "environment": "prod" })).await;
    let (status, res) = ctx.call(APPLY, body(&id, &["CREATE TABLE b (id INTEGER)"], "transaction")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{res}");
    let mut wrong = body(&id, &["CREATE TABLE b (id INTEGER)"], "transaction");
    wrong["confirm"] = json!("other");
    assert_eq!(ctx.call(APPLY, wrong).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(ctx.tables("prod.db"), ["a"]);
    let mut ok = body(&id, &["CREATE TABLE b (id INTEGER)"], "transaction");
    ok["confirm"] = json!("prod.db");
    let (status, res) = ctx.call(APPLY, ok).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(ctx.tables("prod.db"), ["a", "b"]);

    assert_eq!(ctx.call(APPLY, body(&id, &[], "transaction")).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(ctx.call(APPLY, body(&id, &["SELECT 1"], "commit")).await.0, StatusCode::BAD_REQUEST);
    let (status, _) = ctx.call(APPLY, body("00000000-0000-4000-8000-000000000000", &["SELECT 1"], "transaction")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    ctx.finish().await;
}
