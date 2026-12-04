//! HTTP tests of `/api/v1/connections/{id}/db-users`.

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
}

fn setup() -> Ctx {
    let db = Db::open_test();
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("target")
        .join("dbusers-tests")
        .join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir_all(&dir).unwrap();
    let mut config = Config::for_tests();
    config.sqlite_allowed_dir = None;
    let state = AppState::new(config, db);
    let app = Router::new()
        .merge(dblumi_engine::routes())
        .merge(dblumi_dbusers::routes())
        .with_state(state.clone());
    Ctx { app, state, dir }
}

impl Ctx {
    async fn user(&self, email: &str) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        let (uid, mail) = (id.clone(), email.to_string());
        self.state
            .db
            .call(move |c| {
                c.execute(
                    "INSERT INTO users (id, email, name, role) VALUES (?, ?, ?, ?)",
                    params![uid.as_str(), mail.as_str(), "User", "editor"],
                )?;
                dblumi_base::decide::grant_legacy_role(c, &uid, "editor")
            })
            .await
            .unwrap();
        jwt::sign(&self.state.config.jwt_secret, &id, email, Utc::now())
    }

    async fn call(&self, method: Method, uri: &str, token: Option<&str>, body: Option<Value>) -> (StatusCode, String, String) {
        let mut req = Request::builder().method(method).uri(uri);
        if let Some(token) = token {
            req = req.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        let req = match body {
            Some(b) => req.header(header::CONTENT_TYPE, "application/json").body(Body::from(b.to_string())),
            None => req.body(Body::empty()),
        }
        .unwrap();
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let content_type =
            res.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (status, content_type, String::from_utf8_lossy(&bytes).to_string())
    }

    async fn json(&self, method: Method, uri: &str, token: &str, body: Option<Value>) -> (StatusCode, Value) {
        let (status, _, text) = self.call(method, uri, Some(token), body).await;
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    async fn connection(&self, token: &str, body: Value) -> String {
        let (status, body) = self.json(Method::POST, "/api/v1/connections", token, Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        body["connection"]["id"].as_str().unwrap().to_string()
    }

    async fn sqlite_connection(&self, token: &str) -> String {
        let file = self.dir.join("data.db");
        std::fs::write(&file, b"").unwrap();
        self.connection(token, json!({ "name": "Local", "driver": "sqlite", "filePath": file.to_string_lossy() })).await
    }

    fn finish(self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn create_body() -> Value {
    json!({ "username": "bob", "password": "pw", "serverPrivileges": { "LOGIN": true } })
}

#[tokio::test]
async fn requires_authentication() {
    let ctx = setup();
    let (status, _, _) = ctx.call(Method::GET, "/api/v1/connections/x/db-users", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    ctx.finish();
}

#[tokio::test]
async fn unknown_or_foreign_connections_are_not_found() {
    let ctx = setup();
    let alice = ctx.user("alice@example.com").await;
    let bob = ctx.user("bob@example.com").await;
    let id = ctx.sqlite_connection(&alice).await;
    let expected = json!({ "message": "Connection not found or unauthorized" });
    for uri in [
        "/api/v1/connections/nope/db-users".to_string(),
        format!("/api/v1/connections/{id}/db-users"),
        format!("/api/v1/connections/{id}/db-users/x/privileges"),
    ] {
        let (status, body) = ctx.json(Method::GET, &uri, &bob, None).await;
        assert_eq!((status, &body), (StatusCode::NOT_FOUND, &expected), "{uri}");
    }
    let (status, body) =
        ctx.json(Method::DELETE, &format!("/api/v1/connections/{id}/db-users/x"), &bob, None).await;
    assert_eq!((status, body), (StatusCode::NOT_FOUND, expected.clone()));
    let (status, body) =
        ctx.json(Method::POST, &format!("/api/v1/connections/{id}/db-users"), &bob, Some(create_body())).await;
    assert_eq!((status, body), (StatusCode::NOT_FOUND, expected));
    ctx.finish();
}

#[tokio::test]
async fn drivers_without_users_answer_501() {
    let ctx = setup();
    let alice = ctx.user("alice@example.com").await;
    let id = ctx.sqlite_connection(&alice).await;
    let base = format!("/api/v1/connections/{id}/db-users");
    let (status, content_type, text) = ctx.call(Method::GET, &base, Some(&alice), None).await;
    assert_eq!(status, StatusCode::NOT_IMPLEMENTED);
    assert!(content_type.starts_with("application/json"), "{content_type}");
    assert_eq!(
        text,
        json!({
            "type": "https://dblumi.dev/errors/501",
            "title": "Gestion des utilisateurs non supportée pour SQLite.",
            "status": 501,
            "detail": "SQLite n'a pas de notion d'utilisateur : l'accès est celui du fichier.",
        })
        .to_string()
    );
    for (method, uri, body) in [
        (Method::GET, format!("{base}/bob/privileges?host=%25"), None),
        (Method::POST, base.clone(), Some(create_body())),
        (Method::PUT, format!("{base}/bob"), Some(json!({ "serverPrivileges": {} }))),
        (Method::DELETE, format!("{base}/bob"), None),
    ] {
        let (status, body) = ctx.json(method, &uri, &alice, body).await;
        assert_eq!(status, StatusCode::NOT_IMPLEMENTED, "{uri}");
        assert_eq!(body["status"], 501);
    }

    let mongo = ctx.connection(&alice, json!({ "name": "M", "driver": "mongodb", "host": "mongodb://db.local:27017" })).await;
    let (status, body) = ctx.json(Method::GET, &format!("/api/v1/connections/{mongo}/db-users"), &alice, None).await;
    assert_eq!(status, StatusCode::NOT_IMPLEMENTED);
    assert_eq!(body["title"], "Gestion des utilisateurs non supportée pour MongoDB.");
    assert_eq!(body["detail"], "Les utilisateurs MongoDB se gèrent avec db.createUser() / db.updateUser() dans l’éditeur.");
    ctx.finish();
}

#[tokio::test]
async fn bodies_are_validated_before_the_connection_is_looked_up() {
    let ctx = setup();
    let alice = ctx.user("alice@example.com").await;
    let (status, body) =
        ctx.json(Method::POST, "/api/v1/connections/nope/db-users", &alice, Some(json!({ "username": "" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["success"], false);
    assert_eq!(body["error"]["name"], "ZodError");
    let paths: Vec<_> = body["error"]["issues"].as_array().unwrap().iter().map(|i| i["path"].clone()).collect();
    assert_eq!(paths, [json!(["username"]), json!(["password"]), json!(["serverPrivileges"])]);

    let (status, body) = ctx
        .json(Method::PUT, "/api/v1/connections/nope/db-users/bob", &alice, Some(json!({ "serverPrivileges": [] })))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["issues"][0]["message"], "Expected object, received array");
    ctx.finish();
}

#[tokio::test]
async fn database_errors_answer_422() {
    let ctx = setup();
    let alice = ctx.user("alice@example.com").await;
    let id = ctx
        .connection(
            &alice,
            json!({ "name": "PG", "driver": "postgresql", "host": "127.0.0.1", "port": 1, "username": "u", "password": "p", "database": "d" }),
        )
        .await;
    let (status, body) = ctx.json(Method::GET, &format!("/api/v1/connections/{id}/db-users"), &alice, None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body["message"].is_string(), "{body}");
    assert_eq!(body.as_object().unwrap().len(), 1);
    dblumi_engine::release(&id);
    ctx.finish();
}

/// Full round trip on a real server when `DBLUMI_TEST_PG_URL` is set
/// (`postgres://user:pass@host:port/db`, a role allowed to CREATE ROLE).
#[tokio::test]
async fn postgres_round_trip() {
    let Some(raw) = std::env::var("DBLUMI_TEST_PG_URL").ok().filter(|s| !s.is_empty()) else { return };
    let url = url::Url::parse(&raw).expect("DBLUMI_TEST_PG_URL must be a postgres:// URL");
    let ctx = setup();
    let alice = ctx.user("alice@example.com").await;
    let id = ctx
        .connection(
            &alice,
            json!({
                "name": "PG", "driver": "postgresql",
                "host": url.host_str().unwrap_or("localhost"), "port": url.port().unwrap_or(5432),
                "username": url.username(), "password": url.password().unwrap_or_default(),
                "database": url.path().trim_start_matches('/'),
                "ssl": url.query_pairs().any(|(k, v)| k == "sslmode" && v != "disable"),
            }),
        )
        .await;
    let base = format!("/api/v1/connections/{id}/db-users");
    let role = format!("dblumi_test_{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);

    // A table to grant on, through the query route of the engine.
    let table = format!("{role}_t");
    let (status, _) = ctx
        .json(Method::POST, "/api/v1/query", &alice, Some(json!({ "connectionId": id, "sql": format!("CREATE TABLE public.\"{table}\" (id int)") })))
        .await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = ctx
        .json(
            Method::POST,
            &base,
            &alice,
            Some(json!({
                "username": role, "password": "it's\\secret",
                "serverPrivileges": { "LOGIN": true, "CREATEDB": true },
                "tablePrivileges": [{ "database": "public", "table": table, "privileges": ["SELECT", "INSERT"] }],
                "advanced": { "connectionLimit": 4 },
            })),
        )
        .await;
    assert_eq!((status, body), (StatusCode::CREATED, json!({ "ok": true })));

    let (status, body) = ctx.json(Method::GET, &base, &alice, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["users"].as_array().unwrap().iter().any(|u| u["username"] == role.as_str() && u["rolcanlogin"] == true));
    assert!(body["count"].is_number());

    let (status, body) = ctx.json(Method::GET, &format!("{base}/{role}/privileges"), &alice, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["serverPrivileges"]["CREATEDB"], true);
    assert_eq!(body["serverPrivileges"]["SUPERUSER"], false);
    assert_eq!(body["advanced"], json!({ "connectionLimit": 4 }));
    let mut privileges: Vec<String> = serde_json::from_value(body["tablePrivileges"][0]["privileges"].clone()).unwrap();
    privileges.sort();
    assert_eq!(privileges, ["INSERT", "SELECT"]);

    let (status, body) = ctx
        .json(
            Method::PUT,
            &format!("{base}/{role}"),
            &alice,
            Some(json!({ "serverPrivileges": { "LOGIN": false }, "tablePrivileges": [{ "database": "public", "table": table, "privileges": ["UPDATE"] }] })),
        )
        .await;
    assert_eq!((status, body), (StatusCode::OK, json!({ "ok": true })));
    let (_, body) = ctx.json(Method::GET, &format!("{base}/{role}/privileges"), &alice, None).await;
    assert_eq!(body["serverPrivileges"]["LOGIN"], false);
    assert_eq!(body["tablePrivileges"][0]["privileges"], json!(["UPDATE"]));
    assert_eq!(body["advanced"]["connectionLimit"], -1);

    // A failing statement rolls the whole update back.
    let (status, body) = ctx
        .json(
            Method::PUT,
            &format!("{base}/{role}"),
            &alice,
            Some(json!({ "serverPrivileges": { "LOGIN": true }, "tablePrivileges": [{ "database": "public", "table": "no_such_table_x", "privileges": ["SELECT"] }] })),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(body["message"].as_str().unwrap().contains("no_such_table_x"), "{body}");
    let (_, body) = ctx.json(Method::GET, &format!("{base}/{role}/privileges"), &alice, None).await;
    assert_eq!(body["serverPrivileges"]["LOGIN"], false);

    let (status, body) = ctx.json(Method::GET, &format!("{base}/nobody_{role}/privileges"), &alice, None).await;
    assert_eq!((status, body), (StatusCode::UNPROCESSABLE_ENTITY, json!({ "message": format!("Role 'nobody_{role}' not found") })));

    let (_, _) = ctx
        .json(Method::POST, "/api/v1/query", &alice, Some(json!({ "connectionId": id, "sql": format!("DROP TABLE public.\"{table}\"") })))
        .await;
    let (status, _, text) = ctx.call(Method::DELETE, &format!("{base}/{role}"), Some(&alice), None).await;
    assert_eq!((status, text.as_str()), (StatusCode::NO_CONTENT, ""));
    dblumi_engine::release(&id);
    ctx.finish();
}
