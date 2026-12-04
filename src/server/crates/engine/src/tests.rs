//! End-to-end tests of the routes, on real SQLite files.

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

mod history;
mod looks;
mod permissions;

/// A fresh directory under `target/engine-tests` (never the system temp dir).
pub fn scratch_dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("target")
        .join("engine-tests")
        .join(format!("{name}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct Ctx {
    app: Router,
    state: AppState,
    dir: PathBuf,
    pools: std::sync::Mutex<Vec<String>>,
}

fn setup(name: &str) -> Ctx {
    let db = Db::open_test();
    let dir = scratch_dir(name);
    let mut config = Config::for_tests();
    config.database_path = dir.join("dblumi.db").to_string_lossy().to_string();
    config.sqlite_allowed_dir = None;
    let state = AppState::new(config, db);
    let app = crate::routes().with_state(state.clone());
    Ctx { app, state, dir, pools: Default::default() }
}

impl Ctx {
    async fn user(&self, email: &str, role: &str) -> (String, String) {
        let id = uuid::Uuid::new_v4().to_string();
        let (uid, mail, r) = (id.clone(), email.to_string(), role.to_string());
        self.state
            .db
            .call(move |c| {
                c.execute(
                    "INSERT INTO users (id, email, name, role) VALUES (?, ?, ?, ?)",
                    params![uid.as_str(), mail.as_str(), "User", r.as_str()],
                )?;
                dblumi_base::decide::grant_legacy_role(c, &uid, &r)
            })
            .await
            .unwrap();
        let token = jwt::sign(&self.state.config.jwt_secret, &id, email, Utc::now());
        (id, token)
    }

    async fn raw(&self, method: Method, uri: &str, token: &str, body: Option<Value>) -> (StatusCode, axum::http::HeaderMap, String) {
        let req = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::AUTHORIZATION, format!("Bearer {token}"));
        let req = match body {
            Some(b) => req.header(header::CONTENT_TYPE, "application/json").body(Body::from(b.to_string())),
            None => req.body(Body::empty()),
        }
        .unwrap();
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let headers = res.headers().clone();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (status, headers, String::from_utf8_lossy(&bytes).to_string())
    }

    async fn call(&self, method: Method, uri: &str, token: &str, body: Option<Value>) -> (StatusCode, Value) {
        let (status, _, text) = self.raw(method, uri, token, body).await;
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    fn db_file(&self, name: &str) -> String {
        self.dir.join(name).to_string_lossy().to_string()
    }

    /// A SQLite file with a few rows, and its connection.
    async fn sqlite_connection(&self, token: &str) -> String {
        let file = self.db_file("data.db");
        let conn = sqlite::open(&file).unwrap();
        conn.execute(
            "CREATE TABLE IF NOT EXISTS items (id INTEGER PRIMARY KEY, name TEXT NOT NULL, price REAL);
             DELETE FROM items;
             INSERT INTO items (name, price) VALUES ('apple', 1.5), ('pear', 2), ('plum', NULL);
             CREATE VIEW IF NOT EXISTS cheap AS SELECT * FROM items WHERE price < 2;",
        )
        .unwrap();
        drop(conn);
        let (status, body) = self
            .call(Method::POST, "/api/v1/connections", token, Some(json!({ "name": "Local", "driver": "sqlite", "filePath": file })))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let id = body["connection"]["id"].as_str().unwrap().to_string();
        self.pools.lock().unwrap().push(id.clone());
        id
    }
}

impl Ctx {
    /// Releases this test's pools (the manager is process-wide) and removes
    /// the scratch directory once the SQLite files are closed.
    async fn finish(self) {
        for id in self.pools.lock().unwrap().drain(..) {
            crate::release(&id);
        }
        remove_scratch_dir(&self.dir).await;
    }
}

/// Retries for a while: pools close in the background and Windows refuses to
/// delete open files.
pub async fn remove_scratch_dir(dir: &std::path::Path) {
    for _ in 0..50 {
        if std::fs::remove_dir_all(dir).is_ok() || !dir.exists() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// Parses an SSE body into `(event, data)` pairs.
fn sse(text: &str) -> Vec<(String, Value)> {
    text.split("\n\n")
        .filter(|b| !b.is_empty())
        .map(|block| {
            let mut event = String::new();
            let mut data = String::new();
            for line in block.lines() {
                if let Some(e) = line.strip_prefix("event: ") {
                    event = e.to_string();
                } else if let Some(d) = line.strip_prefix("data: ") {
                    data = d.to_string();
                }
            }
            (event, serde_json::from_str(&data).unwrap())
        })
        .collect()
}

#[tokio::test]
async fn connection_crud_and_visibility() {
    let ctx = setup("crud");
    let (_alice, a) = ctx.user("alice@x.io", "editor").await;
    let (bob_id, b) = ctx.user("bob@x.io", "editor").await;

    let (status, body) = ctx
        .call(
            Method::POST,
            "/api/v1/connections",
            &a,
            Some(json!({
                "name": "PG", "driver": "postgresql", "host": "db.local", "port": 5432, "username": "app",
                "password": "secret", "options": { "warehouse": " WH ", "empty": " " }, "environment": "prod",
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let c = &body["connection"];
    let keys: Vec<&str> = c.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "id", "name", "driver", "host", "port", "database", "username", "filePath", "ssl", "options", "color",
            "icon", "environment", "createdBy", "createdAt", "updatedAt", "sshEnabled", "sshHost", "sshPort",
            "sshUser", "sshAuth", "sshHasPassword", "sshHasKey", "sshHasPassphrase"
        ]
    );
    assert_eq!(c["ssl"], false);
    assert_eq!(c["options"], json!({ "warehouse": "WH" }));
    assert_eq!(c["color"], Value::Null);
    assert!(c.get("password").is_none());
    let id = c["id"].as_str().unwrap().to_string();

    // The password is encrypted, never stored in clear.
    let cid = id.clone();
    let blob = ctx
        .state
        .db
        .call(move |c| c.query_opt("SELECT password_encrypted FROM connections WHERE id = ?", params![cid.as_str()], |s| s.read::<Vec<u8>, _>(0)))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(dblumi_base::crypto::decrypt(&ctx.state.config.encryption_key, &blob).unwrap(), "secret");

    // Bob sees nothing until it is shared with him.
    let (_, list) = ctx.call(Method::GET, "/api/v1/connections", &b, None).await;
    assert_eq!(list["connections"], json!([]));
    let (status, body) = ctx.call(Method::GET, &format!("/api/v1/connections/{id}"), &b, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, json!({ "type": "https://dblumi.dev/errors/404", "title": "Connexion introuvable.", "status": 404 }));

    // Shares: only the owner (or an admin).
    let (status, _) = ctx
        .call(Method::PUT, &format!("/api/v1/connections/{id}/shares"), &b, Some(json!({ "groupIds": [], "userIds": [bob_id] })))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body) = ctx
        .call(Method::PUT, &format!("/api/v1/connections/{id}/shares"), &a, Some(json!({ "groupIds": [], "userIds": [bob_id] })))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "groupIds": [], "userIds": [bob_id] }));
    let (_, shares) = ctx.call(Method::GET, &format!("/api/v1/connections/{id}/shares"), &a, None).await;
    assert_eq!(shares["users"], json!([{ "id": bob_id, "name": "User", "email": "bob@x.io" }]));
    assert_eq!(shares["groups"], json!([]));
    let (_, list) = ctx.call(Method::GET, "/api/v1/connections", &b, None).await;
    assert_eq!(list["connections"][0]["id"], json!(id));

    // A shared user may use it but not change or delete it.
    let (status, _) = ctx.call(Method::PUT, &format!("/api/v1/connections/{id}"), &b, Some(json!({ "name": "X" }))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = ctx.call(Method::DELETE, &format!("/api/v1/connections/{id}"), &b, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Update: only given fields; options may be cleared with null.
    let (status, body) = ctx
        .call(Method::PUT, &format!("/api/v1/connections/{id}"), &a, Some(json!({ "name": "PG2", "options": null, "color": "#f00", "icon": "emoji:🐘" })))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["connection"]["name"], "PG2");
    assert_eq!(body["connection"]["options"], Value::Null);
    assert_eq!(body["connection"]["color"], "#f00");
    assert_eq!(body["connection"]["icon"], "emoji:🐘");
    assert_eq!(body["connection"]["host"], "db.local");

    // Duplicate: owner only; the copy is private to its creator, password included.
    let (status, _) = ctx.call(Method::POST, &format!("/api/v1/connections/{id}/duplicate"), &b, Some(json!({ "name": "Copy" }))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body) = ctx.call(Method::POST, &format!("/api/v1/connections/{id}/duplicate"), &a, Some(json!({ "name": "PG2 (copie)" }))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let copy = &body["connection"];
    assert_ne!(copy["id"], json!(id));
    assert_eq!(copy["name"], "PG2 (copie)");
    assert_eq!((copy["host"].clone(), copy["color"].clone(), copy["environment"].clone()), (json!("db.local"), json!("#f00"), json!("prod")));
    assert_eq!(copy["icon"], "emoji:🐘");
    let copy_id = copy["id"].as_str().unwrap().to_string();
    let cid = copy_id.clone();
    let blob = ctx
        .state
        .db
        .call(move |c| c.query_opt("SELECT password_encrypted FROM connections WHERE id = ?", params![cid.as_str()], |s| s.read::<Vec<u8>, _>(0)))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(dblumi_base::crypto::decrypt(&ctx.state.config.encryption_key, &blob).unwrap(), "secret");
    let (_, list) = ctx.call(Method::GET, "/api/v1/connections", &b, None).await;
    assert_eq!(list["connections"].as_array().unwrap().len(), 1);

    // drop-database: owner only, never the connection's own database.
    let (status, _) = ctx.call(Method::POST, &format!("/api/v1/connections/{id}/drop-database"), &b, Some(json!({ "name": "x" }))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = ctx.call(Method::PUT, &format!("/api/v1/connections/{copy_id}"), &a, Some(json!({ "database": "main" }))).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = ctx.call(Method::POST, &format!("/api/v1/connections/{copy_id}/drop-database"), &a, Some(json!({ "name": "main" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["title"], "La base par défaut de la connexion ne peut pas être supprimée.");
    let (status, body) = ctx.call(Method::POST, &format!("/api/v1/connections/{copy_id}/rename-database"), &a, Some(json!({ "name": "main", "newName": "other" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["title"], "La base par défaut de la connexion ne peut pas être renommée.");
    // null clears the colour and the pictogram.
    let (_, body) = ctx.call(Method::PUT, &format!("/api/v1/connections/{copy_id}"), &a, Some(json!({ "color": null, "icon": null }))).await;
    assert_eq!((body["connection"]["color"].clone(), body["connection"]["icon"].clone()), (Value::Null, Value::Null));
    let (status, _) = ctx.call(Method::DELETE, &format!("/api/v1/connections/{copy_id}"), &a, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, body) = ctx.raw(Method::DELETE, &format!("/api/v1/connections/{id}"), &a, None).await.into_status_text();
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(body, "");
    let (status, _) = ctx.call(Method::GET, &format!("/api/v1/connections/{id}"), &a, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    ctx.finish().await;
}

#[tokio::test]
async fn ssh_settings_are_stored_without_leaking_secrets() {
    let ctx = setup("ssh");
    let (_, a) = ctx.user("alice@x.io", "editor").await;
    let pg = json!({ "name": "PG", "driver": "postgresql", "host": "db.internal", "port": 5432, "username": "app", "password": "x" });
    let with = |extra: Value| {
        let mut body = pg.clone();
        body.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        Some(body)
    };

    let (status, _, text) = ctx
        .raw(
            Method::POST,
            "/api/v1/connections",
            &a,
            with(json!({ "sshEnabled": true, "sshHost": "bastion", "sshUser": "deploy", "sshPassword": "pa55-SSH" })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{text}");
    assert!(!text.contains("pa55-SSH"), "{text}");
    let c: Value = serde_json::from_str::<Value>(&text).unwrap()["connection"].clone();
    let id = c["id"].as_str().unwrap().to_string();
    assert_eq!(
        (&c["sshEnabled"], &c["sshHost"], &c["sshPort"], &c["sshUser"], &c["sshAuth"]),
        (&json!(true), &json!("bastion"), &json!(22), &json!("deploy"), &json!("password"))
    );
    assert_eq!((&c["sshHasPassword"], &c["sshHasKey"]), (&json!(true), &json!(false)));

    // An empty secret keeps the stored one; switching to a key requires one.
    let uri = format!("/api/v1/connections/{id}");
    let (status, body) = ctx.call(Method::PUT, &uri, &a, Some(json!({ "sshPort": 2222, "sshPassword": "" }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!((&body["connection"]["sshPort"], &body["connection"]["sshHasPassword"]), (&json!(2222), &json!(true)));
    let (status, _) = ctx.call(Method::PUT, &uri, &a, Some(json!({ "sshAuth": "key" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let key = "-----BEGIN OPENSSH PRIVATE KEY-----\nAAAA\n-----END OPENSSH PRIVATE KEY-----\n";
    let (status, _, text) =
        ctx.raw(Method::PUT, &uri, &a, Some(json!({ "sshAuth": "key", "sshPrivateKey": key, "sshPassphrase": "phr4se" }))).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert!(!text.contains("AAAA") && !text.contains("phr4se"), "{text}");
    let c: Value = serde_json::from_str::<Value>(&text).unwrap()["connection"].clone();
    assert_eq!((&c["sshAuth"], &c["sshHasKey"], &c["sshHasPassphrase"]), (&json!("key"), &json!(true), &json!(true)));

    // The copy keeps the tunnel and its secrets.
    let (status, body) = ctx.call(Method::POST, &format!("{uri}/duplicate"), &a, Some(json!({ "name": "PG copy" }))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let copy = &body["connection"];
    assert_eq!((&copy["sshHost"], &copy["sshPort"], &copy["sshHasKey"]), (&json!("bastion"), &json!(2222), &json!(true)));

    let (status, body) = ctx.call(Method::PUT, &uri, &a, Some(json!({ "sshEnabled": false }))).await;
    assert_eq!((status, &body["connection"]["sshEnabled"]), (StatusCode::OK, &json!(false)));

    // Missing settings, unsupported drivers and option-like names are refused.
    for extra in [
        json!({ "sshEnabled": true, "sshUser": "u", "sshPassword": "p" }),
        json!({ "sshEnabled": true, "sshHost": "h", "sshUser": "u" }),
        json!({ "sshEnabled": true, "sshHost": "-oProxyCommand=calc", "sshUser": "u", "sshPassword": "p" }),
        json!({ "sshEnabled": true, "sshHost": "h", "sshUser": "u", "sshPassword": "p", "sshAuth": "agent" }),
    ] {
        let (status, body) = ctx.call(Method::POST, "/api/v1/connections", &a, with(extra.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{extra} -> {body}");
    }
    let (status, body) = ctx
        .call(
            Method::POST,
            "/api/v1/connections",
            &a,
            Some(json!({ "name": "S", "driver": "sqlite", "filePath": ctx.db_file("s.db"), "sshEnabled": true, "sshHost": "h", "sshUser": "u", "sshPassword": "p" })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    ctx.finish().await;
}
trait IntoStatusText {
    fn into_status_text(self) -> (StatusCode, String);
}

impl IntoStatusText for (StatusCode, axum::http::HeaderMap, String) {
    fn into_status_text(self) -> (StatusCode, String) {
        (self.0, self.2)
    }
}

#[tokio::test]
async fn create_validation_matches_zod() {
    let ctx = setup("validation");
    let (_, a) = ctx.user("alice@x.io", "editor").await;
    let (status, body) =
        ctx.call(Method::POST, "/api/v1/connections", &a, Some(json!({ "name": "", "driver": "postgresql", "port": 0 }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["success"], false);
    assert_eq!(body["error"]["name"], "ZodError");
    let messages: Vec<&str> = body["error"]["issues"].as_array().unwrap().iter().map(|i| i["message"].as_str().unwrap()).collect();
    assert_eq!(
        messages,
        ["String must contain at least 1 character(s)", "Number must be greater than or equal to 1", "host requis", "port requis", "username requis"]
    );

    let (_, body) = ctx.call(Method::POST, "/api/v1/connections", &a, Some(json!({ "name": "S", "driver": "sqlite" }))).await;
    assert_eq!(body["error"]["issues"], json!([{ "code": "custom", "message": "filePath requis pour SQLite", "path": ["filePath"] }]));

    // Type errors stop the refinement.
    let (_, body) = ctx.call(Method::POST, "/api/v1/connections", &a, Some(json!({ "name": "S", "driver": "nope" }))).await;
    assert_eq!(body["error"]["issues"].as_array().unwrap().len(), 1);
    assert_eq!(body["error"]["issues"][0]["code"], "invalid_enum_value");

    // Portless drivers.
    let (status, body) = ctx
        .call(Method::POST, "/api/v1/connections", &a, Some(json!({ "name": "M", "driver": "mongodb", "host": "mongodb+srv://u:p%40ss@cluster/x" })))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["connection"]["host"], "mongodb+srv://cluster/x");
    assert_eq!(body["connection"]["username"], "u");

    // SQLite path refused: dblumi's own database.
    let (status, body) = ctx
        .call(Method::POST, "/api/v1/connections", &a, Some(json!({ "name": "S", "driver": "sqlite", "filePath": ctx.state.config.database_path })))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["status"], 400);

    // Malformed JSON.
    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/connections")
        .header(header::AUTHORIZATION, format!("Bearer {a}"))
        .body(Body::from("{nope"))
        .unwrap();
    let res = ctx.app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);

    // No token.
    let req = Request::builder().uri("/api/v1/connections").body(Body::empty()).unwrap();
    assert_eq!(ctx.app.clone().oneshot(req).await.unwrap().status(), StatusCode::UNAUTHORIZED);
    ctx.finish().await;
}

#[tokio::test]
async fn sqlite_end_to_end() {
    let ctx = setup("sqlite");
    let (_, a) = ctx.user("alice@x.io", "editor").await;
    let id = ctx.sqlite_connection(&a).await;

    // test / test-raw
    let (_, body) = ctx.call(Method::POST, &format!("/api/v1/connections/{id}/test"), &a, None).await;
    assert_eq!(body["ok"], true, "{body}");
    assert!(body["latencyMs"].is_u64());
    let (_, body) = ctx
        .call(Method::POST, "/api/v1/connections/test-raw", &a, Some(json!({ "driver": "sqlite", "filePath": ctx.db_file("data.db") })))
        .await;
    assert_eq!(body["ok"], true, "{body}");
    let (_, body) = ctx
        .call(Method::POST, "/api/v1/connections/test-raw", &a, Some(json!({ "driver": "sqlite", "filePath": ctx.state.config.database_path })))
        .await;
    assert_eq!(body["ok"], false);
    assert!(body["error"].as_str().unwrap().len() > 3);

    // schema
    let (status, schema) = ctx.call(Method::GET, &format!("/api/v1/connections/{id}/schema"), &a, None).await;
    assert_eq!(status, StatusCode::OK, "{schema}");
    let names: Vec<&str> = schema["tables"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert!(names.contains(&"items") && names.contains(&"cheap"), "{names:?}");
    assert_eq!(schema["functions"], json!([]));

    // query: SSE events
    let (status, headers, text) = ctx
        .raw(
            Method::POST,
            "/api/v1/query",
            &a,
            Some(json!({ "connectionId": id, "sql": "SELECT id, name, price FROM items", "sort": [{ "column": "name", "direction": "desc" }] })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "text/event-stream");
    let events = sse(&text);
    assert_eq!(events[0].0, "columns");
    assert_eq!(events[0].1[1]["name"], "name");
    assert_eq!(events[1].0, "rows");
    assert_eq!(events[1].1[0], json!({ "id": 3, "name": "plum", "price": null }));
    assert_eq!(events[1].1[2]["price"], json!(1.5));
    assert_eq!(events[2].0, "done");
    let done_keys: Vec<&str> = events[2].1.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(done_keys, ["rowCount", "durationMs"]);
    assert_eq!(events[2].1["rowCount"], 3);

    // pagination + rows chunked by 100
    let file = ctx.db_file("data.db");
    {
        let conn = sqlite::open(&file).unwrap();
        conn.execute("CREATE TABLE big (n INTEGER); WITH RECURSIVE s(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM s WHERE n < 250) INSERT INTO big SELECT n FROM s;")
            .unwrap();
    }
    let (_, _, text) = ctx
        .raw(Method::POST, "/api/v1/query", &a, Some(json!({ "connectionId": id, "sql": "SELECT n FROM big", "limit": 220, "offset": 10 })))
        .await;
    let events = sse(&text);
    let rows: Vec<_> = events.iter().filter(|e| e.0 == "rows").collect();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].1[0]["n"], 11);
    assert_eq!(events.last().unwrap().1["rowCount"], 220);

    // count
    let (_, body) = ctx.call(Method::POST, "/api/v1/query/count", &a, Some(json!({ "connectionId": id, "sql": "SELECT * FROM big" }))).await;
    assert_eq!(body, json!({ "total": 250 }));
    let (_, body) = ctx.call(Method::POST, "/api/v1/query/count", &a, Some(json!({ "connectionId": id, "sql": "DELETE FROM big" }))).await;
    assert_eq!(body, json!({ "total": null }));

    // SQL error → error event
    let (_, _, text) = ctx.raw(Method::POST, "/api/v1/query", &a, Some(json!({ "connectionId": id, "sql": "SELECT * FROM nope" }))).await;
    let events = sse(&text);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].0, "error");
    assert!(events[0].1["message"].as_str().unwrap().contains("no such table"), "{}", events[0].1);

    // guardrail
    let (status, body) = ctx.call(Method::POST, "/api/v1/query", &a, Some(json!({ "connectionId": id, "sql": "DELETE FROM items" }))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["type"], "guardrail");
    assert_eq!(body["hint"], "Renvoyer la requête avec { force: true } pour confirmer.");
    assert!(body["level"].as_u64().unwrap() > 0);

    // batch: guardrail with index, then forced run
    let batch = json!({ "connectionId": id, "statements": ["SELECT 1 AS one", "DELETE FROM big"] });
    let (status, body) = ctx.call(Method::POST, "/api/v1/query/batch", &a, Some(batch.clone())).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["index"], 1);
    assert!(body["message"].as_str().unwrap().starts_with("Instruction 2 — "));
    assert_eq!(body["hint"], "Renvoyer le lot avec { force: true } pour confirmer.");
    let mut forced = batch.clone();
    forced["force"] = json!(true);
    let (_, _, text) = ctx.raw(Method::POST, "/api/v1/query/batch", &a, Some(forced)).await;
    let events: Vec<String> = sse(&text).into_iter().map(|e| e.0).collect();
    assert_eq!(events, ["statement", "columns", "rows", "done", "statement", "columns", "done"]);

    // table-count, stats, dump, databases
    let (_, body) = ctx.call(Method::POST, &format!("/api/v1/connections/{id}/table-count"), &a, Some(json!({ "table": "items" }))).await;
    assert_eq!(body, json!({ "count": 3 }));
    let (status, body) = ctx.call(Method::POST, &format!("/api/v1/connections/{id}/table-count"), &a, Some(json!({ "table": "nope" }))).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(body["status"], 502);
    let (_, body) = ctx.call(Method::GET, &format!("/api/v1/connections/{id}/stats"), &a, None).await;
    assert!(body["version"].as_str().unwrap().starts_with("SQLite "));
    assert_eq!(body["encoding"], "UTF-8");
    let (status, headers, text) = ctx
        .raw(Method::POST, &format!("/api/v1/connections/{id}/dump"), &a, Some(json!({ "tables": ["items"], "includeData": true })))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "text/sql; charset=utf-8");
    assert_eq!(headers[header::CONTENT_DISPOSITION], "attachment; filename=\"dump.sql\"");
    assert!(text.contains("CREATE TABLE") && text.contains("INSERT INTO"), "{text}");
    let (_, body) = ctx.call(Method::GET, &format!("/api/v1/connections/{id}/databases"), &a, None).await;
    assert_eq!(body, json!({ "databases": [] }));

    // unsupported operations
    let (status, body) = ctx.call(Method::GET, &format!("/api/v1/connections/{id}/function/f"), &a, None).await;
    assert_eq!(status, StatusCode::NOT_IMPLEMENTED);
    assert_eq!(body["title"], "Introspection de fonctions non supportée par SQLite.");
    let (status, body) = ctx.call(Method::POST, &format!("/api/v1/connections/{id}/create-database"), &a, Some(json!({ "name": "x" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["title"], "Création de base non supportée par SQLite.");
    let (status, body) = ctx.call(Method::POST, &format!("/api/v1/connections/{id}/drop-database"), &a, Some(json!({ "name": "x" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["title"], "Suppression de base non supportée par SQLite.");
    let (status, body) = ctx.call(Method::POST, &format!("/api/v1/connections/{id}/rename-database"), &a, Some(json!({ "name": "x", "newName": "y" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["title"], "Renommage de base non supporté par SQLite.");
    let (status, body) = ctx.call(Method::GET, &format!("/api/v1/connections/{id}/activity"), &a, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["supported"], false);
    assert_eq!(body["sessions"], json!([]));
    let (status, body) = ctx.call(Method::POST, &format!("/api/v1/connections/{id}/activity/1/kill"), &a, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["title"], "Action non supportée par SQLite.");
    let (status, _) = ctx.call(Method::GET, &format!("/api/v1/connections/{}/activity", uuid::Uuid::new_v4()), &a, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // switch-database keeps working (runtime only)
    let (_, body) = ctx.call(Method::POST, &format!("/api/v1/connections/{id}/switch-database"), &a, Some(json!({ "database": "main" }))).await;
    assert_eq!(body, json!({ "database": "main" }));

    crate::release(&id);
    ctx.finish().await;
}

#[tokio::test]
async fn unknown_connections_and_bad_bodies() {
    let ctx = setup("unknown");
    let (_, a) = ctx.user("alice@x.io", "editor").await;
    let missing = uuid::Uuid::new_v4().to_string();
    let (status, body) = ctx.call(Method::POST, "/api/v1/query", &a, Some(json!({ "connectionId": missing, "sql": "SELECT 1" }))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, json!({ "type": "error", "message": "Connexion introuvable ou non autorisée." }));
    let (status, body) = ctx.call(Method::GET, &format!("/api/v1/connections/{missing}/schema"), &a, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["type"], "error");
    let (status, body) = ctx.call(Method::POST, &format!("/api/v1/connections/{missing}/dump"), &a, Some(json!({ "tables": ["t"] }))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["title"], "Connection not found.");
    let (status, body) = ctx.call(Method::POST, "/api/v1/query", &a, Some(json!({ "connectionId": "x", "sql": "" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let issues = body["error"]["issues"].as_array().unwrap();
    assert_eq!(issues[0]["message"], "Invalid uuid");
    assert_eq!(issues[1]["code"], "too_small");
    let (status, _) = ctx.call(Method::POST, "/api/v1/query/batch", &a, Some(json!({ "connectionId": missing, "statements": [] }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    ctx.finish().await;
}

#[tokio::test]
async fn group_shares_and_admin_management() {
    let ctx = setup("groups");
    let (_, a) = ctx.user("alice@x.io", "editor").await;
    let (bob, b) = ctx.user("bob@x.io", "viewer").await;
    let (_, admin) = ctx.user("root@x.io", "admin").await;
    let id = ctx.sqlite_connection(&a).await;
    let (g, bob2) = ("g1".to_string(), bob.clone());
    ctx.state
        .db
        .call(move |c| {
            c.execute("INSERT INTO groups (id, name, color) VALUES (?, 'Team', '#00f')", params![g.as_str()])?;
            c.execute("INSERT INTO user_groups (user_id, group_id) VALUES (?, ?)", params![bob2.as_str(), g.as_str()])
        })
        .await
        .unwrap();
    let (status, _) = ctx
        .call(Method::PUT, &format!("/api/v1/connections/{id}/shares"), &admin, Some(json!({ "groupIds": ["g1", "g1"], "userIds": [] })))
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, shares) = ctx.call(Method::GET, &format!("/api/v1/connections/{id}/shares"), &a, None).await;
    assert_eq!(shares["groups"], json!([{ "id": "g1", "name": "Team", "color": "#00f" }]));
    let (status, body) = ctx.call(Method::GET, &format!("/api/v1/connections/{id}"), &b, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, _, text) = ctx.raw(Method::POST, "/api/v1/query", &b, Some(json!({ "connectionId": id, "sql": "SELECT count(*) AS n FROM items" }))).await;
    assert_eq!(sse(&text)[1].1, json!([{ "n": 3 }]));
    crate::release(&id);
    ctx.finish().await;
}

#[tokio::test]
async fn explain_plan_on_sqlite() {
    let ctx = setup("explain");
    let (_, a) = ctx.user("alice@x.io", "editor").await;
    let id = ctx.sqlite_connection(&a).await;
    let url = "/api/v1/query/explain";

    let (status, body) = ctx.call(Method::POST, url, &a, Some(json!({ "connectionId": id, "sql": "SELECT * FROM items WHERE name = 'x';" }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["format"], "sqlite-eqp");
    assert_eq!(body["analyzed"], false);
    assert_eq!(body["root"]["operation"], "Query plan");
    let scan = &body["root"]["children"][0];
    assert_eq!(scan["operation"], "Table scan", "{body}");
    assert_eq!(scan["relation"], "items");
    assert_eq!(scan["warnings"][0]["kind"], "fullScan");
    assert!(body["raw"].as_str().unwrap().contains("SCAN"), "{body}");

    // A typed EXPLAIN prefix is ignored; an index lookup is a search.
    let (status, body) =
        ctx.call(Method::POST, url, &a, Some(json!({ "connectionId": id, "sql": "EXPLAIN QUERY PLAN SELECT * FROM items WHERE id = 2" }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["root"]["children"][0]["operation"], "Index search", "{body}");

    let (status, body) = ctx.call(Method::POST, url, &a, Some(json!({ "connectionId": id, "sql": "SELECT 1; SELECT 2" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["type"], "error");
    let (status, _) = ctx.call(Method::POST, url, &a, Some(json!({ "connectionId": id, "sql": "SELECT 1", "analyze": true }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, body) = ctx.call(Method::POST, url, &a, Some(json!({ "connectionId": id, "sql": "SELECT * FROM nope" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["message"].as_str().unwrap().contains("no such table"), "{body}");
    let unknown = "00000000-0000-4000-8000-000000000000";
    let (status, _) = ctx.call(Method::POST, url, &a, Some(json!({ "connectionId": unknown, "sql": "SELECT 1" }))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    ctx.finish().await;
}