//! End-to-end tests of `/api/v1/tasks` and the worker on a SQLite connection.

use std::{path::PathBuf, time::Duration};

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
    admin: String,
    pools: Vec<String>,
}

async fn add_user(state: &AppState, email: &str, role: &str) -> (String, String) {
    let id = uuid::Uuid::new_v4().to_string();
    let (uid, mail, r) = (id.clone(), email.to_string(), role.to_string());
    state
        .db
        .call(move |c| {
            c.execute("INSERT INTO users (id, email, name, role) VALUES (?, ?, ?, ?)", params![uid.as_str(), mail.as_str(), "User", r.as_str()])?;
            dblumi_base::decide::grant_legacy_role(c, &uid, &r)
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
        .join("tasks-tests")
        .join(format!("{name}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut config = Config::for_tests();
    config.database_path = dir.join("dblumi.db").to_string_lossy().to_string();
    config.backup_dir = dir.join("backups").to_string_lossy().to_string();
    config.sqlite_allowed_dir = None;
    let state = AppState::new(config, db);
    let app = dblumi_engine::routes().merge(dblumi_tasks::routes()).merge(dblumi_api::routes()).with_state(state.clone());
    let (_, admin) = add_user(&state, "admin@example.com", "admin").await;
    Ctx { app, state, dir, admin, pools: vec![] }
}

impl Ctx {
    async fn raw(&self, method: Method, uri: &str, token: &str, body: Option<Value>) -> (StatusCode, Vec<u8>) {
        let req = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {token}"));
        let body = body.map(|b| Body::from(b.to_string())).unwrap_or_else(Body::empty);
        let res = self.app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
        let status = res.status();
        (status, res.into_body().collect().await.unwrap().to_bytes().to_vec())
    }

    async fn call(&self, method: Method, uri: &str, token: &str, body: Option<Value>) -> (StatusCode, Value) {
        let (status, bytes) = self.raw(method, uri, token, body).await;
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    /// A SQLite database with `items(id, name)` and three rows.
    async fn sqlite_connection(&mut self, token: &str) -> String {
        let file = self.dir.join(format!("data-{}.db", self.pools.len())).to_string_lossy().to_string();
        let conn = sqlite::open(&file).unwrap();
        conn.execute("CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT); INSERT INTO items (name) VALUES ('alpha'), ('beta'), ('gamma');")
            .unwrap();
        drop(conn);
        let (status, res) = self
            .call(Method::POST, "/api/v1/connections", token, Some(json!({ "name": "Local", "driver": "sqlite", "filePath": file })))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{res}");
        let id = res["connection"]["id"].as_str().unwrap().to_string();
        self.pools.push(id.clone());
        id
    }

    async fn create_task(&self, token: &str, body: Value) -> Value {
        let (status, res) = self.call(Method::POST, "/api/v1/tasks", token, Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{res}");
        res["task"].clone()
    }

    /// Run now, then wait for the run to end.
    async fn run(&self, token: &str, task_id: &str) -> Value {
        let (status, res) = self.call(Method::POST, &format!("/api/v1/tasks/{task_id}/run"), token, None).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{res}");
        self.wait_run(token, task_id, res["run"]["id"].as_str().unwrap()).await
    }

    async fn wait_run(&self, token: &str, task_id: &str, run_id: &str) -> Value {
        for _ in 0..200 {
            let (_, res) = self.call(Method::GET, &format!("/api/v1/tasks/{task_id}/runs"), token, None).await;
            let run = res["runs"].as_array().unwrap().iter().find(|r| r["id"] == run_id).cloned().unwrap();
            if run["status"] != "running" {
                // Retention is applied right after the run is recorded.
                tokio::time::sleep(Duration::from_millis(100)).await;
                return run;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("run {run_id} did not finish");
    }

    async fn finish(self) {
        for id in &self.pools {
            dblumi_engine::release(id);
        }
        for _ in 0..20 {
            if std::fs::remove_dir_all(&self.dir).is_ok() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

fn backup_body(connection_id: &str) -> Value {
    json!({
        "name": "Nightly backup", "kind": "backup", "connectionId": connection_id,
        "cron": "0 2 * * *", "timezone": "Europe/Paris", "retention": 2,
    })
}

fn backup_files(ctx: &Ctx, task_id: &str) -> Vec<String> {
    match std::fs::read_dir(PathBuf::from(&ctx.state.config.backup_dir).join(task_id)) {
        Ok(entries) => entries.map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect(),
        Err(_) => vec![],
    }
}

#[tokio::test]
async fn backup_run_download_and_retention() {
    let mut ctx = setup("backup").await;
    let admin = ctx.admin.clone();
    let conn = ctx.sqlite_connection(&admin).await;
    let task = ctx.create_task(&admin, backup_body(&conn)).await;
    let id = task["id"].as_str().unwrap().to_string();
    assert_eq!(task["enabled"], true);
    assert_eq!(task["timezone"], "Europe/Paris");
    let next = dblumi_base::time::parse(task["nextRunAt"].as_str().unwrap()).unwrap();
    assert!(next > Utc::now() && next < Utc::now() + chrono::Duration::days(1) + chrono::Duration::hours(1));

    let mut runs = vec![];
    for _ in 0..3 {
        let run = ctx.run(&admin, &id).await;
        assert_eq!(run["status"], "success", "{run}");
        runs.push(run);
    }
    // Retention 2: the oldest file is gone.
    assert_eq!(backup_files(&ctx, &id).len(), 2);
    let (_, res) = ctx.call(Method::GET, &format!("/api/v1/tasks/{id}/runs"), &admin, None).await;
    let listed = res["runs"].as_array().unwrap();
    assert_eq!(listed.len(), 3);
    assert!(listed[2]["fileName"].is_null());
    assert!(listed[0]["fileName"].as_str().unwrap().ends_with(".sql"));

    let last = runs[2]["id"].as_str().unwrap();
    let (status, bytes) = ctx.raw(Method::GET, &format!("/api/v1/tasks/runs/{last}/download"), &admin, None).await;
    assert_eq!(status, StatusCode::OK);
    let text = String::from_utf8(bytes).unwrap();
    assert!(text.contains("CREATE TABLE"), "{text}");
    assert!(text.contains("gamma"), "{text}");
    let first = runs[0]["id"].as_str().unwrap();
    let (status, _) = ctx.raw(Method::GET, &format!("/api/v1/tasks/runs/{first}/download"), &admin, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (_, res) = ctx.call(Method::GET, "/api/v1/tasks", &admin, None).await;
    assert_eq!(res["tasks"][0]["lastStatus"], "success");
    assert!(res["tasks"][0]["lastRunAt"].is_string());

    // Deleting the task removes its files.
    let (status, _) = ctx.raw(Method::DELETE, &format!("/api/v1/tasks/{id}"), &admin, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(backup_files(&ctx, &id).is_empty());
    ctx.finish().await;
}

#[tokio::test]
async fn compressed_backup_of_selected_tables() {
    use std::io::Read;
    let mut ctx = setup("gzip").await;
    let admin = ctx.admin.clone();
    let conn = ctx.sqlite_connection(&admin).await;
    let mut body = backup_body(&conn);
    body["options"] = json!({ "tables": ["items"], "includeData": false, "compress": true });
    let task = ctx.create_task(&admin, body).await;
    let id = task["id"].as_str().unwrap();
    let run = ctx.run(&admin, id).await;
    assert_eq!(run["status"], "success", "{run}");
    assert!(run["fileName"].as_str().unwrap().ends_with(".sql.gz"));
    let (status, bytes) = ctx.raw(Method::GET, &format!("/api/v1/tasks/runs/{}/download", run["id"].as_str().unwrap()), &admin, None).await;
    assert_eq!(status, StatusCode::OK);
    let mut text = String::new();
    flate2::read::GzDecoder::new(&bytes[..]).read_to_string(&mut text).unwrap();
    assert!(text.contains("CREATE TABLE"));
    assert!(!text.contains("gamma"), "no data: {text}");
    ctx.finish().await;
}

#[tokio::test]
async fn sql_script_task() {
    let mut ctx = setup("sql").await;
    let admin = ctx.admin.clone();
    let conn = ctx.sqlite_connection(&admin).await;
    let task = ctx
        .create_task(
            &admin,
            json!({ "name": "Purge", "kind": "sql", "connectionId": conn, "cron": "@hourly",
                    "options": { "sql": "INSERT INTO items (name) VALUES ('delta'); DELETE FROM items WHERE name = 'alpha';" } }),
        )
        .await;
    let id = task["id"].as_str().unwrap();
    let run = ctx.run(&admin, id).await;
    assert_eq!(run["status"], "success", "{run}");
    assert!(run["message"].as_str().unwrap().starts_with("2 statement(s)"), "{run}");
    assert!(run["fileName"].is_null());

    let mut bad = task.clone();
    bad["options"] = json!({ "sql": "SELEC nonsense" });
    let (status, _) = ctx.call(Method::PUT, &format!("/api/v1/tasks/{id}"), &admin, Some(bad)).await;
    assert_eq!(status, StatusCode::OK);
    let run = ctx.run(&admin, id).await;
    assert_eq!(run["status"], "error");
    assert!(run["message"].as_str().unwrap().contains("Statement 1 of 1"), "{run}");
    ctx.finish().await;
}

#[tokio::test]
async fn validation() {
    let mut ctx = setup("validation").await;
    let admin = ctx.admin.clone();
    let conn = ctx.sqlite_connection(&admin).await;
    for (patch, expected) in [
        (json!({ "cron": "61 * * * *" }), StatusCode::BAD_REQUEST),
        (json!({ "cron": "0 0 30 2 *" }), StatusCode::BAD_REQUEST),
        (json!({ "timezone": "Mars/Olympus" }), StatusCode::BAD_REQUEST),
        (json!({ "name": "" }), StatusCode::BAD_REQUEST),
        (json!({ "retention": 0 }), StatusCode::BAD_REQUEST),
        (json!({ "kind": "sql" }), StatusCode::BAD_REQUEST),
        (json!({ "connectionId": "00000000-0000-4000-8000-000000000000" }), StatusCode::NOT_FOUND),
    ] {
        let mut body = backup_body(&conn);
        for (k, v) in patch.as_object().unwrap() {
            body[k] = v.clone();
        }
        let (status, res) = ctx.call(Method::POST, "/api/v1/tasks", &admin, Some(body)).await;
        assert_eq!(status, expected, "{patch} → {res}");
    }
    let (status, res) = ctx
        .call(Method::POST, "/api/v1/tasks/schedule-preview", &admin, Some(json!({ "cron": "*/30 * * * *", "timezone": "UTC" })))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(res["nextRuns"].as_array().unwrap().len(), 5);
    ctx.finish().await;
}

#[tokio::test]
async fn administrators_only() {
    let mut ctx = setup("isolation").await;
    let admin = ctx.admin.clone();
    let (_, editor) = add_user(&ctx.state, "editor@example.com", "editor").await;
    let (_, viewer) = add_user(&ctx.state, "viewer@example.com", "viewer").await;
    let (_, admin2) = add_user(&ctx.state, "admin2@example.com", "admin").await;
    let conn = ctx.sqlite_connection(&admin).await;
    let task = ctx.create_task(&admin, backup_body(&conn)).await;
    let id = task["id"].as_str().unwrap();
    let run = ctx.run(&admin, id).await;
    let run_id = run["id"].as_str().unwrap();

    // Tasks run on the server: nobody but an administrator sees or schedules them.
    for token in [&editor, &viewer] {
        for (method, uri) in [
            (Method::GET, "/api/v1/tasks".to_string()),
            (Method::GET, format!("/api/v1/tasks/{id}")),
            (Method::GET, format!("/api/v1/tasks/{id}/runs")),
            (Method::POST, format!("/api/v1/tasks/{id}/run")),
            (Method::DELETE, format!("/api/v1/tasks/{id}")),
            (Method::GET, format!("/api/v1/tasks/runs/{run_id}/download")),
        ] {
            let (status, _) = ctx.raw(method.clone(), &uri, token, None).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
        }
        let (status, _) = ctx.call(Method::POST, "/api/v1/tasks", token, Some(backup_body(&conn))).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    // Every administrator sees every task, with its owner, and can download.
    let (_, res) = ctx.call(Method::GET, "/api/v1/tasks", &admin2, None).await;
    assert_eq!(res["tasks"][0]["id"], *id);
    assert_eq!(res["tasks"][0]["ownerEmail"], "admin@example.com");
    let (status, _) = ctx.raw(Method::GET, &format!("/api/v1/tasks/runs/{run_id}/download"), &admin2, None).await;
    assert_eq!(status, StatusCode::OK);
    ctx.finish().await;
}

#[tokio::test]
async fn an_owner_no_longer_admin_disables_the_task() {
    let mut ctx = setup("access").await;
    let admin = ctx.admin.clone();
    let (owner_id, owner) = add_user(&ctx.state, "owner@example.com", "admin").await;
    let conn = ctx.sqlite_connection(&owner).await;
    let task = ctx.create_task(&owner, backup_body(&conn)).await;
    let id = task["id"].as_str().unwrap();
    let u = owner_id.clone();
    ctx.state
        .db
        .call(move |db| db.execute("DELETE FROM user_groups WHERE user_id = ?", params![u]))
        .await
        .unwrap();
    let run = ctx.run(&admin, id).await;
    assert_eq!(run["status"], "error");
    let (_, res) = ctx.call(Method::GET, &format!("/api/v1/tasks/{id}"), &admin, None).await;
    assert_eq!(res["task"]["enabled"], false);
    assert!(res["task"]["nextRunAt"].is_null());
    ctx.finish().await;
}

#[tokio::test]
async fn worker_claims_due_tasks_once() {
    let mut ctx = setup("worker").await;
    let admin = ctx.admin.clone();
    let conn = ctx.sqlite_connection(&admin).await;
    let task = ctx.create_task(&admin, backup_body(&conn)).await;
    let id = task["id"].as_str().unwrap().to_string();
    let tid = id.clone();
    ctx.state
        .db
        .call(move |c| c.execute("UPDATE scheduled_tasks SET next_run_at = ? WHERE id = ?", params!["2020-01-01T00:00:00.000Z", tid]))
        .await
        .unwrap();
    // Two ticks (two replicas) at once: one run.
    tokio::join!(dblumi_tasks::tick(&ctx.state), dblumi_tasks::tick(&ctx.state));
    let (_, res) = ctx.call(Method::GET, &format!("/api/v1/tasks/{id}/runs"), &admin, None).await;
    let runs = res["runs"].as_array().unwrap().clone();
    assert_eq!(runs.len(), 1);
    let run = ctx.wait_run(&admin, &id, runs[0]["id"].as_str().unwrap()).await;
    assert_eq!(run["status"], "success", "{run}");
    let (_, res) = ctx.call(Method::GET, &format!("/api/v1/tasks/{id}"), &admin, None).await;
    let next = dblumi_base::time::parse(res["task"]["nextRunAt"].as_str().unwrap()).unwrap();
    assert!(next > Utc::now());
    // Not due any more.
    dblumi_tasks::tick(&ctx.state).await;
    let (_, res) = ctx.call(Method::GET, &format!("/api/v1/tasks/{id}/runs"), &admin, None).await;
    assert_eq!(res["runs"].as_array().unwrap().len(), 1);
    ctx.finish().await;
}

/// A local HTTP server: `/ok` answers `{"ok": true}`.
async fn http_target() -> String {
    let app = Router::new().route("/ok", axum::routing::any(|| async { axum::Json(json!({ "ok": true })) }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

#[tokio::test]
async fn api_collection_run_task() {
    let ctx = setup("api-run").await;
    let admin = ctx.admin.clone();
    let server = http_target().await;
    let (status, res) = ctx
        .call(Method::POST, "/api/v1/connections", &admin, Some(json!({ "name": "Shop", "driver": "http", "host": server })))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{res}");
    let cid = res["connection"]["id"].as_str().unwrap().to_string();
    let base = format!("/api/v1/api-collections/{cid}");
    let spec = |value: &str| {
        json!({ "method": "GET", "url": "{{baseUrl}}/ok", "asserts": [{ "expr": "res.body.ok", "op": "eq", "value": value, "enabled": true }] })
    };
    let (status, req) = ctx.call(Method::POST, &format!("{base}/requests"), &admin, Some(json!({ "name": "Ping", "spec": spec("true") }))).await;
    assert_eq!(status, StatusCode::CREATED, "{req}");
    let rid = req["request"]["id"].as_str().unwrap().to_string();

    let body = |options: Value| json!({ "name": "API checks", "kind": "api_run", "options": options, "cron": "*/5 * * * *" });
    let (status, res) = ctx.call(Method::POST, "/api/v1/tasks", &admin, Some(body(json!({})))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{res}");
    let (status, _) = ctx.call(Method::POST, "/api/v1/tasks", &admin, Some(body(json!({ "collectionId": "nope" })))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = ctx.call(Method::POST, "/api/v1/tasks", &admin, Some(body(json!({ "collectionId": cid, "environmentId": "nope" })))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // A collection is not a database to back up.
    let (status, _) = ctx.call(Method::POST, "/api/v1/tasks", &admin, Some(backup_body(&cid))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let task = ctx.create_task(&admin, body(json!({ "collectionId": cid, "stopOnFailure": true, "database": "x" }))).await;
    assert_eq!(task["kind"], "api_run");
    assert_eq!(task["connectionId"], cid.as_str());
    assert_eq!(task["connectionName"], "Shop");
    assert_eq!(task["options"], json!({ "collectionId": cid, "stopOnFailure": true }));
    let id = task["id"].as_str().unwrap().to_string();

    let run = ctx.run(&admin, &id).await;
    assert_eq!(run["status"], "success", "{run}");
    assert_eq!(run["message"], "1/1 request(s) passed, 1/1 assertion(s)");
    let (status, bytes) = ctx.raw(Method::GET, &format!("/api/v1/tasks/runs/{}/download", run["id"].as_str().unwrap()), &admin, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(String::from_utf8(bytes).unwrap().contains("<testsuites name=\"Shop\""));

    let (status, _) = ctx.call(Method::PUT, &format!("{base}/requests/{rid}"), &admin, Some(json!({ "spec": spec("false") }))).await;
    assert_eq!(status, StatusCode::OK);
    let run = ctx.run(&admin, &id).await;
    assert_eq!(run["status"], "error", "{run}");
    assert_eq!(run["message"], "0/1 request(s) passed, 0/1 assertion(s). First failure: Ping: res.body.ok eq false — attendu false, obtenu true");
    ctx.finish().await;
}
